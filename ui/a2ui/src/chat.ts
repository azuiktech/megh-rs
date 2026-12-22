import { LitElement, html, nothing } from 'lit';
import { property, state } from 'lit/decorators.js';
import { MessageProcessor, basicCatalog, type ActionPayload, type Catalog, type ComponentApi, type ProcessableMessagePayload } from '@a2ui/web_core/v1_0';
import '@a2ui/lit';
import { Chat, type Message, type Notice, type Party, type Reaction, type Signal } from '@megh/auth';
import { v7 } from 'uuid';
import { meghCatalog } from './index';

const BASIC = 'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';
const EMOJIS = ['👍', '❤️', '😀', '😮', '😢', '🙏'];

/** One surface in the thread: who drew it, the message it came in, what it says, what it answers and its reactions. */
type Entry = { surfaceId: string; from: 'client' | 'member'; message: string; said: string; reply_to: string | null; reactions: Reaction[] };

type Created = { createSurface?: { surfaceId: string } };
type Part = { id?: string; component?: string; text?: unknown };
type Said = { createSurface?: { components?: Part[] }; updateComponents?: { components?: Part[] } };

/** The frame megh puts around a message (avatar, time, labels): not what the message says. */
const FRAME = /^(avatar|time|label\d+)$/;

const renderer = (place: { base: string; tenant: string; member: string }, answer: (action: ActionPayload) => Promise<void>) =>
  new MessageProcessor([basicCatalog, meghCatalog(place)], answer);
type Renderer = ReturnType<typeof renderer>;
type Surface = Parameters<Parameters<Renderer['onSurfaceCreated']>[0]>[0];

const side = (party: Party): Entry['from'] => ('member' in party ? 'member' : 'client');
/** A message's text, to quote it: its `Text` components' literal texts outside the frame, or "a message". */
const said = (body: unknown): string => {
  const parts = Array.isArray(body) ? (body as Said[]).flatMap(part => [...(part.createSurface?.components ?? []), ...(part.updateComponents?.components ?? [])]) : [];
  const texts = parts.filter(part => part.component === 'Text' && typeof part.text === 'string' && !FRAME.test(part.id ?? '')).map(part => part.text as string);
  return texts.join(' ').replaceAll('**', '') || 'a message';
};
const created = (body: unknown): string[] => (Array.isArray(body) ? (body as Created[]).flatMap(part => (part.createSurface ? [part.createSurface.surfaceId] : [])) : []);

/** The web chat a host page embeds: a visitor's conversation with one member, every message a2ui, both sides drawn. */
export class ChatElement extends LitElement {
  @property() base = '';
  @property() events = '';
  @property() tenant = '';
  @property() member = '';
  /** The host page's own catalogs. */
  @property({ attribute: false }) catalogs: Catalog<ComponentApi>[] = [];

  @state() private entries: Entry[] = [];
  @state() private typing = false;
  @state() private thinking = false;
  @state() private replying: Entry | undefined;

  #chat: Chat | undefined;
  #token: string | undefined;
  #processor = this.#renderer();
  #surfaces = new Map<string, Surface>();
  #typed = false;

  createRenderRoot(): this {
    return this;
  }

  connectedCallback(): void {
    super.connectedCallback();
    void this.#connect();
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.#chat?.close();
  }

  /** Sends a signal to the member: megh's own, or the host's `{ custom: … }`. */
  send_event(signal: Signal): Promise<void> {
    return this.#chat?.send_event(signal) ?? Promise.resolve();
  }

  /** The guest token the chat sends, once the guest route answered one. */
  get token(): string | undefined {
    return this.#token;
  }

