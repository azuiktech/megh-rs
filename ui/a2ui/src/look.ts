/** The chat's default stylesheet. Every rule is under `:where()`, so any rule of the host's wins. */
const LOOK = `
:where(megh-chat) { display: flex; flex-direction: column; gap: 0.5rem; }
:where(megh-chat .thread) { display: flex; flex-direction: column; gap: 0.75rem; margin: 0; padding: 0; list-style: none; }
:where(megh-chat li[data-message]) { align-self: flex-start; width: 85%; max-width: 24rem; --megh-line: color-mix(in srgb, currentColor 18%, transparent); --megh-fill: transparent; }
:where(megh-chat li[data-from="client"]) { align-self: flex-end; text-align: end; --megh-fill: color-mix(in srgb, var(--a2ui-color-primary, currentColor) 18%, transparent); }
:where(megh-chat a2ui-surface, megh-chat .tap) { display: block; box-sizing: border-box; width: fit-content; min-width: min(8rem, 100%); max-width: 100%; margin: 0 0 0.25rem; padding: 0.5rem 0.75rem; border: 1px solid var(--megh-line); border-radius: 1rem; background: var(--megh-fill); text-align: start; }
:where(megh-chat li[data-from="client"] a2ui-surface, megh-chat li[data-from="client"] .tap) { margin-left: auto; }
:where(megh-chat a2ui-surface) { --a2ui-card-margin: 0; --a2ui-card-padding: 0; --a2ui-card-border: none; --a2ui-card-box-shadow: none; --a2ui-card-background: transparent; }
:where(megh-chat a2ui-surface[data-closed]) {
  --megh-muted: light-dark(#6b6b6b, #a0a0a0);
  accent-color: var(--megh-muted);
  --a2ui-textfield-border: none; --a2ui-textfield-padding: 0; --a2ui-color-input: transparent;
  --a2ui-datetimeinput-border: none; --a2ui-datetimeinput-padding: 0; --a2ui-datetimeinput-background: transparent;
  --a2ui-checkbox-background: transparent;
  --a2ui-slider-thumb-color: var(--megh-muted); --a2ui-slider-track-color: transparent;
  --a2ui-choicepicker-chip-background-selected: var(--megh-muted); --a2ui-choicepicker-chip-border: 1px solid var(--megh-line);
}
:where(megh-chat a2ui-surface[data-closed] megh-a2ui-choicepicker) { --a2ui-color-on-primary: light-dark(#fff, #111); }
:where(megh-chat .avatar) { display: inline-block; width: 2rem; height: 2rem; border-radius: 50%; object-fit: cover; line-height: 2rem; text-align: center; }
:where(megh-chat .reply) { margin: 0 0 0.25rem; font-size: 0.8rem; opacity: 0.7; cursor: pointer; }
:where(megh-chat .time, megh-chat .mark) { margin-inline: 0.25rem; font-size: 0.75rem; opacity: 0.6; }
:where(megh-chat .reactions, megh-chat .typing, megh-chat .thinking, megh-chat .replying) { margin: 0; font-size: 0.85rem; }
:where(megh-chat .react) { display: flex; flex-wrap: wrap; margin: 0; padding: 0; list-style: none; font-size: 0.75rem; opacity: 0.5; visibility: hidden; }
:where(megh-chat li[data-message]:hover .react, megh-chat li[data-message]:focus-within .react) { visibility: visible; }
:where(megh-chat li[data-from="client"] .react) { justify-content: flex-end; }
:where(megh-chat .react button, megh-chat .replying button) { border: none; background: none; color: inherit; font: inherit; cursor: pointer; }
:where(megh-chat form) { display: flex; align-items: center; gap: 0.5rem; padding: 0.25rem 0.25rem 0.25rem 1rem; border: 1px solid color-mix(in srgb, currentColor 25%, transparent); border-radius: 999px; }
:where(megh-chat textarea) { flex: 1; resize: none; border: none; outline: none; background: transparent; color: inherit; font: inherit; }
:where(megh-chat form:focus-within) { border-color: currentColor; }
:where(megh-chat form button) { padding: 0.5rem 1rem; border: none; border-radius: 999px; background: color-mix(in srgb, currentColor 12%, transparent); color: inherit; font: inherit; cursor: pointer; }
:where(megh-chat form button:disabled) { opacity: 0.4; cursor: default; }
`;

/** Puts the stylesheet first in the page, once. */
export function addLook(): void {
  if (document.querySelector('style[data-megh-chat]')) return;
  const style = document.createElement('style');
  style.dataset.meghChat = '';
  style.textContent = LOOK;
  document.head.prepend(style);
}
