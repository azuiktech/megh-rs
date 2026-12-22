// Specification: chat surfaces in `<megh-chat>` (TPD-messaging, "Chat surfaces (#385)", #385 and #380).
//
// - A surface is drawn as sent, whatever its components' ids; the avatar, time and read mark are fields of the message,
//   drawn around it, and a read notice carries the emoji of what was read.
// - The open surface is the other side's newest surface; a tap, a message the user sends, or a newer message that is
//   not an update of it closes it; a reaction, typing or another signal closes nothing. A closed one stays on screen with its values; its inputs and postback buttons are `inert`, an
//   `openUrl` button stays usable.
// - While a surface with `megh_blocking` and a postback button is open, the typing box is off.
// - A tap shows as the user's message: its `userMessage`, else the action's name.
// - With `sendDataModel`, what the user sends while that surface is open carries `metadata.a2uiRendererDataModel`.
// - A surface that cannot be drawn is answered once with a2ui's `error`: none for one whose error is in the thread.
// - A host page's own catalogs are drawn.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { LitElement, html } from 'lit';
import { z } from 'zod';
import { Catalog } from '@a2ui/web_core/v1_0';
import type { ChatElement } from '../src/chat';
import '../src/chat';

const base = 'http://api.test/api/v1';
const events = 'http://api.test/events';
const basic = 'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';
const topic = 'tenants/t1/clients/c1/members/m1';

class FakeSource {
  static last: FakeSource | undefined;
  listeners: Record<string, ((event: MessageEvent) => void)[]> = {};
  constructor(public url: string) {
    FakeSource.last = this;
  }
  addEventListener(type: string, listener: (event: MessageEvent) => void) {
    (this.listeners[type] ??= []).push(listener);
  }
  emit(type: string, data: unknown) {
    (this.listeners[type] ?? []).forEach(listener => listener({ data: JSON.stringify(data) } as MessageEvent));
  }
  close() {}
}

type RendererData = { version: string; surfaces: Record<string, object> };
/** What the chat posts to `…/messages`; of the body (a2ui: a surface, an action or an error) only the error is looked into. */
type Posted = { body: { version?: string; error?: { surfaceId: string } }; reply_to?: string; metadata?: { a2uiRendererDataModel?: RendererData } };
let sent: Posted[];

beforeEach(() => {
  sent = [];
  FakeSource.last = undefined;
  vi.stubGlobal('EventSource', FakeSource);
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    if (url.endsWith('/guests')) return new Response(JSON.stringify({ client_id: 'c1' }), { status: 200 });
    if (url.endsWith('/messages')) sent.push(JSON.parse(init!.body as string));
    return new Response('{}', { status: 200 });
  }));
});

afterEach(() => {
  document.body.innerHTML = '';
  localStorage.clear();
  vi.unstubAllGlobals();
});

async function open(set: (chat: ChatElement) => void = () => {}): Promise<ChatElement> {
  const chat = document.createElement('megh-chat') as ChatElement;
  Object.entries({ base, events, tenant: 't1', member: 'm1' }).forEach(([name, value]) => chat.setAttribute(name, value));
  set(chat);
  document.body.append(chat);
  await vi.waitFor(() => expect(FakeSource.last).toBeDefined());
  return chat;
}

type Options = { sendDataModel?: boolean; dataModel?: unknown; blocking?: boolean; catalogId?: string };

const surface = (id: string, components: unknown[], { sendDataModel = false, dataModel, blocking, catalogId = basic }: Options = {}) => [
  {
    version: '1.0',
    createSurface: {
      surfaceId: id,
      catalogId,
      sendDataModel,
      components,
      ...(dataModel ? { dataModel } : {}),
      ...(blocking === undefined ? {} : { metadata: { extensions: { megh_blocking: blocking } } }),
    },
  },
];

const text = (id: string, said: string, options?: Options) => surface(id, [{ id: 'root', component: 'Text', text: said }], options);

const button = (label: string, action: unknown = { event: { name: 'go', context: {} } }, id = 'root') => [
  { id, component: 'Button', child: `${id}t`, action },
  { id: `${id}t`, component: 'Text', text: label },
];

