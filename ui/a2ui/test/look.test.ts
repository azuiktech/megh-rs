// Specification: the default look of `<megh-chat>` (TPD-messaging, "Chat surfaces (#385)", **Look**, #385).
//
// - One `<style data-megh-chat>` in the page, however many chats; every rule under `:where()`, so a host's rule wins.
// - The client's messages are on the right, the other side's on the left.
// - A closed surface's `a2ui-surface` carries `data-closed`, the open one does not; under it the `--a2ui-*` variables
//   differ.
// - While the typing box is off, its placeholder is "Choose an option above".
//
// The test DOM lays nothing out and does not match `:where()` around a descendant selector, so the stylesheet is read
// and cascaded here: every rule has no specificity (the first test of it), so the later one wins.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ChatElement } from '../src/chat';
import '../src/chat';

const base = 'http://api.test/api/v1';
const events = 'http://api.test/events';
const basic = 'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';
const topic = 'tenants/t1/clients/c1/members/m1';
const PLACEHOLDER = 'Choose an option above';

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

async function open(): Promise<ChatElement> {
  const before = FakeSource.made.length;
  const chat = document.createElement('megh-chat') as ChatElement;
  Object.entries({ base, events, tenant: 't1', member: 'm1' }).forEach(([name, value]) => chat.setAttribute(name, value));
  document.body.append(chat);
  await vi.waitFor(() => expect(FakeSource.made.length).toBeGreaterThan(before));
  await chat.updateComplete;
  return chat;
}

const surface = (id: string, components: unknown[], more: object = {}) => [
  { version: '1.0', createSurface: { surfaceId: id, catalogId: basic, components, ...more } },
];

const text = (id: string, said: string) => surface(id, [{ id: 'root', component: 'Text', text: said }]);

const button = (action: unknown = { event: { name: 'go', context: {} } }, id = 'root') => [
  { id, component: 'Button', child: `${id}t`, action },
  { id: `${id}t`, component: 'Text', text: 'Go' },
];

const form = (id: string) =>
  surface(id, [
    { id: 'root', component: 'Column', children: ['email', 'send'] },
    { id: 'email', component: 'TextField', label: 'Email', value: { '@path': '/email' } },
    ...button(undefined, 'send'),
  ], { dataModel: { email: 'ada@example.com' } });

const blocking = (id: string, action?: unknown) => surface(id, button(action), { metadata: { extensions: { megh_blocking: true } } });

function message(id: string, from: 'member' | 'client', body: unknown) {
  const [me, other] = from === 'member' ? [{ member: 'm1' }, { client: 'c1' }] : [{ client: 'c1' }, { member: 'm1' }];
  return { kind: 'message', id, from: me, to: other, body, reply_to: null, reactions: [], avatar: null, time: null, mark: null, metadata: {}, created_at: '2026-12-22T10:00:00Z' };
}

const hear = (delivery: unknown) => FakeSource.made.at(-1)!.emit(topic, delivery);

const item = (chat: ChatElement, id: string) => chat.querySelector(`li[data-message="${id}"]`) as HTMLElement;

async function drawn(chat: ChatElement, id: string): Promise<HTMLElement> {
  await vi.waitFor(() => expect(item(chat, id)?.querySelector('a2ui-surface')).toBeTruthy());
  return item(chat, id).querySelector('a2ui-surface') as HTMLElement;
}

const closed = (chat: ChatElement, id: string) => item(chat, id).querySelector('a2ui-surface')!.hasAttribute('data-closed');

const all = (node: Node): Element[] =>
  [...((node as Element).shadowRoot?.children ?? []), ...(node as Element).children].flatMap(child => [child, ...all(child)]);

async function tap(chat: ChatElement, id: string): Promise<void> {
  const found = () => all(item(chat, id).querySelector('a2ui-surface')!).find(element => element.matches('button')) as HTMLButtonElement | undefined;
  await drawn(chat, id);
  await vi.waitFor(() => expect(found()).toBeDefined());
  found()!.click();
}

