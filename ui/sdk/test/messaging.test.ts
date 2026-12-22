// Specification: messaging in the browser, signed in as a client talking to one member of the tenant.
//
// - The chat follows `tenants/{tenant}/clients/{client}/members/{member}` on the events stream, with the last 50
//   messages first; the browser's EventSource reconnects and catches up with `Last-Event-ID` by itself.
// - `on(listener)` hears every message of the conversation, the client's own too (live and from history), so both
//   sides are drawn; `on_event(listener)` hears the member's events (typing and the like), not the client's own.
// - `send(body)` is `POST /tenants/{tenant}/members/{member}/messages` with `{body}`, and `send(body, reply_to)` adds
//   `reply_to`, the message it answers; `send_event(signal)` is `POST …/events` with `{signal}`.
// - Once its stream first opens, the chat says so: `opened` is sent then, not before, and not again on a reconnect.
// - A send that cannot reach the server is queued, and the queue is sent in order when the browser is back online.
// - With a `token` (a website's guest, #345), every call carries `Authorization: Bearer {token}` and no cookie: the
//   stream is read with fetch (npm `eventsource`), since the browser's EventSource cannot send a header.
// - A send the server answers with a status outside 2xx is refused (#392): it is dropped from the queue and `send`
//   rejects, while `send_event` stays silent.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { Chat } from '../src/messaging'

vi.mock('eventsource', () => ({ EventSource: class { constructor(url: string, init?: SourceInit) { return new FakeSource(url, init) } } }))

const base = 'http://api.test/api/v1'
const events = 'http://api.test/events'
const topic = 'tenants/t1/clients/c1/members/m1'

type SourceInit = EventSourceInit & { fetch?: (input: string, init: RequestInit) => Promise<Response> }

class FakeSource {
  static last: FakeSource
  listeners: Record<string, ((event: MessageEvent) => void)[]> = {}
  closed = false
  constructor(public url: string, public init?: SourceInit) {
    FakeSource.last = this
  }
  addEventListener(type: string, listener: (event: MessageEvent) => void) {
    ;(this.listeners[type] ??= []).push(listener)
  }
  emit(type: string, data: unknown) {
    ;(this.listeners[type] ?? []).forEach((listener) => listener({ data: JSON.stringify(data) } as MessageEvent))
  }
  close() {
    this.closed = true
  }
}

let requests: { path: string; method: string; body: unknown }[]
let sent: RequestInit[]
let online: boolean
/** The status the server answers with, by the sent body; 204 without one. */
let answer: (body: unknown) => number
let windowListeners: Record<string, (() => void)[]>

beforeEach(() => {
  requests = []
  sent = []
  online = true
  answer = () => 204
  windowListeners = {}
  vi.stubGlobal('EventSource', FakeSource)
  vi.stubGlobal('window', { addEventListener: (type: string, listener: () => void) => (windowListeners[type] ??= []).push(listener) })
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    if (!online) throw new TypeError('Failed to fetch')
    sent.push(init ?? {})
    requests.push({ path: url.replace(base, ''), method: init?.method ?? 'GET', body: init?.body ? JSON.parse(init.body as string) : undefined })
    return new Response(null, { status: answer(requests.at(-1)!.body) })
  }))
})

afterEach(() => vi.unstubAllGlobals())

const open = () => new Chat({ base, events, tenant: 't1', client: 'c1', member: 'm1' })
const fromMember = { kind: 'message', id: 'x1', from: { member: 'm1' }, to: { client: 'c1' }, body: [{ version: '1.0' }], created_at: '2026-11-15T10:00:00Z' }
const fromMe = { ...fromMember, id: 'x2', from: { client: 'c1' }, to: { member: 'm1' } }

