// Specification (TPD-messaging, #385): `Chat.send(body, reply_to?, metadata?)`; the metadata goes beside the body in
// `POST …/messages` as `{body, reply_to?, metadata?}`, and stays with a message queued while offline.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { Chat } from '../src/messaging'

let posted: unknown[]
let online: boolean
let reconnect: () => void

beforeEach(() => {
  posted = []
  online = true
  vi.stubGlobal('EventSource', class { addEventListener() {} close() {} })
  vi.stubGlobal('window', { addEventListener: (_type: string, listener: () => void) => (reconnect = listener) })
  vi.stubGlobal('fetch', vi.fn(async (_url: string, init: RequestInit) => {
    if (!online) throw new TypeError('Failed to fetch')
    posted.push(JSON.parse(init.body as string))
    return new Response(null, { status: 204 })
  }))
})

afterEach(() => vi.unstubAllGlobals())

const open = () => new Chat({ base: 'http://api.test/api/v1', events: 'http://api.test/events', tenant: 't1', client: 'c1', member: 'm1' })
const metadata = { a2uiRendererDataModel: { version: '1.0', surfaces: { s1: { email: 'ada@example.com' } } } }

describe('chat metadata', () => {
  it('is posted beside the body', async () => {
    await open().send({ text: 'Monday' }, undefined, metadata)
    expect(posted).toEqual([{ body: { text: 'Monday' }, metadata }])
  })

  it('is posted beside a reply', async () => {
    await open().send({ text: 'Monday' }, 'x1', metadata)
    expect(posted).toEqual([{ body: { text: 'Monday' }, reply_to: 'x1', metadata }])
  })

  it('stays with a message queued while offline', async () => {
    const chat = open()
    online = false
    await chat.send({ text: 'Monday' }, undefined, metadata)
    online = true
    reconnect()
    await vi.waitFor(() => expect(posted).toEqual([{ body: { text: 'Monday' }, metadata }]))
  })
})
