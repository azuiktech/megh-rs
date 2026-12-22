// Specification (TPD-messaging, #392 and "Chat surfaces"): a refused send puts back the open surfaces, but any message
// the user sends closes them, so one refused while a later, accepted one is waiting leaves them closed.

import { describe, expect, it, vi } from 'vitest';
import { hear, item, message, open, stubServer, surface } from './chat_dom';

stubServer();

describe('megh-chat, a refused send followed by an accepted one', () => {
  it('leaves closed the surfaces the accepted send closed', async () => {
    const chat = await open();
    hear(message('x1', 'member', surface('s1', [
      { id: 'root', component: 'Button', child: 'label', action: { event: { name: 'day', context: {} } } },
      { id: 'label', component: 'Text', text: 'Monday' },
    ])));
    await vi.waitFor(() => expect(item(chat, 'x1')?.querySelector('a2ui-surface')).toBeTruthy());
    const closed = () => item(chat, 'x1').querySelector('a2ui-surface')!.hasAttribute('data-closed');
    // the first message waits for its answer until the second is sent; it is refused, the second accepted
    let refuse = () => {};
    const first = new Promise<Response>(resolve => (refuse = () => resolve(new Response('{}', { status: 500 }))));
    let posts = 0;
    vi.stubGlobal('fetch', vi.fn(async (url: string) => {
      if (!url.endsWith('/messages')) return new Response('{}', { status: 200 });
      return ++posts === 1 ? first : new Response('{}', { status: 200 });
    }));
    const type = (said: string) => {
      (chat.querySelector('form textarea') as HTMLTextAreaElement).value = said;
      (chat.querySelector('form') as HTMLFormElement).requestSubmit();
    };

    type('Tuesday');
    await vi.waitFor(() => expect(posts).toBe(1));
    type('Or Wednesday');
    await chat.updateComplete;
    expect(closed()).toBe(true);
    refuse();
    await vi.waitFor(() => expect(posts).toBe(2));
    await new Promise(resolve => setTimeout(resolve, 50));
    await chat.updateComplete;

    expect(closed()).toBe(true);
  });
});
