// Specification: a closed surface's fields stay muted, an open one's do not (TPD-messaging, "Chat surfaces (#385)",
// **Look**, #385 and #390).
//
// - Under `a2ui-surface[data-closed]` the `--a2ui-*` variables make each field's value read as plain text: no box, no
//   fill, grey where there is colour. The open surface sets none of them.
// - A closed ChoicePicker's selected chip has its own foreground on the grey, set on the element the chat catalog draws
//   a ChoicePicker with.
// - The grey and the chip's foreground on it are a pair each, for a light and for a dark page.

import { describe, expect, it, vi } from 'vitest';
import type { ChatElement } from '../src/chat';
import { all, declared, hear, holders, item, message, open, stubServer, surface } from './chat_dom';

stubServer();

type Field = { component: string; props: object; value: unknown; control: string };

const picker: Field = {
  component: 'ChoicePicker',
  props: { label: 'Size', variant: 'mutuallyExclusive', displayStyle: 'chips', options: [{ label: 'Small', value: 's' }, { label: 'Large', value: 'l' }] },
  value: ['s'],
  control: 'button[aria-pressed="true"]',
};

/** The same field on a closed surface and on the open one: the element the chat draws it with, and a control of it. */
async function both({ component, props, value, control }: Field) {
  const chat = await open();
  const field = (id: string) => surface(id, [{ id: 'root', component, value: { '@path': '/v' }, ...props }], { dataModel: { v: value } });
  hear(message('x1', 'member', field('s1')));
  hear(message('x2', 'member', field('s2')));
  const [closed, current] = [await drawnAt(chat, 'x1', control), await drawnAt(chat, 'x2', control)];
  await vi.waitFor(() => expect(closed.element.hasAttribute('inert')).toBe(true));
  expect(current.element.hasAttribute('inert')).toBe(false);
  return [closed, current] as const;
}

async function drawnAt(chat: ChatElement, id: string, selector: string) {
  const inside = () => (item(chat, id)?.querySelector('a2ui-surface') ? all(item(chat, id).querySelector('a2ui-surface')!) : []);
  await vi.waitFor(() => expect(inside().find(one => one.matches(selector))).toBeDefined());
  const control = inside().find(one => one.matches(selector))!;
  const element = holders(control).find(one => one.localName.includes('-'))!;
  return { surface: item(chat, id).querySelector('a2ui-surface')!, element, control };
}

/** What the chat's stylesheet gives the element for a property that is inherited: its own, else the nearest holder's. */
const inherited = (element: Element, name: string) => holders(element).map(one => declared(one).get(name)).find(value => value !== undefined);

/** The `--a2ui-*` variables the element's own styles read. */
function read(element: Element): string[] {
  const styles: { cssText?: string }[] = Reflect.get(element.constructor, 'elementStyles');
  return styles.flatMap(style => (style.cssText ?? '').match(/--a2ui-[\w-]+/g) ?? []);
}

/** The value with each variable it names replaced by what that variable is where the element is. */
const resolved = (element: Element, value: string | undefined): string | undefined =>
  value?.replace(/var\((--[\w-]+)\)/g, (named, name) => resolved(element, inherited(element, name)) ?? named);

const grey = 'light-dark(#6b6b6b, #a0a0a0)';
const onGrey = 'light-dark(#fff, #111)';
const line = 'color-mix(in srgb, currentColor 18%, transparent)';

/** A field, and what its closed look sets. */
const fields: (Field & { muted: Record<string, unknown> })[] = [
  {
    component: 'TextField', props: { label: 'Name' }, value: 'Ada', control: 'input',
    muted: { '--a2ui-textfield-border': 'none', '--a2ui-textfield-padding': '0', '--a2ui-color-input': 'transparent' },
  },
  {
    component: 'DateTimeInput', props: { label: 'Day', enableDate: true }, value: '2026-12-22', control: 'input',
    muted: { '--a2ui-datetimeinput-border': 'none', '--a2ui-datetimeinput-padding': '0', '--a2ui-datetimeinput-background': 'transparent' },
  },
  {
    component: 'CheckBox', props: { label: 'Agree' }, value: true, control: 'input',
    muted: { '--a2ui-checkbox-background': 'transparent', 'accent-color': grey },
  },
  {
    component: 'Slider', props: { label: 'Score', max: 10 }, value: 5, control: 'input',
    muted: { '--a2ui-slider-thumb-color': grey, '--a2ui-slider-track-color': 'transparent' },
  },
  {
    ...picker,
    muted: {
      '--a2ui-choicepicker-chip-background-selected': grey,
      '--a2ui-choicepicker-chip-border': `1px solid ${line}`,
      '--a2ui-color-on-primary': onGrey,
    },
  },
];

describe('a field on a closed surface', () => {
  it.each(fields)('leaves a $component muted, and not the open one', async field => {
    const [closed, current] = await both(field);
    const names = Object.keys(field.muted);
    expect(read(closed.element)).toEqual(expect.arrayContaining(names.filter(name => name.startsWith('--'))));

    const look = (control: Element) => Object.fromEntries(names.map(name => [name, resolved(control, inherited(control, name))]));
    expect(look(closed.control)).toEqual(field.muted);
    expect(look(current.control)).toEqual(Object.fromEntries(names.map(name => [name, undefined])));
  });
});

describe('the selected chip\'s foreground', () => {
  it('is set on the very element the chat catalog draws a closed ChoicePicker with, and on no other', async () => {
    const [closed, current] = await both(picker);
    const reached = (drawn: Element) => all(drawn).filter(element => declared(element).has('--a2ui-color-on-primary'));
    expect(reached(closed.surface)).toEqual([closed.element]);
    expect(reached(current.surface)).toEqual([]);
  });
});