const column = (...parts: { id?: string }[][]) => [{ id: 'root', component: 'Column', children: parts.map(part => part[0].id) }, ...parts.flat()];

const emailField = [{ id: 'email', component: 'TextField', label: 'Email', value: { '@path': '/email' } }];

/** A form: an email field bound to the data model, and a Send button. */
const form = (id: string, options: Options = {}) =>
  surface(id, column(emailField, button('Send', { event: { name: 'send', context: {} } }, 'go')), { sendDataModel: true, ...options });

function message(id: string, from: 'member' | 'client', body: unknown, more: object = {}) {
  const [me, other] = from === 'member' ? [{ member: 'm1' }, { client: 'c1' }] : [{ client: 'c1' }, { member: 'm1' }];
  return { kind: 'message', id, from: me, to: other, body, reply_to: null, reactions: [], avatar: null, time: null, mark: null, metadata: {}, created_at: '2026-12-22T10:00:00Z', ...more };
}

const hear = (delivery: unknown) => FakeSource.last!.emit(topic, delivery);

const press = (name: string, userMessage?: string) => ({
  version: '1.0',
  action: { name, surfaceId: 's1', sourceComponentId: 'root', timestamp: '2026-12-22T10:00:00Z', context: {}, ...(userMessage ? { userMessage } : {}) },
});

// ── What is on screen, through the shadow roots ─────────────────────────────────────────────────────────────────────

const children = (node: Node): Node[] => [...((node as Element).shadowRoot?.childNodes ?? []), ...node.childNodes];
const all = (node: Node): Element[] => children(node).flatMap(child => (child instanceof Element ? [child, ...all(child)] : all(child)));
const read = (node: Node, skip = ''): string => {
  if (node.nodeType === Node.TEXT_NODE) return node.textContent ?? '';
  if (node instanceof Element && (node.localName === 'style' || node.localName === skip)) return '';
  return children(node).map(child => read(child, skip)).join(' ');
};

const item = (chat: ChatElement, id: string) => chat.querySelector(`li[data-message="${id}"]`) as HTMLElement;
/** What a message shows around its surface. */
const around = (chat: ChatElement, id: string) => read(item(chat, id), 'a2ui-surface');
const controls = (chat: ChatElement, id: string, selector: string) =>
  all(item(chat, id)?.querySelector('a2ui-surface') ?? document.createElement('div')).filter(element => element.matches(selector)) as HTMLElement[];

async function control<T extends HTMLElement>(chat: ChatElement, id: string, selector: string, index = 0): Promise<T> {
  await vi.waitFor(() => expect(item(chat, id) && controls(chat, id, selector)[index]).toBeTruthy());
  return controls(chat, id, selector)[index] as T;
}

/** Whether the element, or anything holding it, is inert. */
function inert(element: Element): boolean {
  if (element.hasAttribute('inert') || (element as HTMLElement).inert === true) return true;
  const holder = element.parentElement ?? (element.getRootNode() as ShadowRoot).host;
  return holder ? inert(holder) : false;
}

const composer = (chat: ChatElement) => chat.querySelector('form textarea') as HTMLTextAreaElement | null;
const off = (chat: ChatElement) => {
  const area = composer(chat);
  return !area || area.disabled || inert(area);
};

function type(chat: ChatElement, said: string): void {
  composer(chat)!.value = said;
  (chat.querySelector('form') as HTMLFormElement).requestSubmit();
}

function fill(input: HTMLInputElement, value: string): void {
  input.value = value;
  input.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
  input.dispatchEvent(new Event('change', { bubbles: true, composed: true }));
}

// ── Rules 1 and 2 ───────────────────────────────────────────────────────────────────────────────────────────────────

describe('a surface as sent', () => {
  const named = surface('s1', column(
    [{ id: 'avatar', component: 'Text', text: 'Alpha' }] as { id: string; component: string; text: string }[],
    [{ id: 'time', component: 'Text', text: 'Bravo' }] as { id: string; component: string; text: string }[],
  ));

  it('quotes every Text of it, whatever the component id', async () => {
    const chat = await open();
    hear(message('x1', 'member', named));
    hear(message('x2', 'client', text('s2', 'Ok'), { reply_to: 'x1' }));
    await vi.waitFor(() => {
      const quote = item(chat, 'x2')?.querySelector('blockquote.reply')?.textContent ?? '';
      expect(['Alpha', 'Bravo'].filter(word => quote.includes(word))).toEqual(['Alpha', 'Bravo']);
    });
  });
});

