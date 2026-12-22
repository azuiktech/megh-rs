import type { ComponentApi, MessageProcessor } from '@a2ui/web_core/v1_0';
import { z } from 'zod';

export type Errors = ReturnType<MessageProcessor<ComponentApi>['processMessagesWithErrors']>;

/** a2ui's `error` about a surface, as it is in the thread. */
export const Refusal = z.object({ error: z.object({ surfaceId: z.string() }) });

/** The stream marks no end of its history, so an error waits until no message has arrived for this long. */
const QUIET_MS = 500;

/** The errors of surfaces the chat cannot draw: one a surface, none for a surface whose error is in the thread. */
export class Refusals {
  #waiting = new Map<string, Errors[number]>();
  #answered = new Set<string>();
  #timer: ReturnType<typeof setTimeout> | undefined;

  constructor(private readonly send: (refusal: Errors[number]) => void) {}

  /** Takes a message of the thread, with the errors of drawing it. */
  heard(body: unknown, errors: Errors): void {
    const said = Refusal.safeParse(body).data?.error.surfaceId;
    if (said !== undefined) this.#answered.add(said);
    errors.forEach(refusal => {
      const surfaceId = ('surfaceId' in refusal.error && refusal.error.surfaceId) || '';
      if (!this.#waiting.has(surfaceId)) this.#waiting.set(surfaceId, refusal);
    });
    this.clear();
    if (this.#waiting.size) this.#timer = setTimeout(() => this.#answer(), QUIET_MS);
  }

  /** Stops waiting; what was not sent is found again in history. */
  clear(): void {
    clearTimeout(this.#timer);
  }

  #answer(): void {
    this.#waiting.forEach((refusal, surfaceId) => {
      if (!this.#answered.has(surfaceId)) this.send(refusal);
      this.#answered.add(surfaceId);
    });
    this.#waiting.clear();
  }
}
