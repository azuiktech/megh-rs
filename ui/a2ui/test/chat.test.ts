// Specification: `<megh-chat base events tenant member>`, the web chat a host page embeds (TPD-messaging, #337).
//
// - On connect it asks the guest route (`POST {base}/tenants/{tenant}/guests`, with the cookie) for its client,
//   follows that client's conversation with the member, and sends `opened` once that stream is open.
// - Every message of both sides is a2ui; each surface is drawn in order, marked `data-from="client"` or `"member"`;
//   `deleteSurface` removes it.
// - A press is sent as `{"version": "1.0", "action": {…}}`. The composer sends the typed text as a surface of one
//   `Text` (a uuid v7 surface id); typing sends `typing_on` on the first input and `typing_off` on send.
// - The member's typing shows `.typing`, its thinking `.thinking`, until it stops or its next message.
// - A member's message drawn while the page is visible is answered with `{read: id}`.
// - Each message has a reaction picker; a reaction is posted as `{reacted: {message, emoji}}` and shown in
//   `.reactions`, from history and from notices.
// - `send_event(signal)` sends any signal, the host's own as `{custom: …}`; a member's custom event is dispatched as
//   `megh-event` with its payload.
// - `moved` makes it ask the guest route again and follow the client it now is.
// - Each message has a Reply button: the message is quoted above the composer (`.replying`, cancelled with ×) and the
//   next typed text is sent with `reply_to`. A reply is drawn with a quote of the original (`blockquote.reply`): its
//   text, or "a message"; each message is `li[data-message]`.
// - A guest token (#345): when the guest route answers one, it is kept in the website's own storage and sent back as
//   `Authorization: Bearer` to the guest route on the next visit, so a returning visitor is the same guest; the
//   newest one answered is the one kept. The chat then follows and sends with that token, never with cookies.
// - A refused send (#392) puts back the typed text, the quoted message and the open surfaces, with no error text.
// - A message id is drawn once, however often it is heard (#392).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ChatElement } from '../src/chat';
import '../src/chat';

const base = 'http://api.test/api/v1';
const events = 'http://api.test/events';
const basic = 'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';
const topic = (client: string) => `tenants/t1/clients/${client}/members/m1`;

class FakeSource {
  static all: FakeSource[] = [];
  listeners: Record<string, ((event: MessageEvent) => void)[]> = {};
  closed = false;
  constructor(public url: string) {
    FakeSource.all.push(this);
  }
  static get last(): FakeSource {
    return FakeSource.all[FakeSource.all.length - 1];
  }
  addEventListener(type: string, listener: (event: MessageEvent) => void) {
    (this.listeners[type] ??= []).push(listener);
  }
  emit(type: string, data: unknown) {
    (this.listeners[type] ?? []).forEach(listener => listener({ data: JSON.stringify(data) } as MessageEvent));
  }
  close() {
    this.closed = true;
  }
}

let requests: { path: string; body: unknown; init?: RequestInit }[];
let clients: string[];
let tokens: (string | undefined)[];
/** The status the server answers a message with. */
let answered: number;

beforeEach(() => {
  requests = [];
  clients = ['c1', 'c2'];
  tokens = [];
  answered = 200;
  FakeSource.all = [];
  vi.stubGlobal('EventSource', FakeSource);
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const path = url.replace(base, '');
    requests.push({ path, body: init?.body && typeof init.body === 'string' ? JSON.parse(init.body) : undefined, init });
    if (url.startsWith(events)) return new Response(new ReadableStream({ start: () => {} }), { status: 200, headers: { 'content-type': 'text/event-stream' } });
    if (path === '/tenants/t1/guests') {
      const token = tokens.shift();
      return new Response(JSON.stringify(token ? { client_id: clients.shift(), token, expires_in: 300 } : { client_id: clients.shift() }), { status: 200 });
    }
    return new Response(JSON.stringify({}), { status: path.endsWith('/messages') ? answered : 200 });
  }));
});

afterEach(() => {
  document.body.innerHTML = '';
  localStorage.clear();
  vi.unstubAllGlobals();
});

