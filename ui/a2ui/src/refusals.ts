import type { ComponentApi, MessageProcessor } from '@a2ui/web_core/v1_0';
import { z } from 'zod';

export type Errors = ReturnType<MessageProcessor<ComponentApi>['processMessagesWithErrors']>;

/** a2ui's `error`, as it is in the thread, read as what it is about: its surface, else its function call. */
export const Refusal = z.object({
  error: z.union([
    z.object({ surfaceId: z.string() }).transform(error => error.surfaceId),
    z.object({ functionCallId: z.string() }).transform(error => error.functionCallId),
  ]),
});

/** The stream marks no end of its history, so an error waits until no message has arrived for this long. */
const QUIET_MS = 500;

/** The errors of what the chat cannot draw or call: one for each, none for one whose error is in the thread. */
export class Refusals {
  #waiting = new Map<string, Errors[number]>();
  #answered = new Set<string>();
  #timer: ReturnType<typeof setTimeout> | undefined;

  constructor(private readonly send: (refusal: Errors[number]) => void) {}

  /** Takes a message of the thread, with the errors of drawing it. */
  heard(body: unknown, errors: Errors): void {
    const said = Refusal.safeParse(body).data?.error;
    if (said !== undefined) this.#answered.add(said);
    errors.forEach(refusal => {
      const about = Refusal.safeParse(refusal).data?.error ?? '';
      if (!this.#waiting.has(about)) this.#waiting.set(about, refusal);
    });
    this.clear();
    if (this.#waiting.size) this.#timer = setTimeout(() => this.#answer(), QUIET_MS);
  }

  /** Stops waiting; what was not sent is found again in history. */
  clear(): void {
    clearTimeout(this.#timer);
  }

  #answer(): void {
    this.#waiting.forEach((refusal, about) => {
      if (!this.#answered.has(about)) this.send(refusal);
      this.#answered.add(about);
    });
    this.#waiting.clear();
  }
}
