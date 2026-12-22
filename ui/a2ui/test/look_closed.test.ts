// Specification: what `<megh-chat>` mutes and hides (TPD-messaging, "Chat surfaces (#385)", **Look**, #390).
//
// - Only what is off is muted: an `inert` button or attachment field draws itself at half opacity
//   (`:host([inert])`); a link button looks as it did.
// - A message's reaction picker and Reply are hidden until the pointer is over it or it has focus; each message is
//   focusable (`tabindex="0"`), so a tap shows them.
//
// The test DOM computes a component's own `:host` styles, but does not match `:where()` around a descendant selector
// and has no pointer, so the chat's stylesheet is read and cascaded here (every rule has no specificity, look.test.ts,
// so the later one wins), with `:hover` and `:focus` stood in for by attributes.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ChatElement } from '../src/chat';
import '../src/chat';

const base = 'http://api.test/api/v1';
const events = 'http://api.test/events';
const basic = 'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';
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

const button = (id: string, action: unknown) => [
  { id, component: 'Button', child: `${id}t`, action },
  { id: `${id}t`, component: 'Text', text: id },
];

/** A postback button, then a link button. */
const buttons = (id: string) =>
  surface(id, [
    { id: 'root', component: 'Column', children: ['go', 'link'] },
    ...button('go', { event: { name: 'go', context: {} } }),
    ...button('link', { functionCall: { '@call': 'openUrl', args: { url: 'http://site.test' } } }),
  ]);

const attachment = (id: string) =>
  surface(id, [{ id: 'root', component: 'Attachment', label: 'Photo', value: { '@path': '/files' } }], { dataModel: { files: [] }, catalogId: 'azuik.com:megh' });

function message(id: string, from: 'member' | 'client', body: unknown) {
  const [me, other] = from === 'member' ? [{ member: 'm1' }, { client: 'c1' }] : [{ client: 'c1' }, { member: 'm1' }];
  return { kind: 'message', id, from: me, to: other, body, reply_to: null, reactions: [], avatar: null, time: null, mark: null, metadata: {}, created_at: '2026-12-22T10:00:00Z' };
}

const hear = (delivery: unknown) => FakeSource.made.at(-1)!.emit(topic, delivery);

const item = (chat: ChatElement, id: string) => chat.querySelector(`li[data-message="${id}"]`) as HTMLElement;

const all = (node: Node): Element[] =>
  [...((node as Element).shadowRoot?.children ?? []), ...(node as Element).children].flatMap(child => [child, ...all(child)]);

/** The controls of a message's surface, through the shadow roots. */
async function controls(chat: ChatElement, id: string, selector: string, count = 1): Promise<HTMLElement[]> {
  const found = () => (item(chat, id) ? all(item(chat, id).querySelector('a2ui-surface') ?? item(chat, id)).filter(element => element.matches(selector)) : []);
  await vi.waitFor(() => expect(found().length).toBeGreaterThanOrEqual(count));
  return found() as HTMLElement[];
}

/** The component that draws a control: the nearest custom element around it (the library renders into light DOM). */
const component = (control: Element) => holders(control).find(element => element.localName.includes('-')) as HTMLElement;

/** The opacity an element's styles give it, `1` when they give none. */
function opacity(element: Element): number {
  const value = getComputedStyle(element).opacity.trim();
  if (!value) return 1;
  return value.endsWith('%') ? parseFloat(value) / 100 : parseFloat(value);
}

// ── The stylesheet ──────────────────────────────────────────────────────────────────────────────────────────────────