async function open(): Promise<ChatElement> {
  const chat = document.createElement('megh-chat') as ChatElement;
  Object.entries({ base, events, tenant: 't1', member: 'm1' }).forEach(([name, value]) => chat.setAttribute(name, value));
  document.body.append(chat);
  await vi.waitFor(() => expect(FakeSource.all.length).toBe(1));
  return chat;
}

function surface(id: string, components: unknown[], dataModel?: unknown): unknown[] {
  return [
    { version: '1.0', createSurface: { surfaceId: id, catalogId: basic, sendDataModel: true, ...(dataModel ? { dataModel } : {}) } },
    { version: '1.0', updateComponents: { surfaceId: id, components } },
  ];
}

const text = (id: string, said: string) => surface(id, [{ id: 'root', component: 'Text', text: said }]);

function message(id: string, from: 'member' | 'client', body: unknown, reactions: unknown[] = [], reply_to: string | null = null) {
  const [me, other] = from === 'member' ? [{ member: 'm1' }, { client: 'c1' }] : [{ client: 'c1' }, { member: 'm1' }];
  return { kind: 'message', id, from: me, to: other, body, reply_to, reactions, created_at: '2026-11-29T10:00:00Z' };
}

const notice = (signal: unknown) => ({ kind: 'event', from: { member: 'm1' }, to: { client: 'c1' }, signal });
const posted = (path: string) => requests.filter(request => request.path === `/tenants/t1/members/m1/${path}`).map(request => request.body);
const drawn = (chat: ChatElement) => Array.from(chat.querySelectorAll('[data-from]'));