describe('the avatar, time and read mark of a message', () => {
  it('draws the time and the mark around the surface', async () => {
    const chat = await open();
    hear(message('x1', 'client', text('s1', 'Hi'), { time: 'Tue 10:15', mark: '✓' }));
    await vi.waitFor(() => expect(around(chat, 'x1')).toContain('Tue 10:15'));
    expect(around(chat, 'x1')).toContain('✓');
  });

  it('draws a text avatar around the surface', async () => {
    const chat = await open();
    hear(message('x1', 'member', text('s1', 'Hi'), { avatar: { text: 'XS' } }));
    await vi.waitFor(() => expect(around(chat, 'x1')).toContain('XS'));
  });

  it('draws an image avatar', async () => {
    const chat = await open();
    hear(message('x1', 'member', text('s1', 'Hi'), { avatar: { image: 'http://img.test/a.png' } }));
    await vi.waitFor(() => expect(item(chat, 'x1') && all(item(chat, 'x1')).map(element => element.getAttribute('src'))).toContain('http://img.test/a.png'));
  });

  it('draws a vector avatar', async () => {
    const chat = await open();
    hear(message('x1', 'member', text('s1', 'Hi'), { avatar: { vector: 'M0 0h24v24z' } }));
    await vi.waitFor(() => expect(item(chat, 'x1') && all(item(chat, 'x1')).map(element => element.getAttribute('d'))).toContain('M0 0h24v24z'));
  });

  it('turns the mark of what was read, and no later one', async () => {
    const chat = await open();
    hear(message('x1', 'client', text('s1', 'one'), { mark: '✓' }));
    hear(message('x2', 'client', text('s2', 'two'), { mark: '✓' }));
    hear(message('x3', 'client', text('s3', 'three'), { mark: '✓' }));
    await vi.waitFor(() => expect(around(chat, 'x3')).toContain('✓'));
    hear({ kind: 'event', from: { member: 'm1' }, to: { client: 'c1' }, signal: { read: 'x2' }, mark: '✓✓' });
    await vi.waitFor(() => expect(around(chat, 'x2')).toContain('✓✓'));
    expect(around(chat, 'x1')).toContain('✓✓');
    expect(around(chat, 'x3')).not.toContain('✓✓');
  });

  it('gives no mark to a message that has none, as one posted from a browser', async () => {
    const chat = await open();
    hear(message('x1', 'client', text('s1', 'one')));
    hear(message('x2', 'client', text('s2', 'two'), { mark: '✓' }));
    await vi.waitFor(() => expect(around(chat, 'x2')).toContain('✓'));
    hear({ kind: 'event', from: { member: 'm1' }, to: { client: 'c1' }, signal: { read: 'x2' }, mark: '✓✓' });
    await vi.waitFor(() => expect(around(chat, 'x2')).toContain('✓✓'));
    expect(around(chat, 'x1')).not.toContain('✓');
  });
});

// ── Rules 3 and 4: one open surface, the closed ones frozen ─────────────────────────────────────────────────────────

