import type { Message, Party, Reaction } from '@megh/auth';
import { z } from 'zod';
import { Refusal } from './refusals';

export type Side = 'client' | 'member';

const Avatar = z.union([z.object({ image: z.string() }), z.object({ vector: z.string() }), z.object({ text: z.string() })]);
export type Avatar = z.infer<typeof Avatar>;

/** One message of the thread as it is drawn: its surfaces or the tap it is, and what is shown around them. */
export type Entry = {
  message: string;
  from: Side;
  surfaces: string[];
  tap: string | undefined;
  said: string;
  reply_to: string | null;
  reactions: Reaction[];
  avatar: Avatar | undefined;
  time: string | null;
  mark: string | null;
};

const Component = z.object({ id: z.string().optional(), component: z.string().optional(), text: z.unknown() });
const Components = z.object({ components: z.array(Component).optional() });
const Named = z.object({ surfaceId: z.string() });
const Parts = z.array(z.object({ createSurface: Components.merge(Named).optional(), updateComponents: Components.merge(Named).optional(), updateDataModel: Named.optional() }));
const Tap = z.object({ action: z.object({ name: z.string(), userMessage: z.string().optional() }) });

/** The components `labels` puts on a surface: not what the message says. */
const LABEL = /^label\d+$/;

export const side = (party: Party): Side => ('member' in party ? 'member' : 'client');

/** The literal texts of the surfaces' `Text` components, to quote them. */
const texts = (parts: z.infer<typeof Parts>): string =>
  parts
    .flatMap(part => [...(part.createSurface?.components ?? []), ...(part.updateComponents?.components ?? [])])
    .flatMap(({ id, component, text }) => (component === 'Text' && typeof text === 'string' && !LABEL.test(id ?? '') ? [text] : []))
    .join(' ')
    .replaceAll('**', '');

const created = (parts: z.infer<typeof Parts>): string[] => parts.flatMap(part => (part.createSurface ? [part.createSurface.surfaceId] : []));

/** The message as the thread draws it; none when it only changes what is already drawn. */
export function entryOf(message: Message): Entry | undefined {
  const parts = Parts.safeParse(message.body).data ?? [];
  const surfaces = created(parts);
  const action = Tap.safeParse(message.body).data?.action;
  const tap = action && (action.userMessage ?? action.name);
  if (!surfaces.length && !tap) return undefined;
  return {
    message: message.id,
    from: side(message.from),
    surfaces,
    tap,
    said: tap ?? (texts(parts) || 'a message'),
    reply_to: message.reply_to ?? null,
    reactions: message.reactions ?? [],
    avatar: Avatar.safeParse(message.avatar).data,
    time: message.time ?? null,
    mark: message.mark ?? null,
  };
}

/** The surfaces that can be used after `message`, `open` being those before it. The other side's new surfaces take
 *  their place and its updates of them leave them; any other message closes them, save the chat's own `error`. */
export function opened(open: string[], message: Message): string[] {
  if (side(message.from) === 'client') return Refusal.safeParse(message.body).success ? open : [];
  const parts = Parts.safeParse(message.body).data ?? [];
  const surfaces = created(parts);
  if (surfaces.length) return surfaces;
  const updated = parts.map(part => (part.updateComponents ?? part.updateDataModel)?.surfaceId);
  return updated.length && updated.every(id => id !== undefined && open.includes(id)) ? open : [];
}

/** The thread without a deleted surface, and without a message that then shows nothing. */
export const without = (entries: Entry[], surfaceId: string): Entry[] =>
  entries
    .map(entry => ({ ...entry, surfaces: entry.surfaces.filter(id => id !== surfaceId) }))
    .filter(entry => entry.surfaces.length || entry.tap);

/** The thread with the mark of the client's messages up to `upTo` turned to `mark`; one without a mark gets none. */
export const marked = (entries: Entry[], upTo: string, mark: string): Entry[] =>
  entries.map(entry => (entry.from === 'client' && entry.mark !== null && entry.message <= upTo ? { ...entry, mark } : entry));

/** The thread with a side's reaction on a message, in place of the one it gave before. */
export const reacted = (entries: Entry[], message: string, reaction: Reaction): Entry[] => {
  const replaced = (entry: Entry): Reaction[] => [...entry.reactions.filter(kept => side(kept.from) !== side(reaction.from)), reaction];
  return entries.map(entry => (entry.message === message ? { ...entry, reactions: replaced(entry) } : entry));
};