describe('megh-chat', () => {
  it('asks the guest route for its client, follows that conversation and says it opened once the stream is open', async () => {
    await open();
    expect(requests[0].path).toBe('/tenants/t1/guests');
    expect(FakeSource.last.url).toBe(`${events}/stream?topic=${encodeURIComponent(topic('c1'))}&history_limit=50`);
    expect(posted('events')).toEqual([]);
    FakeSource.last.emit('open', {});
    await vi.waitFor(() => expect(posted('events')).toEqual([{ signal: 'opened' }]));
  });

  it('draws both sides in order', async () => {
    const chat = await open();
    FakeSource.last.emit(topic('c1'), message('x1', 'member', text('s1', 'Welcome to XYZ Salon')));
    FakeSource.last.emit(topic('c1'), message('x2', 'client', text('s2', 'Hi there')));
    await vi.waitFor(() => expect(drawn(chat).map(node => node.getAttribute('data-from'))).toEqual(['member', 'client']));
    await vi.waitFor(() => expect(drawn(chat).map(node => node.textContent)).toEqual([expect.stringContaining('Welcome to XYZ Salon'), expect.stringContaining('Hi there')]));
  });

  it('removes a deleted surface', async () => {
    const chat = await open();
    FakeSource.last.emit(topic('c1'), message('x1', 'member', text('s1', 'Soon gone')));
    await vi.waitFor(() => expect(drawn(chat).length).toBe(1));
    FakeSource.last.emit(topic('c1'), message('x2', 'member', [{ version: '1.0', deleteSurface: { surfaceId: 's1' } }]));
    await vi.waitFor(() => expect(drawn(chat).length).toBe(0));
  });

  it('sends a press as the a2ui action', async () => {
    const chat = await open();
    FakeSource.last.emit(topic('c1'), message('x1', 'member', surface('s1', [
      { id: 'root', component: 'Button', child: 'label', action: { event: { name: 'service', context: { service: 'mens_haircut' } } } },
      { id: 'label', component: 'Text', text: "Men's Haircut" },
    ])));
    await vi.waitFor(() => expect(chat.querySelector('a2ui-surface button')).not.toBeNull());
    (chat.querySelector('a2ui-surface button') as HTMLButtonElement).click();
    await vi.waitFor(() => expect(posted('messages')).toHaveLength(1));
    const { body } = posted('messages')[0] as { body: { version: string; action: Record<string, unknown> } };
    expect(body.version).toBe('1.0');
    expect(body.action).toMatchObject({ name: 'service', surfaceId: 's1', context: { service: 'mens_haircut' } });
  });

  it('sends typed text as a surface of one Text, with typing on and off', async () => {
    const chat = await open();
    const area = chat.querySelector('form textarea') as HTMLTextAreaElement;
    area.value = 'Do you sell shampoo?';
    area.dispatchEvent(new Event('input', { bubbles: true }));
    area.dispatchEvent(new Event('input', { bubbles: true }));
    (chat.querySelector('form') as HTMLFormElement).requestSubmit();
    await vi.waitFor(() => expect(posted('messages')).toHaveLength(1));
    const [create] = (posted('messages')[0] as { body: { createSurface: { surfaceId: string; catalogId: string; components: unknown[] } }[] }).body;
    expect(create.createSurface.surfaceId).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-/);
    expect(create.createSurface.catalogId).toBe(basic);
    expect(create.createSurface.components).toEqual([{ id: 'root', component: 'Text', text: 'Do you sell shampoo?' }]);
    await vi.waitFor(() => expect(posted('events').filter(body => JSON.stringify(body).includes('typing'))).toEqual([{ signal: 'typing_on' }, { signal: 'typing_off' }]));
    expect(area.value).toBe('');
  });

  it('shows the member typing and thinking until it stops or its next message', async () => {
    const chat = await open();
    FakeSource.last.emit(topic('c1'), notice('typing_on'));
    await vi.waitFor(() => expect(chat.querySelector('.typing')).not.toBeNull());
    FakeSource.last.emit(topic('c1'), notice('typing_off'));
    await vi.waitFor(() => expect(chat.querySelector('.typing')).toBeNull());
    FakeSource.last.emit(topic('c1'), notice('thinking_on'));
    await vi.waitFor(() => expect(chat.querySelector('.thinking')).not.toBeNull());
    FakeSource.last.emit(topic('c1'), message('x1', 'member', text('s1', 'Here you go')));
    await vi.waitFor(() => expect(chat.querySelector('.thinking')).toBeNull());
  });

  it('marks a member message read once drawn', async () => {
    await open();
    FakeSource.last.emit(topic('c1'), message('x1', 'member', text('s1', 'Hello')));
    FakeSource.last.emit(topic('c1'), message('x2', 'client', text('s2', 'Hi')));
    await vi.waitFor(() => expect(posted('events')).toContainEqual({ signal: { read: 'x1' } }));
    expect(posted('events')).not.toContainEqual({ signal: { read: 'x2' } });
  });

  it('reacts to a message and shows reactions from history and from notices', async () => {
    const chat = await open();
    FakeSource.last.emit(topic('c1'), message('x1', 'member', text('s1', 'Booked!'), [{ from: { member: 'm1' }, emoji: '❤️' }]));
    FakeSource.last.emit(topic('c1'), message('x2', 'client', text('s2', 'Thanks!')));
    await vi.waitFor(() => expect(drawn(chat)[0]?.querySelector('.reactions')?.textContent).toContain('❤️'));
    const like = Array.from(drawn(chat)[0].querySelectorAll('button')).find(button => button.textContent === '👍') as HTMLButtonElement;
    like.click();
    await vi.waitFor(() => expect(posted('events')).toContainEqual({ signal: { reacted: { message: 'x1', emoji: '👍' } } }));
    FakeSource.last.emit(topic('c1'), notice({ reacted: { message: 'x2', emoji: '👍' } }));
    await vi.waitFor(() => expect(drawn(chat)[1]?.querySelector('.reactions')?.textContent).toContain('👍'));
  });

  it('sends the host events and dispatches the member custom events', async () => {
    const chat = await open();
    const heard: unknown[] = [];
    chat.addEventListener('megh-event', event => heard.push((event as CustomEvent).detail));
    await chat.send_event({ custom: { name: 'hidden' } });
    FakeSource.last.emit(topic('c1'), notice({ custom: { name: 'full_screen' } }));
    expect(posted('events')).toContainEqual({ signal: { custom: { name: 'hidden' } } });
    await vi.waitFor(() => expect(heard).toEqual([{ name: 'full_screen' }]));
  });

  it('follows the client it moved to', async () => {
    await open();
    const first = FakeSource.last;
    first.emit(topic('c1'), notice({ moved: 'c2' }));
    await vi.waitFor(() => expect(FakeSource.all.length).toBe(2));
    expect(first.closed).toBe(true);
    expect(requests.filter(request => request.path === '/tenants/t1/guests')).toHaveLength(2);
    expect(FakeSource.last.url).toContain(encodeURIComponent(topic('c2')));
  });

  it('replies to a message: quotes it above the composer and sends the text with reply_to', async () => {
    const chat = await open();
    FakeSource.last.emit(topic('c1'), message('x1', 'member', text('s1', 'Which day suits you?')));
    await vi.waitFor(() => expect(drawn(chat).length).toBe(1));
    (Array.from(drawn(chat)[0].querySelectorAll('button')).find(button => button.textContent === 'Reply') as HTMLButtonElement).click();
    await vi.waitFor(() => expect(chat.querySelector('.replying')?.textContent).toContain('Which day suits you?'));
    const area = chat.querySelector('form textarea') as HTMLTextAreaElement;
    area.value = 'Monday';
    (chat.querySelector('form') as HTMLFormElement).requestSubmit();
    await vi.waitFor(() => expect(posted('messages')).toHaveLength(1));
    expect((posted('messages')[0] as { reply_to: string }).reply_to).toBe('x1');
    await vi.waitFor(() => expect(chat.querySelector('.replying')).toBeNull());
  });

  it('cancels a reply', async () => {
    const chat = await open();
    FakeSource.last.emit(topic('c1'), message('x1', 'member', text('s1', 'Which day?')));
    await vi.waitFor(() => expect(drawn(chat).length).toBe(1));
    (Array.from(drawn(chat)[0].querySelectorAll('button')).find(button => button.textContent === 'Reply') as HTMLButtonElement).click();
    await vi.waitFor(() => expect(chat.querySelector('.replying')).not.toBeNull());
    (chat.querySelector('.replying button') as HTMLButtonElement).click();
    await vi.waitFor(() => expect(chat.querySelector('.replying')).toBeNull());
  });

  it('draws a reply with a quote of the original', async () => {
    const chat = await open();
    FakeSource.last.emit(topic('c1'), message('x1', 'member', text('s1', 'Which day suits you?')));
    FakeSource.last.emit(topic('c1'), message('x2', 'client', text('s2', 'Monday'), [], 'x1'));
    await vi.waitFor(() => expect(drawn(chat)[1]?.querySelector('blockquote.reply')?.textContent).toContain('Which day suits you?'));
    expect(drawn(chat).map(node => node.getAttribute('data-message'))).toEqual(['x1', 'x2']);
    expect(drawn(chat)[0].querySelector('blockquote.reply')).toBeNull();
  });

  it('quotes only what a message says, not its labels', async () => {
    const chat = await open();
    FakeSource.last.emit(topic('c1'), message('x1', 'member', surface('s1', [
      { id: 'root', component: 'Column', children: ['labels', 'c0'] },
      { id: 'labels', component: 'Row', children: ['label0'] },
      { id: 'label0', component: 'Text', variant: 'caption', text: 'urgent' },
      { id: 'c0', component: 'Text', text: 'Which day suits you?' },
    ])));
    FakeSource.last.emit(topic('c1'), message('x2', 'client', text('s2', 'Monday'), [], 'x1'));
    await vi.waitFor(() => expect(drawn(chat)[1]?.querySelector('blockquote.reply')?.textContent?.trim()).toBe('Which day suits you?'));
  });

  describe('a refused send', () => {
    const question = surface('s1', [
      { id: 'root', component: 'Button', child: 'label', action: { event: { name: 'day', context: {} } } },
      { id: 'label', component: 'Text', text: 'Monday' },
    ]);
    const closed = (chat: ChatElement) => drawn(chat)[0].querySelector('a2ui-surface')!.hasAttribute('data-closed');
    const area = (chat: ChatElement) => chat.querySelector('form textarea') as HTMLTextAreaElement;

    async function asked(): Promise<ChatElement> {
      const chat = await open();
      FakeSource.last.emit(topic('c1'), message('x1', 'member', question));
      await vi.waitFor(() => expect(chat.querySelector('a2ui-surface button')).not.toBeNull());
      answered = 500;
      return chat;
    }

    function type(chat: ChatElement, said: string): void {
      area(chat).value = said;
      (chat.querySelector('form') as HTMLFormElement).requestSubmit();
    }

    it('puts back the typed text, with no error text', async () => {
      const chat = await asked();
      const before = chat.textContent!.replace(/\s+/g, ' ');
      type(chat, 'Do you sell shampoo?');
      await vi.waitFor(() => expect(area(chat).value).toBe('Do you sell shampoo?'));
      await chat.updateComplete;
      expect(chat.textContent!.replace(/\s+/g, ' ')).toBe(before);
    });

    it('puts back the quoted message', async () => {
      const chat = await asked();
      (Array.from(drawn(chat)[0].querySelectorAll('button')).find(button => button.textContent === 'Reply') as HTMLButtonElement).click();
      await vi.waitFor(() => expect(chat.querySelector('.replying')).not.toBeNull());
      type(chat, 'Tuesday');
      await vi.waitFor(() => expect(posted('messages')).toHaveLength(1));
      await vi.waitFor(() => expect(chat.querySelector('.replying')?.textContent ?? '').toContain('Monday'));
      answered = 200;
      type(chat, 'Tuesday');
      await vi.waitFor(() => expect(posted('messages')).toHaveLength(2));
      expect((posted('messages')[1] as { reply_to?: string }).reply_to).toBe('x1');
    });

    it('opens the surfaces again after typed text', async () => {
      const chat = await asked();
      type(chat, 'Tuesday');
      await vi.waitFor(() => expect(posted('messages')).toHaveLength(1));
      await new Promise(resolve => setTimeout(resolve, 50));
      expect(closed(chat)).toBe(false);
    });

    it('opens the surface again after a press', async () => {
      const chat = await asked();
      (chat.querySelector('a2ui-surface button') as HTMLButtonElement).click();
      await vi.waitFor(() => expect(posted('messages')).toHaveLength(1));
      await new Promise(resolve => setTimeout(resolve, 50));
      expect(closed(chat)).toBe(false);
    });
  });

  it('draws a message id heard twice once, and keeps it open', async () => {
    const chat = await open();
    FakeSource.last.emit(topic('c1'), message('g1', 'member', text('s1', 'Welcome')));
    await vi.waitFor(() => expect(drawn(chat).length).toBe(1));
    // a second tab's `opened` publishes the greeting again, its surface drawn anew
    FakeSource.last.emit(topic('c1'), message('g1', 'member', text('s2', 'Welcome')));
    await new Promise(resolve => setTimeout(resolve, 50));
    await chat.updateComplete;
    expect(drawn(chat)).toHaveLength(1);
    expect(drawn(chat)[0].querySelectorAll('a2ui-surface')).toHaveLength(1);
    expect(drawn(chat)[0].querySelector('a2ui-surface')!.hasAttribute('data-closed')).toBe(false);
  });

  describe('with a guest token', () => {
    const bearer = (request: { init?: RequestInit }) => new Headers(request.init?.headers).get('authorization');
    const guests = () => requests.filter(request => request.path === '/tenants/t1/guests');

    async function visit(): Promise<ChatElement> {
      const chat = document.createElement('megh-chat') as ChatElement;
      Object.entries({ base, events, tenant: 't1', member: 'm1' }).forEach(([name, value]) => chat.setAttribute(name, value));
      const streams = () => requests.filter(request => request.path.startsWith(events)).length;
      const before = streams();
      document.body.append(chat);
      await vi.waitFor(() => expect(streams()).toBe(before + 1));
      return chat;
    }

    it('is the same guest when the visitor comes back, with the newest token', async () => {
      tokens = ['tok1', 'tok2', 'tok3'];
      (await visit()).remove();
      (await visit()).remove();
      await visit();
      expect(guests().map(bearer)).toEqual([null, 'Bearer tok1', 'Bearer tok2']);
    });

    it('follows and sends with the token, not cookies', async () => {
      tokens = ['tok1'];
      const chat = await visit();
      await chat.send_event('typing_on');
      const stream = requests.find(request => request.path.startsWith(events))!;
      expect(stream.path).toBe(`${events}/stream?topic=${encodeURIComponent(topic('c1'))}&history_limit=50`);
      expect(bearer(stream)).toBe('Bearer tok1');
      expect(bearer(requests.find(request => request.path === '/tenants/t1/members/m1/events')!)).toBe('Bearer tok1');
      expect(requests.filter(request => request.path !== '/tenants/t1/guests').map(request => request.init?.credentials)).not.toContain('include');
    });
  });
});
