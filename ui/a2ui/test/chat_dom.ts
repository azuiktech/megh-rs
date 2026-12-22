// What the look tests share: a chat on a stubbed server, the messages it hears, and its default stylesheet.
//
// The test DOM does not match `:where()` around a descendant selector, so the stylesheet is read and cascaded here:
// every rule has no specificity (look.test.ts holds it to that), so the later one wins. The test DOM has no pointer
// either, so `:hover` and `:focus` are stood in for by `data-is-*` attributes.

import { afterEach, beforeEach, expect, vi } from 'vitest';
import type { ChatElement } from '../src/chat';
import '../src/chat';

const base = 'http://api.test/api/v1';
const events = 'http://api.test/events';
export const basic = 'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';
const topic = 'tenants/t1/clients/c1/members/m1';

class FakeSource {
  static made: FakeSource[] = [];
  listeners: Record<string, ((event: MessageEvent) => void)[]> = {};
  constructor(public url: string) {
    FakeSource.made.push(this);
  }
  addEventListener(type: string, listener: (event: MessageEvent) => void) {
    (this.listeners[type] ??= []).push(listener);
  }
  emit(type: string, data: unknown) {
    (this.listeners[type] ?? []).forEach(listener => listener({ data: JSON.stringify(data) } as MessageEvent));
  }
  close() {}
}

/** Stubs the server around each test of the file that calls it. */
export function stubServer(): void {
  beforeEach(() => {
    FakeSource.made = [];
    vi.stubGlobal('EventSource', FakeSource);
    vi.stubGlobal('fetch', vi.fn(async (url: string) => new Response(url.endsWith('/guests') ? JSON.stringify({ client_id: 'c1' }) : '{}', { status: 200 })));
  });

  // the head is left alone: the chat adds its stylesheet to the page once
  afterEach(() => {
    document.body.innerHTML = '';
    localStorage.clear();
    vi.unstubAllGlobals();
  });
}

export async function open(): Promise<ChatElement> {
  const before = FakeSource.made.length;
  const chat = document.createElement('megh-chat') as ChatElement;
  Object.entries({ base, events, tenant: 't1', member: 'm1' }).forEach(([name, value]) => chat.setAttribute(name, value));
  document.body.append(chat);
  await vi.waitFor(() => expect(FakeSource.made.length).toBeGreaterThan(before));
  await chat.updateComplete;
  return chat;
}

export const surface = (id: string, components: unknown[], more: object = {}) => [
  { version: '1.0', createSurface: { surfaceId: id, catalogId: basic, components, ...more } },
];

export const text = (id: string, said: string) => surface(id, [{ id: 'root', component: 'Text', text: said }]);

export function message(id: string, from: 'member' | 'client', body: unknown) {
  const [me, other] = from === 'member' ? [{ member: 'm1' }, { client: 'c1' }] : [{ client: 'c1' }, { member: 'm1' }];
  return { kind: 'message', id, from: me, to: other, body, reply_to: null, reactions: [], avatar: null, time: null, mark: null, metadata: {}, created_at: '2026-12-22T10:00:00Z' };
}

export const hear = (delivery: unknown) => FakeSource.made.at(-1)!.emit(topic, delivery);

export const item = (chat: ChatElement, id: string) => chat.querySelector(`li[data-message="${id}"]`) as HTMLElement;

export const all = (node: Node): Element[] =>
  [...((node as Element).shadowRoot?.children ?? []), ...(node as Element).children].flatMap(child => [child, ...all(child)]);

// ── The stylesheet ──────────────────────────────────────────────────────────────────────────────────────────────────

type Rule = { selector: string; body: string };

/** The style rules that always apply or depend on a condition (`conditional`), nested ones included. */
export function rules(css: string, conditional = false): (Rule & { conditional: boolean })[] {
  const found: (Rule & { conditional: boolean })[] = [];
  let [depth, start, open] = [0, 0, 0];
  for (let at = 0; at < css.length; at++) {
    if (css[at] === '{' && depth++ === 0) open = at;
    if (css[at] === ';' && depth === 0) start = at + 1;
    if (css[at] !== '}' || --depth !== 0) continue;
    const selector = css.slice(start, open).trim();
    const body = css.slice(open + 1, at);
    start = at + 1;
    if (/^@(media|container|supports|layer)\b/.test(selector)) found.push(...rules(body, conditional || /^@(media|container)/.test(selector)));
    else if (!selector.startsWith('@')) found.push({ selector, body, conditional });
  }
  return found;
}

export const stylesheet = (): string =>
  [...document.querySelectorAll('style[data-megh-chat]')].map(style => style.textContent ?? '').join('\n').replace(/\/\*[\s\S]*?\*\//g, '');

/** The selector list split at its top-level commas. */
export function listed(selector: string): string[] {
  const parts = [''];
  let depth = 0;
  for (const letter of selector) {
    if (letter === '(') depth++;
    if (letter === ')') depth--;
    if (letter === ',' && depth === 0) parts.push('');
    else parts[parts.length - 1] += letter;
  }
  return parts.map(part => part.trim());
}

/** Where the `:where(` at `from` ends. */
function closing(selector: string, from: number): number {
  let depth = 0;
  for (let at = selector.indexOf('(', from); at < selector.length; at++) {
    if (selector[at] === '(') depth++;
    if (selector[at] === ')' && --depth === 0) return at;
  }
  return selector.length;
}

/** What of a selector is outside every `:where()`. */
export function outside(selector: string): string {
  const from = selector.indexOf(':where(');
  return from < 0 ? selector : selector.slice(0, from) + outside(selector.slice(closing(selector, from) + 1));
}

/** The selectors without `:where()`, one for each choice in its list, as the test DOM can match them. */
function plain(selector: string): string[] {
  const from = selector.indexOf(':where(');
  if (from < 0) return [selector];
  const to = closing(selector, from);
  return listed(selector.slice(from + ':where('.length, to)).flatMap(choice => plain(selector.slice(0, from) + choice + selector.slice(to + 1)));
}

function matches(element: Element, selector: string): boolean {
  if (selector.includes('::')) return false;
  return listed(selector)
    .flatMap(plain)
    .some(one => element.matches(one.replace(/:(hover|focus-within|focus-visible|focus)(?![\w-])/g, '[data-is-$1]')));
}

/** The declarations of the chat's stylesheet that reach the element itself. */
export function declared(element: Element): Map<string, string> {
  const found = new Map<string, string>();
  rules(stylesheet())
    .filter(rule => !rule.conditional && matches(element, rule.selector))
    .flatMap(rule => rule.body.split(';'))
    .forEach(declaration => {
      const colon = declaration.indexOf(':');
      if (colon < 0) return;
      const [name, value] = [declaration.slice(0, colon).trim(), declaration.slice(colon + 1).replace('!important', '').trim()];
      const [a, b = a, , d = b] = value.split(/\s+/);
      const long: Record<string, [string, string][]> = {
        margin: [['margin-right', b], ['margin-left', d]],
        'margin-inline': [['margin-left', a], ['margin-right', b]],
        'margin-inline-start': [['margin-left', value]],
        'margin-inline-end': [['margin-right', value]],
        'place-self': [['align-self', a], ['justify-self', b]],
        'flex-flow': [['flex-direction', value.includes('column') ? 'column' : 'row']],
      };
      (long[name] ?? [[name, value]]).forEach(([key, set]) => found.set(key, set));
    });
  return found;
}

/** The element and what holds it in the page, nearest first. */
export const holders = (element: Element): Element[] => (element.parentElement ? [element, ...holders(element.parentElement)] : [element]);