const composer = (chat: ChatElement) => chat.querySelector('form textarea') as HTMLTextAreaElement;

// ── The stylesheet ──────────────────────────────────────────────────────────────────────────────────────────────────

type Rule = { selector: string; body: string };

/** The style rules that always apply or depend on a condition (`conditional`), nested ones included. */
function rules(css: string, conditional = false): (Rule & { conditional: boolean })[] {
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

const stylesheet = (): string =>
  [...document.querySelectorAll('style[data-megh-chat]')].map(style => style.textContent ?? '').join('\n').replace(/\/\*[\s\S]*?\*\//g, '');

/** The selector list split at its top-level commas. */
function listed(selector: string): string[] {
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
function outside(selector: string): string {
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
  return listed(selector).flatMap(plain).some(one => element.matches(one));
}

/** The declarations of the chat's stylesheet that reach the element itself. */
function declared(element: Element): Map<string, string> {
  const found = new Map<string, string>();
  rules(stylesheet())
    .filter(rule => !rule.conditional && matches(element, rule.selector))
    .flatMap(rule => rule.body.split(';'))
    .forEach(declaration => {
      const colon = declaration.indexOf(':');
      if (colon < 0) return;
      const [name, value] = [declaration.slice(0, colon).trim(), declaration.slice(colon + 1).trim()];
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

/** The side of the thread a message is put on. */
function placed(message: Element): 'left' | 'right' {
  const own = declared(message);
  const end = (name: string) => /^(flex-end|end|self-end|right)\b/.test(own.get(name) ?? '');
  const flex = own.get('display')?.includes('flex');
  const within = own.get('display')?.includes('grid')
    ? end('justify-items') || end('justify-content')
    : flex && end(own.get('flex-direction')?.startsWith('column') ? 'align-items' : 'justify-content');
  const pushed = own.get('margin-left') === 'auto' && own.get('margin-right') !== 'auto';
  return within || pushed || end('align-self') || end('justify-self') || own.get('float') === 'right' ? 'right' : 'left';
}

/** The `--a2ui-*` variables the element ends up with, its own before those it inherits. */
function variables(element: Element): Record<string, string> {
  const inherited = element.parentElement ? variables(element.parentElement) : {};
  const own = [...declared(element)].filter(([name]) => name.startsWith('--a2ui-'));
  return { ...inherited, ...Object.fromEntries(own) };
}

describe('the default stylesheet', () => {
  it('is in the page once, however many chats', async () => {
    await open();
    await open();
    expect(document.querySelectorAll('style[data-megh-chat]')).toHaveLength(1);
  });

  it('has every rule under :where()', async () => {
    await open();
    const selectors = rules(stylesheet()).flatMap(rule => listed(rule.selector));
    expect(selectors.length).toBeGreaterThan(0);
    // a pseudo-element cannot go inside :where(); nothing else outside it may add weight
    const weighty = selectors.filter(selector => outside(selector).replace(/::[\w-]+/g, '').replace(/[\s>+~*&]/g, '') !== '');
    expect(weighty).toEqual([]);
  });
});

describe('the sides of the thread', () => {
  it('has the client\'s messages on the right and the other side\'s on the left', async () => {
    const chat = await open();
    hear(message('x1', 'member', text('s1', 'Hello')));
    hear(message('x2', 'client', text('s2', 'Hi')));
    await drawn(chat, 'x2');
    expect([placed(item(chat, 'x1')), placed(item(chat, 'x2'))]).toEqual(['left', 'right']);
  });
});

// ── data-closed ─────────────────────────────────────────────────────────────────────────────────────────────────────

describe('data-closed', () => {
  it('is on a surface once a newer one arrives, and not on the newer', async () => {
    const chat = await open();
    hear(message('x1', 'member', surface('s1', button())));
    await drawn(chat, 'x1');
    expect(closed(chat, 'x1')).toBe(false);

    hear(message('x2', 'member', surface('s2', button())));
    await drawn(chat, 'x2');
    await vi.waitFor(() => expect(closed(chat, 'x1')).toBe(true));
    expect(closed(chat, 'x2')).toBe(false);
  });

  it('is put on the open surface by a tap', async () => {
    const chat = await open();
    hear(message('x1', 'member', surface('s1', button())));
    await drawn(chat, 'x1');
    expect(closed(chat, 'x1')).toBe(false);
    await tap(chat, 'x1');
    await vi.waitFor(() => expect(closed(chat, 'x1')).toBe(true));
  });

  it('is put on the open surface by what the user types and sends', async () => {
    const chat = await open();
    hear(message('x1', 'member', surface('s1', button())));
    await drawn(chat, 'x1');
    expect(closed(chat, 'x1')).toBe(false);
    composer(chat).value = 'No thanks';
    (chat.querySelector('form') as HTMLFormElement).requestSubmit();
    await vi.waitFor(() => expect(closed(chat, 'x1')).toBe(true));
  });

  it('stays off the open surface through an update of it', async () => {
    const chat = await open();
    hear(message('x1', 'member', surface('s1', button())));
    hear(message('x2', 'member', form('s2')));
    await drawn(chat, 'x2');
    hear(message('x3', 'member', [{ version: '1.0', updateDataModel: { surfaceId: 's2', path: '/email', value: 'new@example.com' } }]));
    await vi.waitFor(() => expect(closed(chat, 'x1')).toBe(true));
    expect(closed(chat, 'x2')).toBe(false);
  });

  it('is on the client\'s own surface, which is never open', async () => {
    const chat = await open();
    hear(message('x1', 'client', text('s1', 'Hi')));
    await drawn(chat, 'x1');
    await vi.waitFor(() => expect(closed(chat, 'x1')).toBe(true));
  });
});

describe('a closed surface', () => {
  it('has --a2ui-* variables that differ from an open one\'s', async () => {
    const chat = await open();
    hear(message('x1', 'member', form('s1')));
    hear(message('x2', 'member', form('s2')));
    const [old, current] = [await drawn(chat, 'x1'), await drawn(chat, 'x2')];
    await vi.waitFor(() => {
      const [frozen, usable] = [variables(old), variables(current)];
      expect(Object.keys(frozen).filter(name => frozen[name] !== usable[name])).not.toEqual([]);
    });
  });
});

// ── The placeholder of the blocked box ──────────────────────────────────────────────────────────────────────────────

describe('the typing box\'s placeholder', () => {
  const placeholder = (chat: ChatElement) => composer(chat).getAttribute('placeholder');

  it('asks to choose an option while a blocking surface is open, until a newer message', async () => {
    const chat = await open();
    expect(placeholder(chat)).not.toBe(PLACEHOLDER);
    hear(message('x1', 'member', blocking('s1')));
    await vi.waitFor(() => expect(placeholder(chat)).toBe(PLACEHOLDER));
    hear(message('x2', 'member', text('s2', 'Never mind')));
    await vi.waitFor(() => expect(placeholder(chat)).not.toBe(PLACEHOLDER));
  });

  it('stops asking once the blocking surface is tapped', async () => {
    const chat = await open();
    hear(message('x1', 'member', blocking('s1')));
    await vi.waitFor(() => expect(placeholder(chat)).toBe(PLACEHOLDER));
    await tap(chat, 'x1');
    await vi.waitFor(() => expect(placeholder(chat)).not.toBe(PLACEHOLDER));
  });

  it('asks only while the box is off, not for a blocking surface without a postback button', async () => {
    const chat = await open();
    hear(message('x1', 'member', blocking('s1')));
    await vi.waitFor(() => expect(placeholder(chat)).toBe(PLACEHOLDER));
    hear(message('x2', 'member', blocking('s2', { functionCall: { '@call': 'openUrl', args: { url: 'http://site.test' } } })));
    await vi.waitFor(() => expect(placeholder(chat)).not.toBe(PLACEHOLDER));
  });
});
