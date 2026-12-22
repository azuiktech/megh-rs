import { LitElement, html, nothing, svg, type TemplateResult } from 'lit';
import { property, state } from 'lit/decorators.js';
import { repeat } from 'lit/directives/repeat.js';
import { MessageProcessor, type ActionPayload, type Catalog, type ComponentApi, type ProcessableMessagePayload, type SurfaceModel } from '@a2ui/web_core/v1_0';
import '@a2ui/lit';
import { Chat, type Message, type Notice, type Signal } from '@megh/auth';
import { v7 } from 'uuid';
import { z } from 'zod';
import { CLOSED, chatCatalog, postback } from './freeze';
import { meghCatalog } from './index';
import { addLook } from './look';
import { Refusals, type Errors } from './refusals';
import { entryOf, marked, opened, reacted, side, without, type Avatar, type Entry } from './thread';

const EMOJIS = ['👍', '❤️', '😀', '😮', '😢', '🙏'];

/** A surface may arrive over several messages; a component its catalog does not have is still an error. */
const INCREMENTAL = { allowOrphanComponents: true, allowDanglingReferences: true, allowMissingRoot: true };

/** What a client's message carries beside its body: the data of the surfaces that were open. */
const Carried = z.object({ a2uiRendererDataModel: z.object({ version: z.string(), surfaces: z.record(z.unknown()) }) });
type Carried = z.infer<typeof Carried>;

/** Whether the surface keeps the typing box off while it is open. */
const blocks = (surface: SurfaceModel<ComponentApi>): boolean =>
  surface.extensions?.megh_blocking === true && [...surface.componentsModel.entries].some(([, part]) => part.type === 'Button' && postback(part.properties));