describe('the open surface', () => {
  it('is only the one in the newest message', async () => {
    const chat = await open();
    hear(message('x1', 'member', surface('s1', button('Old'))));
    hear(message('x2', 'member', surface('s2', button('New'))));
    const [old, current] = [await control(chat, 'x1', 'button'), await control(chat, 'x2', 'button')];
    await vi.waitFor(() => expect(inert(old)).toBe(true));
    expect(inert(current)).toBe(false);
  });

  it('is closed by a newer message without a surface, such as a tap in history', async () => {
    const chat = await open();
    hear(message('x1', 'member', surface('s1', button('Go'))));
    const go = await control(chat, 'x1', 'button');
    hear(message('x2', 'client', press('go', 'Go')));
    await vi.waitFor(() => expect(inert(go)).toBe(true));
  });

  it('stays open through a reaction, typing and other signals', async () => {
    const chat = await open();
    hear(message('x1', 'member', surface('s1', button('Old'))));
    hear(message('x2', 'member', surface('s2', button('New'), { blocking: true })));
    const [old, current] = [await control(chat, 'x1', 'button'), await control(chat, 'x2', 'button')];
    await vi.waitFor(() => expect(inert(old)).toBe(true));

    // the user's own: typing in the box, and a reaction
    composer(chat)!.dispatchEvent(new Event('input', { bubbles: true }));
    [...item(chat, 'x2').querySelectorAll('button')].find(one => one.textContent === '👍')!.click();
    const signals = ['typing_on', 'typing_off', 'opened', { read: 'x2' }, { reacted: { message: 'x2', emoji: '❤️' } }, { custom: { name: 'full_screen' } }, 'thinking_on'];
    signals.forEach(signal => hear({ kind: 'event', from: { member: 'm1' }, to: { client: 'c1' }, signal }));

    await vi.waitFor(() => expect(chat.querySelector('.thinking')).not.toBeNull());
    expect(inert(current)).toBe(false);
    expect(off(chat)).toBe(true);
  });

  it.each([
    ['updateDataModel', { surfaceId: 's2', path: '/email', value: 'new@example.com' }],
    ['updateComponents', { surfaceId: 's2', components: [{ id: 'email', component: 'TextField', label: 'Work email', value: { '@path': '/email' } }] }],
  ])('stays open through a newer %s of it', async (kind, update) => {
    const chat = await open();
    hear(message('x1', 'member', surface('s1', button('Old'))));
    hear(message('x2', 'member', form('s2', { dataModel: { email: 'old@example.com' } })));
    const old = await control(chat, 'x1', 'button');
    const input = await control<HTMLInputElement>(chat, 'x2', 'input');
    await vi.waitFor(() => expect(inert(old)).toBe(true));

    hear(message('x3', 'member', [{ version: '1.0', [kind]: update }]));

    await vi.waitFor(() => expect(kind === 'updateDataModel' ? input.value : read(item(chat, 'x2'))).toContain(kind === 'updateDataModel' ? 'new@example.com' : 'Work email'));
    expect(inert(controls(chat, 'x2', 'input')[0])).toBe(false);
    expect(inert(controls(chat, 'x2', 'button')[0])).toBe(false);
  });

  it('is never the user\'s own surface', async () => {
    const chat = await open();
    hear(message('x1', 'client', surface('s1', [{ ...emailField[0], id: 'root' }])));
    const input = await control(chat, 'x1', 'input');
    await vi.waitFor(() => expect(inert(input)).toBe(true));
  });

  it('is closed by a tap', async () => {
    const chat = await open();
    hear(message('x1', 'member', surface('s1', button('Go'))));
    const go = await control(chat, 'x1', 'button');
    go.click();
    await vi.waitFor(() => expect(inert(go)).toBe(true));
  });

  it('is closed by what the user types and sends', async () => {
    const chat = await open();
    hear(message('x1', 'member', surface('s1', button('Go'))));
    const go = await control(chat, 'x1', 'button');
    type(chat, 'No thanks');
    await vi.waitFor(() => expect(inert(go)).toBe(true));
  });

  it.each([
    ['TextField', { label: 'Name', value: { '@path': '/v' } }, 'input', ''],
    ['CheckBox', { label: 'Agree', value: { '@path': '/v' } }, 'input', false],
    ['Slider', { label: 'Score', max: 10, value: { '@path': '/v' } }, 'input', 5],
    ['DateTimeInput', { label: 'Day', enableDate: true, value: { '@path': '/v' } }, 'input', ''],
    ['ChoicePicker', { label: 'Size', variant: 'mutuallyExclusive', options: [{ label: 'Small', value: 's' }], value: { '@path': '/v' } }, 'input, button, select', []],
  ])('once closed leaves its %s unusable', async (component, props, selector, value) => {
    const chat = await open();
    hear(message('x1', 'member', surface('s1', [{ id: 'root', component, ...props }], { dataModel: { v: value } })));
    const used = await control(chat, 'x1', selector);
    hear(message('x2', 'member', text('s2', 'Never mind')));
    await vi.waitFor(() => expect(inert(used)).toBe(true));
  });

  it('once closed leaves its Attachment unusable', async () => {
    const chat = await open();
    const field = [{ id: 'root', component: 'Attachment', label: 'Photo', value: { '@path': '/files' } }];
    hear(message('x1', 'member', surface('s1', field, { dataModel: { files: [] }, catalogId: 'azuik.com:megh' })));
    const chooser = await control(chat, 'x1', 'input[type="file"]');
    expect(inert(chooser)).toBe(false);
    hear(message('x2', 'member', text('s2', 'Never mind')));
    await vi.waitFor(() => expect(inert(chooser)).toBe(true));
  });

  it('once closed stays on screen with the values it held', async () => {
    const chat = await open();
    hear(message('x1', 'member', form('s1')));
    const input = await control<HTMLInputElement>(chat, 'x1', 'input');
    fill(input, 'ada@example.com');
    hear(message('x2', 'member', text('s2', 'Still there?')));
    await vi.waitFor(() => expect(inert(input)).toBe(true));
    expect(controls(chat, 'x1', 'input').map(element => (element as HTMLInputElement).value)).toEqual(['ada@example.com']);
  });

  it('once closed keeps a button without a postback usable', async () => {
    const chat = await open();
    const link = button('Open', { functionCall: { '@call': 'openUrl', args: { url: 'http://site.test' } } }, 'link');
    hear(message('x1', 'member', surface('s1', column(button('Go', undefined, 'go'), link))));
    const [go, opening] = [await control(chat, 'x1', 'button', 0), await control(chat, 'x1', 'button', 1)];
    hear(message('x2', 'member', text('s2', 'Later')));
    await vi.waitFor(() => expect(inert(go)).toBe(true));
    expect(inert(opening)).toBe(false);
  });
});