  /** Asks the guest route for its client, with the guest token the website kept, and keeps the one it answers. */
  async #connect(): Promise<void> {
    const key = `megh-guest:${this.tenant}`;
    const held = localStorage.getItem(key);
    const headers: HeadersInit = held ? { authorization: `Bearer ${held}` } : {};
    const response = await fetch(`${this.base}/tenants/${this.tenant}/guests`, { method: 'POST', credentials: 'include', headers });
    const { client_id: client, token } = (await response.json()) as { client_id: string; token?: string };
    this.#token = token;
    if (token) localStorage.setItem(key, token);
    this.#chat = new Chat({ base: this.base, events: this.events, tenant: this.tenant, client, member: this.member, token });
    this.#chat.on(message => this.#heard(message));
    this.#chat.on_event(notice => this.#noticed(notice));
  }

  #renderer(): Renderer {
    const processor = renderer(this, action => this.#answer(action));
    processor.onSurfaceCreated(surface => this.#surfaces.set(surface.id, surface));
    processor.onSurfaceDeleted(id => (this.entries = this.entries.filter(entry => entry.surfaceId !== id)));
    return processor;
  }

  #heard(message: Message): void {
    const from = side(message.from);
    const surfaces = created(message.body).map(surfaceId => ({ surfaceId, from, message: message.id, said: said(message.body), reply_to: message.reply_to ?? null, reactions: message.reactions ?? [] }));
    this.entries = [...this.entries, ...surfaces];
    if (Array.isArray(message.body)) this.#draw(message.body);
    if (from === 'member') this.#seen(message.id);
  }

  #seen(id: string): void {
    this.typing = false;
    this.thinking = false;
    if (document.visibilityState === 'visible') void this.send_event({ read: id });
  }

  #draw(messages: unknown[]): void {
    this.#processor.processMessagesWithErrors(messages as ProcessableMessagePayload).forEach(error => console.warn('a2ui', error));
    this.requestUpdate();
  }

  #noticed(notice: Notice): void {
    const signal = notice.signal;
    if (signal === 'typing_on' || signal === 'typing_off') this.typing = signal === 'typing_on';
    if (signal === 'thinking_on' || signal === 'thinking_off') this.thinking = signal === 'thinking_on';
    if (typeof signal !== 'object') return;
    if ('reacted' in signal) this.#reacted(signal.reacted.message, { from: notice.from, emoji: signal.reacted.emoji });
    if ('custom' in signal) this.dispatchEvent(new CustomEvent('megh-event', { detail: signal.custom }));
    if ('moved' in signal) void this.#moved();
  }

  #reacted(message: string, reaction: Reaction): void {
    const replaced = (entry: Entry) => [...entry.reactions.filter(kept => side(kept.from) !== side(reaction.from)), reaction];
    this.entries = this.entries.map(entry => (entry.message === message ? { ...entry, reactions: replaced(entry) } : entry));
  }

  async #moved(): Promise<void> {
    this.#chat?.close();
    this.entries = [];
    this.#surfaces.clear();
    this.#processor = this.#renderer();
    await this.#connect();
  }

  #answer(action: ActionPayload): Promise<void> {
    return this.#chat?.send({ version: '1.0', action }) ?? Promise.resolve();
  }

  #react(message: string, emoji: string): void {
    this.#reacted(message, { from: { client: '' }, emoji });
    void this.send_event({ reacted: { message, emoji } });
  }

  #input(): void {
    if (this.#typed) return;
    this.#typed = true;
    void this.send_event('typing_on');
  }

  #stopped(): void {
    if (!this.#typed) return;
    this.#typed = false;
    void this.send_event('typing_off');
  }

  async #submit(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    const area = (event.target as HTMLFormElement).querySelector('textarea') as HTMLTextAreaElement;
    const text = area.value.trim();
    area.value = '';
    if (!text) return;
    const typed = [{ version: '1.0', createSurface: { surfaceId: v7(), catalogId: BASIC, components: [{ id: 'root', component: 'Text', text }] } }];
    const answers = this.replying?.message;
    this.replying = undefined;
    await this.#chat?.send(typed, answers);
    this.#stopped();
  }

  #quote(entry: Entry) {
    const original = this.entries.find(kept => kept.message === entry.reply_to);
    const shown = () => this.querySelector(`li[data-message="${entry.reply_to}"]`)?.scrollIntoView({ behavior: 'smooth', block: 'center' });
    return entry.reply_to ? html`<blockquote class="reply" @click=${shown}>${original?.said ?? 'a message'}</blockquote>` : nothing;
  }

  #entry(entry: Entry) {
    const picker = EMOJIS.map(emoji => html`<li><button type="button" aria-label="React ${emoji}" @click=${() => this.#react(entry.message, emoji)}>${emoji}</button></li>`);
    const reply = html`<li><button type="button" @click=${() => (this.replying = entry)}>Reply</button></li>`;
    return html`<li data-from=${entry.from} data-message=${entry.message}>
      ${this.#quote(entry)}
      <a2ui-surface .surface=${this.#surfaces.get(entry.surfaceId)}></a2ui-surface>
      <p class="reactions">${entry.reactions.map(reaction => reaction.emoji).join(' ')}</p>
      <menu class="react">${picker}${reply}</menu>
    </li>`;
  }

  render() {
    return html`
      <ol class="thread">${this.entries.map(entry => this.#entry(entry))}</ol>
      ${this.typing ? html`<p class="typing">typing…</p>` : nothing}
      ${this.thinking ? html`<p class="thinking">thinking…</p>` : nothing}
      ${this.replying ? html`<p class="replying">Replying to: ${this.replying.said} <button type="button" aria-label="Cancel reply" @click=${() => (this.replying = undefined)}>×</button></p>` : nothing}
      <form @submit=${this.#submit}>
        <textarea name="text" aria-label="Message" @input=${this.#input} @blur=${this.#stopped}></textarea>
        <button type="submit">Send</button>
      </form>
    `;
  }
}

customElements.get('megh-chat') ?? customElements.define('megh-chat', ChatElement);
