// Specification: what `<megh-chat>` mutes and hides (TPD-messaging, "Chat surfaces (#385)", **Look**, #390).
//
// - Only what is off is muted: an `inert` button or attachment field draws itself at half opacity
//   (`:host([inert])`); a link button looks as it did.
// - A message's reaction picker and Reply are hidden until the pointer is over it or it has focus; each message is
//   focusable (`tabindex="0"`), so a tap shows them.
//
// The test DOM computes a component's own `:host` styles; the chat's stylesheet is read and cascaded, with `:hover` and
// `:focus` stood in for by attributes (chat_dom.ts).

import { describe, expect, it, vi } from 'vitest';
import type { ChatElement } from '../src/chat';
import { all, declared, hear, holders, item, message, open, stubServer, surface, text } from './chat_dom';

stubServer();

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
    const styles: { cssText?: string }[] = Reflect.get(component(old).constructor, 'elementStyles');
    const read = [...new Set(styles.flatMap(style => (style.cssText ?? '').match(/--a2ui-[\w-]+/g) ?? []))];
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