// ── Rule 5: blocking ────────────────────────────────────────────────────────────────────────────────────────────────

describe('a blocking surface', () => {
  const blocking = (id: string) => surface(id, button('Accept'), { blocking: true });

  it('turns the typing box off while it is open, until a newer message', async () => {
    const chat = await open();
    hear(message('x1', 'member', blocking('s1')));
    await vi.waitFor(() => expect(off(chat)).toBe(true));
    hear(message('x2', 'member', surface('s2', button('Or not'), { blocking: false })));
    await vi.waitFor(() => expect(off(chat)).toBe(false));
  });

  it('gives the typing box back when it is tapped', async () => {
    const chat = await open();
    hear(message('x1', 'member', blocking('s1')));
    await vi.waitFor(() => expect(off(chat)).toBe(true));
    (await control(chat, 'x1', 'button')).click();
    await vi.waitFor(() => expect(off(chat)).toBe(false));
  });

  it('turns the typing box off only with a postback button', async () => {
    const chat = await open();
    hear(message('x1', 'member', blocking('s1')));
    await vi.waitFor(() => expect(off(chat)).toBe(true));
    const link = button('Read the terms', { functionCall: { '@call': 'openUrl', args: { url: 'http://site.test' } } });
    hear(message('x2', 'member', surface('s2', link, { blocking: true })));
    await vi.waitFor(() => expect(off(chat)).toBe(false));
  });
});

// ── Rules 6 and 7: the tap in the thread, data with the message ─────────────────────────────────────────────────────

describe('a tap in the thread', () => {
  it.each([
    ['its userMessage', press('book_slot', 'Ten in the morning'), 'Ten in the morning'],
    ["else the action's name", press('book_slot'), 'book_slot'],
  ])('shows as the user\'s message: %s', async (_, body, shown) => {
    const chat = await open();
    hear(message('x1', 'client', body));
    await vi.waitFor(() => expect(item(chat, 'x1')?.getAttribute('data-from')).toBe('client'));
    expect(read(item(chat, 'x1'))).toContain(shown);
  });
});