/** The style rules that always apply: none under a condition. */
function rules(css: string): { selector: string; body: string }[] {
  const found: { selector: string; body: string }[] = [];
  let [depth, start, from] = [0, 0, 0];
  for (let at = 0; at < css.length; at++) {
    if (css[at] === '{' && depth++ === 0) from = at;
    if (css[at] === ';' && depth === 0) start = at + 1;
    if (css[at] !== '}' || --depth !== 0) continue;
    const selector = css.slice(start, from).trim();
    const body = css.slice(from + 1, at);
    start = at + 1;
    if (/^@(supports|layer)\b/.test(selector)) found.push(...rules(body));
    else if (!selector.startsWith('@')) found.push({ selector, body });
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

/** The selectors without `:where()`, one for each choice in its list, as the test DOM can match them. */
function plain(selector: string): string[] {
  const from = selector.indexOf(':where(');
  if (from < 0) return [selector];
  let [depth, to] = [0, from + ':where'.length];
  for (; to < selector.length; to++) {
    if (selector[to] === '(') depth++;
    if (selector[to] === ')' && --depth === 0) break;
  }
  return listed(selector.slice(from + ':where('.length, to)).flatMap(choice => plain(selector.slice(0, from) + choice + selector.slice(to + 1)));
}

function matches(element: Element, selector: string): boolean {
  if (selector.includes('::')) return false;
  return listed(selector)
    .flatMap(plain)
    .some(one => element.matches(one.replace(/:(hover|focus-within|focus-visible|focus)(?![\w-])/g, '[data-is-$1]')));
}

/** The declarations of the chat's stylesheet that reach the element itself. */
function declared(element: Element): Map<string, string> {
  const found = new Map<string, string>();
  rules(stylesheet())
    .filter(rule => matches(element, rule.selector))
    .flatMap(rule => rule.body.split(';'))
    .forEach(declaration => {
      const colon = declaration.indexOf(':');
      if (colon < 0) return;
      found.set(declaration.slice(0, colon).trim(), declaration.slice(colon + 1).replace('!important', '').trim());
    });
  return found;
}

/** The element and what holds it in the page, nearest first. */
const holders = (element: Element): Element[] => (element.parentElement ? [element, ...holders(element.parentElement)] : [element]);

/** Whether the chat's stylesheet keeps the element from being seen. */
function hidden(element: Element): boolean {
  const styles = holders(element).map(declared);
  const gone = styles.some(own => own.get('display') === 'none' || /^0(\.0+)?%?$/.test(own.get('opacity') ?? ''));
  const visibility = styles.map(own => own.get('visibility')).find(value => value !== undefined && value !== 'inherit');
  return gone || visibility === 'hidden' || visibility === 'collapse';
}

/** The reaction picker's first emoji and Reply, both of a message. */
function row(chat: ChatElement, id: string): HTMLElement[] {
  const found = [...item(chat, id).querySelectorAll('button')];
  return [found.find(one => one.getAttribute('aria-label') === 'React 👍')!, found.find(one => one.textContent?.trim() === 'Reply')!];
}

const shown = (chat: ChatElement, id: string) => row(chat, id).map(one => !hidden(one));

/** Stands in for the pointer being over the element. */
const hover = (element: Element) => holders(element).forEach(one => one.setAttribute('data-is-hover', ''));

/** Stands in for the element itself having focus, as after a tap on it. */
function focus(element: Element): void {
  element.setAttribute('data-is-focus', '');
  holders(element).forEach(one => one.setAttribute('data-is-focus-within', ''));
}

/** A chat with one message from each side, drawn. */
async function talk(): Promise<ChatElement> {
  const chat = await open();
  hear(message('x1', 'member', text('s1', 'Hello')));
  hear(message('x2', 'client', text('s2', 'Hi')));
  await vi.waitFor(() => expect(item(chat, 'x2')?.querySelector('a2ui-surface')).toBeTruthy());
  return chat;
}

// ── Only what is off is muted ───────────────────────────────────────────────────────────────────────────────────────

describe('what is off', () => {
  it('has an inert button drawn at half opacity, and not a usable one', async () => {
    const chat = await open();
    hear(message('x1', 'member', buttons('s1')));
    hear(message('x2', 'member', buttons('s2')));
    const [old] = await controls(chat, 'x1', 'button', 2);
    const [current] = await controls(chat, 'x2', 'button', 2);
    await vi.waitFor(() => expect(component(old).hasAttribute('inert')).toBe(true));
    expect(component(current).hasAttribute('inert')).toBe(false);
    expect([opacity(component(old)), opacity(component(current))]).toEqual([0.5, 1]);
  });

  it('has an inert attachment field drawn at half opacity, and not a usable one', async () => {
    const chat = await open();
    hear(message('x1', 'member', attachment('s1')));
    hear(message('x2', 'member', attachment('s2')));
    const [[old], [current]] = [await controls(chat, 'x1', 'input[type="file"]'), await controls(chat, 'x2', 'input[type="file"]')];
    await vi.waitFor(() => expect(component(old).hasAttribute('inert')).toBe(true));
    expect(component(current).hasAttribute('inert')).toBe(false);
    expect([opacity(component(old)), opacity(component(current))]).toEqual([0.5, 1]);
  });
});

describe('a link button on a closed surface', () => {
  it('looks as it did on the open one', async () => {
    const chat = await open();
    hear(message('x1', 'member', buttons('s1')));
    hear(message('x2', 'member', buttons('s2')));
    const [, old] = await controls(chat, 'x1', 'button', 2);
    const [, current] = await controls(chat, 'x2', 'button', 2);
    await vi.waitFor(() => expect(item(chat, 'x1').querySelector('a2ui-surface')!.hasAttribute('data-closed')).toBe(true));

    // every variable the button's own styles read, and what would dim it from around
    const type = component(old).constructor as unknown as { elementStyles: { cssText?: string }[] };
    const read = [...new Set(type.elementStyles.flatMap(style => (style.cssText ?? '').match(/--a2ui-[\w-]+/g) ?? []))];
    expect(read).toContain('--a2ui-button-background');
    const look = (control: HTMLElement) => {
      const around = holders(control).map(declared);
      const nearest = (name: string) => around.map(own => own.get(name)).find(value => value !== undefined) ?? 'unset';
      return {
        ...Object.fromEntries([...read, 'color', 'filter', 'opacity'].map(name => [name, nearest(name)])),
        drawn: [opacity(control), opacity(component(control))],
      };
    };
    expect(look(old)).toEqual(look(current));
  });
});

// ── The reaction picker and Reply ───────────────────────────────────────────────────────────────────────────────────

describe('a message\'s reaction picker and Reply', () => {
  it('are hidden while the pointer is elsewhere and nothing has focus', async () => {
    const chat = await talk();
    expect([shown(chat, 'x1'), shown(chat, 'x2')]).toEqual([[false, false], [false, false]]);
  });

  it.each([
    ['x1', 'x2'],
    ['x2', 'x1'],
  ])('are shown with the pointer over their message %s, not on %s', async (over, other) => {
    const chat = await talk();
    hover(item(chat, over));
    expect([shown(chat, over), shown(chat, other)]).toEqual([[true, true], [false, false]]);
  });

  it.each([
    ['x1', 'x2'],
    ['x2', 'x1'],
  ])('are shown while their message %s has focus, not on %s', async (focused, other) => {
    const chat = await talk();
    focus(item(chat, focused));
    expect([shown(chat, focused), shown(chat, other)]).toEqual([[true, true], [false, false]]);
  });
});

describe('each message', () => {
  it('is focusable, with tabindex="0"', async () => {
    const chat = await talk();
    expect([...chat.querySelectorAll('li[data-message]')].map(one => one.getAttribute('tabindex'))).toEqual(['0', '0']);
  });
});
