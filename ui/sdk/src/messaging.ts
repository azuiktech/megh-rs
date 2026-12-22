import { EventSource as BearerSource } from 'eventsource'

/** One side of a conversation: a member of the tenant, or a client. */
export type Party = { member: string } | { client: string }

/** What is said without a message. megh's own: the chat opened, typing, thinking, that messages up to one were read, a
 *  reaction to a message, or that a guest is now this client; any other is the app's own, `custom`, with its payload. */
export type Signal =
  | 'opened'
  | 'typing_on'
  | 'typing_off'
  | 'thinking_on'
  | 'thinking_off'
  | { read: string }
  | { reacted: { message: string; emoji: string } }
  | { moved: string }
  | { custom: unknown }

/** One side's emoji on a message. */
export interface Reaction {
  from: Party
  emoji: string
}

export interface Message {
  kind: 'message'
  id: string
  from: Party
  to: Party
  /** a2ui 1.0 messages, or the action a renderer sent back. */
  body: unknown
  /** The message of the same conversation this one answers. */
  reply_to: string | null
  reactions: Reaction[]
  /** The sender's avatar: `{image}`, `{vector}` or `{text}`. */
  avatar: unknown
  /** The time shown with the message. */
  time: string | null
  /** The emoji of the message's read state. */
  mark: string | null
  /** What the sender's renderer sent beside the body, such as a2ui's data model. */
  metadata: unknown
  created_at: string
}

export interface Notice {
  kind: 'event'
  from: Party
  to: Party
  signal: Signal
  /** The emoji of what was read, on a read. */
  mark?: string
}

export interface ChatConfig {
  /** The API prefix, such as `https://api.example.com/api/v1`. */
  base: string
  /** Where the events router is mounted, such as `https://api.example.com/events`. */
  events: string
  tenant: string
  /** The signed-in client. */
  client: string
  /** The member this client talks to. */
  member: string
  /** A website's guest token (from the guest route), sent as `Authorization: Bearer` on every call; without it, the
   *  calls sign in with cookies. */
  token?: string
}

/** A queued call; `refused` is the status outside 2xx the server answered it with. */
type Outgoing = { path: string; payload: unknown; refused?: number }
type Source = Pick<EventSource, 'addEventListener' | 'close'>

/** Fetch with `Authorization: Bearer {token}`. */
const bearing = (token: string) => (url: string | URL, init: RequestInit): Promise<Response> => {
  const headers = new Headers(init.headers)
  headers.set('authorization', `Bearer ${token}`)
  return fetch(String(url), { ...init, headers })
}

/** The events stream: with a token, read with fetch, since the browser's EventSource cannot send a header. */
const stream = (url: string, token?: string): Source =>
  token ? new BearerSource(url, { fetch: bearing(token) }) : new EventSource(url, { withCredentials: true })

/** A client's conversation with one member: hears it over the events stream, says `opened` once that stream first
 *  opens (so the member's answer cannot arrive before it is heard), sends over HTTP, keeps what it cannot send until the
 *  browser is back online, and drops what the server refuses. */
export class Chat {
  #config: ChatConfig
  #source: Source
  #queue: Outgoing[] = []
  #flushing: Promise<void> | undefined
  #messages: ((message: Message) => void)[] = []
  #notices: ((notice: Notice) => void)[] = []

  constructor(config: ChatConfig) {
    this.#config = config
    const topic = `tenants/${config.tenant}/clients/${config.client}/members/${config.member}`
    this.#source = stream(`${config.events}/stream?topic=${encodeURIComponent(topic)}&history_limit=50`, config.token)
    this.#source.addEventListener(topic, (event) => this.#deliver(JSON.parse((event as MessageEvent).data)))
    this.#source.addEventListener('open', () => void this.send_event('opened'), { once: true })
    window.addEventListener('online', () => void this.#flush())
  }

  on(listener: (message: Message) => void): void {
    this.#messages.push(listener)
  }

  on_event(listener: (notice: Notice) => void): void {
    this.#notices.push(listener)
  }

  /** Sends `body`; with `reply_to`, as the answer to that message; `metadata` goes beside the body. Rejects when the
   *  server refuses it. */
  async send(body: unknown, reply_to?: string, metadata?: unknown): Promise<void> {
    const outgoing: Outgoing = { path: 'messages', payload: { body, reply_to, metadata } }
    await this.#enqueue(outgoing)
    if (outgoing.refused) throw new Error(`message refused with ${outgoing.refused}`)
  }

  send_event(signal: Signal): Promise<void> {
    return this.#enqueue({ path: 'events', payload: { signal } })
  }

  close(): void {
    this.#source.close()
  }

  #deliver(delivery: Message | Notice): void {
    if (delivery.kind === 'message') return this.#messages.forEach((listener) => listener(delivery))
    const mine = 'client' in delivery.from && delivery.from.client === this.#config.client
    if (!mine) this.#notices.forEach((listener) => listener(delivery))
  }

  #enqueue(outgoing: Outgoing): Promise<void> {
    this.#queue.push(outgoing)
    return this.#flush()
  }

  /** Sends the queue in order, one drain after another; a drain stops at the first send that cannot reach the server and
   *  keeps the rest. */
  #flush(): Promise<void> {
    const drain = (): Promise<void> => this.#drain()
    const flushing = this.#flushing?.then(drain, drain) ?? drain()
    const settled = (): void => {
      if (this.#flushing === flushing) this.#flushing = undefined
    }
    void flushing.then(settled, settled)
    this.#flushing = flushing
    return flushing
  }

  async #drain(): Promise<void> {
    const [first] = this.#queue
    const answer = first && (await this.#post(first))
    if (!answer) return
    if (!answer.ok) first.refused = answer.status
    this.#queue.shift()
    return this.#drain()
  }

  /** The server's answer; none when it cannot be reached. */
  async #post({ path, payload }: Outgoing): Promise<Response | undefined> {
    const { base, tenant, member, token } = this.#config
    const url = `${base}/tenants/${tenant}/members/${member}/${path}`
    const init: RequestInit = { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(payload) }
    const sent = token ? bearing(token)(url, init) : fetch(url, { ...init, credentials: 'include' })
    return sent.catch(() => undefined)
  }
}