describe('chat', () => {
  it('follows its thread with the latest history, signed in with cookies', () => {
    open()
    expect(FakeSource.last.url).toBe(`${events}/stream?topic=${encodeURIComponent(topic)}&history_limit=50`)
    expect(FakeSource.last.init).toEqual({ withCredentials: true })
  })

  it('hears both sides of the conversation and only the member events', () => {
    const chat = open()
    const heard: unknown[] = []
    const noticed: unknown[] = []
    chat.on((message) => heard.push(message))
    chat.on_event((notice) => noticed.push(notice))
    FakeSource.last.emit(topic, fromMember)
    FakeSource.last.emit(topic, fromMe)
    FakeSource.last.emit(topic, { kind: 'event', from: { member: 'm1' }, to: { client: 'c1' }, signal: 'typing_on' })
    FakeSource.last.emit(topic, { kind: 'event', from: { client: 'c1' }, to: { member: 'm1' }, signal: 'typing_on' })
    expect(heard).toEqual([fromMember, fromMe])
    expect(noticed).toEqual([{ kind: 'event', from: { member: 'm1' }, to: { client: 'c1' }, signal: 'typing_on' }])
  })

  it('sends messages and events to its member', async () => {
    const chat = open()
    await chat.send({ name: 'approve', context: {} })
    await chat.send_event('typing_on')
    expect(requests).toEqual([
      { path: '/tenants/t1/members/m1/messages', method: 'POST', body: { body: { name: 'approve', context: {} } } },
      { path: '/tenants/t1/members/m1/events', method: 'POST', body: { signal: 'typing_on' } },
    ])
  })

  it('sends a reply with the message it answers', async () => {
    const chat = open()
    await chat.send({ text: 'Monday' }, 'x1')
    expect(requests).toEqual([{ path: '/tenants/t1/members/m1/messages', method: 'POST', body: { body: { text: 'Monday' }, reply_to: 'x1' } }])
  })

  it('queues what it cannot send and sends it in order when back online', async () => {
    const chat = open()
    online = false
    await chat.send({ n: 1 })
    await chat.send({ n: 2 })
    expect(requests).toEqual([])
    online = true
    windowListeners.online.forEach((listener) => listener())
    await vi.waitFor(() => expect(requests.map((r) => r.body)).toEqual([{ body: { n: 1 } }, { body: { n: 2 } }]))
  })

  it.each([404, 500])('rejects a send refused with %i and does not send it again', async (status) => {
    const chat = open()
    answer = () => status
    await expect(chat.send({ n: 1 })).rejects.toThrow()
    answer = () => 204
    windowListeners.online.forEach((listener) => listener())
    await chat.send({ n: 2 })
    expect(requests.map((r) => r.body)).toEqual([{ body: { n: 1 } }, { body: { n: 2 } }])
  })

  it('rejects only the refused one of two sends made together', async () => {
    const chat = open()
    answer = (body) => (JSON.stringify(body).includes('"n":1') ? 403 : 204)
    const sends = await Promise.allSettled([chat.send({ n: 1 }), chat.send({ n: 2 })])
    expect(sends.map((send) => send.status)).toEqual(['rejected', 'fulfilled'])
    expect(requests.map((r) => r.body)).toEqual([{ body: { n: 1 } }, { body: { n: 2 } }])
  })

  it('rejects a refused send but not a refused event', async () => {
    const chat = open()
    answer = () => 403
    await expect(chat.send_event('typing_on')).resolves.toBeUndefined()
    await expect(chat.send({ n: 1 })).rejects.toThrow()
  })

  it('says it opened once its stream is open, and only once', async () => {
    open()
    expect(requests).toEqual([])
    FakeSource.last.emit('open', {})
    FakeSource.last.emit('open', {})
    await vi.waitFor(() => expect(requests).toEqual([{ path: '/tenants/t1/members/m1/events', method: 'POST', body: { signal: 'opened' } }]))
  })

  it('stops following when closed', () => {
    open().close()
    expect(FakeSource.last.closed).toBe(true)
  })

  it('with a token, reads its stream with the bearer token and no cookie', async () => {
    new Chat({ base, events, tenant: 't1', client: 'c1', member: 'm1', token: 'tok' })
    expect(FakeSource.last.url).toBe(`${events}/stream?topic=${encodeURIComponent(topic)}&history_limit=50`)
    expect(FakeSource.last.init?.withCredentials).not.toBe(true)
    await FakeSource.last.init!.fetch!(FakeSource.last.url, { headers: { Accept: 'text/event-stream' } })
    expect(new Headers(sent[0].headers).get('authorization')).toBe('Bearer tok')
    expect(new Headers(sent[0].headers).get('accept')).toBe('text/event-stream')
    expect(sent[0].credentials).not.toBe('include')
  })

  it('with a token, sends with the bearer token and no cookie', async () => {
    const chat = new Chat({ base, events, tenant: 't1', client: 'c1', member: 'm1', token: 'tok' })
    await chat.send({ text: 'Hi' })
    await chat.send_event('typing_on')
    expect(sent.map((init) => new Headers(init.headers).get('authorization'))).toEqual(['Bearer tok', 'Bearer tok'])
    expect(sent.map((init) => init.credentials)).not.toContain('include')
  })
})