describe('the data of the open surface', () => {
  const carried = (surfaceId: string, data: object) => ({ version: '1.0', surfaces: { [surfaceId]: data } });

  it('goes with a tap', async () => {
    const chat = await open();
    hear(message('x1', 'member', form('s1')));
    fill(await control<HTMLInputElement>(chat, 'x1', 'input'), 'ada@example.com');
    (await control(chat, 'x1', 'button')).click();
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0].metadata?.a2uiRendererDataModel).toEqual(carried('s1', { email: 'ada@example.com' }));
  });

  it('goes with what the user types while it is open, and not after', async () => {
    const chat = await open();
    hear(message('x1', 'member', form('s1')));
    fill(await control<HTMLInputElement>(chat, 'x1', 'input'), 'ada@example.com');
    type(chat, 'Is this right?');
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    type(chat, 'Hello?');
    await vi.waitFor(() => expect(sent).toHaveLength(2));
    expect(sent.map(posted => posted.metadata?.a2uiRendererDataModel)).toEqual([carried('s1', { email: 'ada@example.com' }), undefined]);
  });

  it('is of the open surface alone', async () => {
    const chat = await open();
    hear(message('x1', 'member', form('s1', { dataModel: { email: 'old@example.com' } })));
    hear(message('x2', 'member', form('s2', { dataModel: { email: 'new@example.com' } })));
    await control(chat, 'x2', 'input');
    type(chat, 'This one');
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0].metadata?.a2uiRendererDataModel).toEqual(carried('s2', { email: 'new@example.com' }));
  });

  it('does not go when the newest surface did not ask for it', async () => {
    const chat = await open();
    hear(message('x1', 'member', form('s1', { dataModel: { email: 'ada@example.com' } })));
    await control(chat, 'x1', 'input');
    type(chat, 'first');
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    hear(message('x2', 'member', form('s2', { sendDataModel: false, dataModel: { email: 'no@example.com' } })));
    await control(chat, 'x2', 'input');
    type(chat, 'second');
    await vi.waitFor(() => expect(sent).toHaveLength(2));
    expect(sent.map(posted => posted.metadata?.a2uiRendererDataModel)).toEqual([carried('s1', { email: 'ada@example.com' }), undefined]);
  });

  it('shows in a closed form after a reload', async () => {
    const chat = await open();
    hear(message('x1', 'member', form('s1')));
    hear(message('x2', 'client', press('send'), { metadata: { a2uiRendererDataModel: carried('s1', { email: 'ada@example.com' }) } }));
    await vi.waitFor(async () => expect((await control<HTMLInputElement>(chat, 'x1', 'input')).value).toBe('ada@example.com'));
  });
});

// ── Rules 8 and 9: errors back to the sender, host catalogs ─────────────────────────────────────────────────────────

describe('a surface the chat cannot draw', () => {
  const unknown = { id: 'a', component: 'Hologram' };
  const cases: [string, unknown[]][] = [
    ['an unknown component', surface('s1', [{ id: 'root', component: 'Hologram' }])],
    ['two unknown components', surface('s1', [{ id: 'root', component: 'Column', children: ['a', 'b'] }, unknown, { ...unknown, id: 'b' }])],
    ['a property the component does not have', surface('s1', [{ id: 'root', component: 'Text', text: 'Hi', sparkle: true }])],
    ['an unknown catalog', text('s1', 'Hi', { catalogId: 'example.com:nowhere' })],
  ];

  it.each(cases)('is answered once with a2ui\'s error: %s', async (_, body) => {
    const chat = await open();
    hear(message('x1', 'member', body));
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    hear(message('x2', 'member', text('s9', 'Anyway')));
    await vi.waitFor(() => expect(read(item(chat, 'x2'))).toContain('Anyway'));
    expect(sent.map(posted => posted.body)).toEqual([{ version: '1.0', error: expect.objectContaining({ surfaceId: 's1', code: expect.any(String), message: expect.any(String) }) }]);
  });
});

describe('a broken surface whose error is in the thread', () => {
  it('is not answered again after a reload', async () => {
    await open();
    const broken = (id: string) => surface(id, [{ id: 'root', component: 'Hologram' }]);
    const answered = { version: '1.0', error: { code: 'VALIDATION_FAILED', surfaceId: 's1', path: '/components/0/component', message: 'Unknown component' } };

    // history, as it arrives: a broken surface, the error already sent for it, and a broken one not yet answered
    hear(message('x1', 'member', broken('s1')));
    hear(message('x2', 'client', answered));
    hear(message('x3', 'member', broken('s2')));

    await vi.waitFor(() => expect(sent.length).toBeGreaterThan(0));
    await new Promise(resolve => setTimeout(resolve, 300));
    expect(sent.map(posted => posted.body.error?.surfaceId)).toEqual(['s2']);
  });
});

