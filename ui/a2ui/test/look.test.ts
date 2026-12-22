// Specification: the default look of `<megh-chat>` (TPD-messaging, "Chat surfaces (#385)", **Look**, #385).
//
// - One `<style data-megh-chat>` in the page, however many chats; every rule under `:where()`, so a host's rule wins.
// - The client's messages are on the right, the other side's on the left.
// - A closed surface's `a2ui-surface` carries `data-closed`, the open one does not; under it the `--a2ui-*` variables
//   differ.
// - While the typing box is off, its placeholder is "Choose an option above".
//
// The test DOM lays nothing out, so the stylesheet is read and cascaded (chat_dom.ts).

import { describe, expect, it, vi } from 'vitest';
import type { ChatElement } from '../src/chat';
import { all, declared, hear, item, listed, message, open, outside, rules, stubServer, stylesheet, surface, text } from './chat_dom';

const PLACEHOLDER = 'Choose an option above';

stubServer();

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

async function drawn(chat: ChatElement, id: string): Promise<HTMLElement> {
  await vi.waitFor(() => expect(item(chat, id)?.querySelector('a2ui-surface')).toBeTruthy());
  return item(chat, id).querySelector('a2ui-surface') as HTMLElement;
}

const closed = (chat: ChatElement, id: string) => item(chat, id).querySelector('a2ui-surface')!.hasAttribute('data-closed');

async function tap(chat: ChatElement, id: string): Promise<void> {
  const found = () => all(item(chat, id).querySelector('a2ui-surface')!).find(element => element.matches('button')) as HTMLButtonElement | undefined;
  await drawn(chat, id);
  await vi.waitFor(() => expect(found()).toBeDefined());
  found()!.click();
}

const composer = (chat: ChatElement) => chat.querySelector('form textarea') as HTMLTextAreaElement;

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