const picture = (avatar: Avatar): TemplateResult => {
  if ('image' in avatar) return html`<img class="avatar" src=${avatar.image} alt="" width="32" height="32">`;
  if ('vector' in avatar) return html`<svg class="avatar" viewBox="0 0 24 24" width="24" height="24" aria-hidden="true">${svg`<path d=${avatar.vector}></path>`}</svg>`;
  return html`<span class="avatar">${avatar.text}</span>`;
};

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
  /** The surfaces that can still be used. */
  @state() private open: string[] = [];

  #chat: Chat | undefined;
  #token: string | undefined;
  #processor: MessageProcessor<ComponentApi> | undefined;
  #refusals = this.#refusing();
  #typed = false;

  createRenderRoot(): this {
    return this;
  }

  connectedCallback(): void {
    super.connectedCallback();
    addLook();
    void this.#connect();
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.#refusals.clear();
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
    this.#processor = this.#renderer();
    this.#chat = new Chat({ base: this.base, events: this.events, tenant: this.tenant, client, member: this.member, token });
    this.#chat.on(message => this.#heard(message));
    this.#chat.on_event(notice => this.#noticed(notice));
  }

  #renderer(): MessageProcessor<ComponentApi> {
    const catalogs: Catalog<ComponentApi>[] = [chatCatalog, meghCatalog(this), ...this.catalogs];
    const processor = new MessageProcessor<ComponentApi>(catalogs, action => this.#answer(action), { validationConfig: INCREMENTAL });
    processor.onSurfaceDeleted(id => (this.entries = without(this.entries, id)));
    return processor;
  }

  #refusing(): Refusals {
    return new Refusals(refusal => void this.#chat?.send(refusal).catch(error => console.warn(error)));
  }

  #heard(message: Message): void {
    if (this.entries.some(kept => kept.message === message.id)) return;
    const entry = entryOf(message);
    if (entry) this.entries = [...this.entries, entry];
    this.open = opened(this.open, message);
    const errors = this.#draw(message.body);
    const mine = side(message.from) === 'client';
    this.#refusals.heard(message.body, mine ? [] : errors);
    if (mine) return this.#restore(message.metadata);
    this.#seen(message.id);
  }

  #draw(body: unknown): Errors {
    if (!Array.isArray(body)) return [];
    const errors = this.#processor?.processMessagesWithErrors(body as ProcessableMessagePayload) ?? [];
    this.requestUpdate();
    return errors;
  }

  /** Puts back the data a client's message was sent with, so a closed form shows it. */
  #restore(metadata: unknown): void {
    const surfaces = Carried.safeParse(metadata).data?.a2uiRendererDataModel.surfaces ?? {};
    Object.entries(surfaces).forEach(([id, data]) => this.#processor?.model.getSurface(id)?.dataModel.set('/', data));
  }

  #seen(id: string): void {
    this.typing = false;
    this.thinking = false;
    if (document.visibilityState === 'visible') void this.send_event({ read: id });
  }

  #noticed(notice: Notice): void {
    const signal = notice.signal;
    if (signal === 'typing_on' || signal === 'typing_off') this.typing = signal === 'typing_on';
    if (signal === 'thinking_on' || signal === 'thinking_off') this.thinking = signal === 'thinking_on';
    if (typeof signal !== 'object') return;
    if ('read' in signal && notice.mark) this.entries = marked(this.entries, signal.read, notice.mark);
    if ('reacted' in signal) this.entries = reacted(this.entries, signal.reacted.message, { from: notice.from, emoji: signal.reacted.emoji });
    if ('custom' in signal) this.dispatchEvent(new CustomEvent('megh-event', { detail: signal.custom }));
    if ('moved' in signal) void this.#moved();
  }

  async #moved(): Promise<void> {
    this.#chat?.close();
    this.#refusals.clear();
    this.#refusals = this.#refusing();
    this.entries = [];
    this.open = [];
    await this.#connect();
  }

  /** The data of the open surfaces that ask for it to be sent. */
  #carried(): Carried | undefined {
    const model = this.#processor?.getRendererDataModel('1.0');
    const surfaces = Object.entries(model?.surfaces ?? {}).filter(([id]) => this.open.includes(id));
    return surfaces.length ? { a2uiRendererDataModel: { version: '1.0', surfaces: Object.fromEntries(surfaces) } } : undefined;
  }

  /** Sends what the user says or taps, with the open surface's data, and closes that surface; false when the server
   *  refuses it, with the surface open again unless something since has closed or replaced it. */
  #post(body: unknown, reply_to?: string): Promise<boolean> {
    const metadata = this.#carried();
    const held = this.open;
    const shut: string[] = [];
    this.open = shut;
    const sent = this.#chat?.send(body, reply_to, metadata) ?? Promise.resolve();
    return sent.then(() => true, () => {
      this.open = this.open === shut ? held : this.open;
      return false;
    });
  }

  async #answer(action: ActionPayload): Promise<void> {
    await this.#post({ version: '1.0', action });
  }

  #react(message: string, emoji: string): void {
    this.entries = reacted(this.entries, message, { from: { client: '' }, emoji });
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
    const typed = [{ version: '1.0', createSurface: { surfaceId: v7(), catalogId: chatCatalog.id, components: [{ id: 'root', component: 'Text', text }] } }];
    const quoted = this.replying;
    this.replying = undefined;
    if (!(await this.#post(typed, quoted?.message))) {
      area.value ||= text;
      this.replying ??= quoted;
    }
    this.#stopped();
  }

  willUpdate(): void {
    this.entries.flatMap(entry => entry.surfaces).forEach(id => this.#processor?.model.getSurface(id)?.setExtension(CLOSED, !this.open.includes(id)));
  }

  #quote(entry: Entry) {
    const original = this.entries.find(kept => kept.message === entry.reply_to);
    const shown = () => this.querySelector(`li[data-message="${entry.reply_to}"]`)?.scrollIntoView({ behavior: 'smooth', block: 'center' });
    return entry.reply_to ? html`<blockquote class="reply" @click=${shown}>${original?.said ?? 'a message'}</blockquote>` : nothing;
  }

  #menu(entry: Entry) {
    const picker = EMOJIS.map(emoji => html`<li><button type="button" aria-label="React ${emoji}" @click=${() => this.#react(entry.message, emoji)}>${emoji}</button></li>`);
    const reply = html`<li><button type="button" @click=${() => (this.replying = entry)}>Reply</button></li>`;
    return html`<menu class="react">${picker}${reply}</menu>`;
  }

  #entry(entry: Entry) {
    return html`<li data-from=${entry.from} data-message=${entry.message} tabindex="0">
      ${entry.avatar ? picture(entry.avatar) : nothing}
      ${this.#quote(entry)}
      ${entry.surfaces.map(id => html`<a2ui-surface ?data-closed=${!this.open.includes(id)} .surface=${this.#processor?.model.getSurface(id)}></a2ui-surface>`)}
      ${entry.tap ? html`<p class="tap">${entry.tap}</p>` : nothing}
      ${entry.time ? html`<small class="time">${entry.time}</small>` : nothing}
      ${entry.mark ? html`<small class="mark">${entry.mark}</small>` : nothing}
      <p class="reactions">${entry.reactions.map(reaction => reaction.emoji).join(' ')}</p>
      ${this.#menu(entry)}
    </li>`;
  }

  #composer() {
    const off = this.open.some(id => {
      const surface = this.#processor?.model.getSurface(id);
      return surface !== undefined && blocks(surface);
    });
    return html`<form @submit=${this.#submit}>
      <textarea name="text" rows="1" aria-label="Message" placeholder=${off ? 'Choose an option above' : nothing} ?disabled=${off} @input=${this.#input} @blur=${this.#stopped}></textarea>
      <button type="submit" ?disabled=${off}>Send</button>
    </form>`;
  }

  render() {
    return html`
      <ol class="thread">${repeat(this.entries, entry => entry.message, entry => this.#entry(entry))}</ol>
      ${this.typing ? html`<p class="typing">typing…</p>` : nothing}
      ${this.thinking ? html`<p class="thinking">thinking…</p>` : nothing}
      ${this.replying ? html`<p class="replying">Replying to: ${this.replying.said} <button type="button" aria-label="Cancel reply" @click=${() => (this.replying = undefined)}>×</button></p>` : nothing}
      ${this.#composer()}
    `;
  }
}

customElements.get('megh-chat') ?? customElements.define('megh-chat', ChatElement);