describe('a broken message whose error has an empty surfaceId', () => {
  it('is not answered again after a reload', async () => {
    // a2ui's error names no surface, `surfaceId: ''`, for a message that carries no id
    const nameless = [{ version: '1.0', createSurface: { catalogId: basic, components: [] } }];
    await open();
    hear(message('x1', 'member', nameless));
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    const answered = sent[0].body;
    expect(answered.error?.surfaceId).toBe('');

    // reload: the history holds the broken message, the error sent for it, and a broken one not yet answered
    document.body.innerHTML = '';
    FakeSource.last = undefined;
    sent = [];
    await open();
    hear(message('x1', 'member', nameless));
    hear(message('x2', 'client', answered));
    hear(message('x3', 'member', surface('s2', [{ id: 'root', component: 'Hologram' }])));

    await vi.waitFor(() => expect(sent.length).toBeGreaterThan(0));
    await new Promise(resolve => setTimeout(resolve, 300));
    expect(sent.map(posted => posted.body.error?.surfaceId)).toEqual(['s2']);
  });
});

describe("a host page's catalog", () => {
  class Stamp extends LitElement {
    render() {
      return html`<b>stamped by the host</b>`;
    }
  }
  customElements.define('host-stamp', Stamp);
  const host = new Catalog('example.com:host', '1.0', [{ name: 'Stamp', schema: z.object({}).strict(), tagName: 'host-stamp', element: Stamp }]);

  it('is drawn, with no error sent back', async () => {
    const chat = await open(element => (element.catalogs = [host]));
    hear(message('x1', 'member', surface('s1', [{ id: 'root', component: 'Stamp' }], { catalogId: 'example.com:host' })));
    await vi.waitFor(() => expect(read(item(chat, 'x1'))).toContain('stamped by the host'));
    expect(sent).toEqual([]);
  });
});

describe('a broken callRendererFunction, whose error carries a functionCallId and no surfaceId', () => {
  // no callFunction
  const broken = (functionCallId: string) => [{ version: '1.0', callRendererFunction: { functionCallId } }];
  const calls = () => sent.map(posted => (posted.body as { error?: { functionCallId?: string } }).error?.functionCallId);
  const quiet = () => new Promise(resolve => setTimeout(resolve, 300));

  it('is not answered again after a reload', async () => {
    await open();
    hear(message('x1', 'member', broken('f1')));
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    const answered = sent[0].body;
    expect(calls()).toEqual(['f1']);

    // reload: the history holds the broken call, the error sent for it, and a broken surface not yet answered
    document.body.innerHTML = '';
    FakeSource.last = undefined;
    sent = [];
    await open();
    hear(message('x1', 'member', broken('f1')));
    hear(message('x2', 'client', answered));
    hear(message('x3', 'member', surface('s2', [{ id: 'root', component: 'Hologram' }])));

    await vi.waitFor(() => expect(sent.length).toBeGreaterThan(0));
    await quiet();
    expect(sent.map(posted => posted.body.error?.surfaceId)).toEqual(['s2']);
  });

  it('leaves the open surface open when its error is heard', async () => {
    const chat = await open();
    hear(message('x1', 'member', broken('f1')));
    hear(message('x2', 'member', surface('s1', button('Go'))));
    const go = await control(chat, 'x2', 'button');
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    expect(inert(go)).toBe(false);

    hear(message('x3', 'client', sent[0].body));
    await quiet();
    expect(inert(go)).toBe(false);
  });

  it('is reported once for each function call', async () => {
    await open();
    hear(message('x1', 'member', broken('f1')));
    hear(message('x2', 'member', broken('f2')));

    await vi.waitFor(() => expect(sent.length).toBeGreaterThan(0));
    await quiet();
    expect(calls()).toEqual(['f1', 'f2']);
  });
});
