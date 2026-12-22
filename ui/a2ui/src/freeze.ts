import type { PropertyValues } from 'lit';
import { basicCatalog, type A2uiLitElement, type ComponentApi } from '@a2ui/web_core/v1_0';

/** The surface extension that says a surface is closed: its inputs and postback buttons are off. */
export const CLOSED = 'megh_closed';

const INPUTS = new Set(['TextField', 'CheckBox', 'ChoicePicker', 'Slider', 'DateTimeInput']);

type Drawn = A2uiLitElement<ComponentApi>;

export const closed = (element: Drawn): boolean => element.controller?.surfaceExtensions?.[CLOSED] === true;

/** Whether a component's action is sent back to the agent, unlike a function run in the browser. */
export const postback = (properties: Record<string, unknown>): boolean => {
  const action = properties.action;
  return typeof action === 'object' && action !== null && 'event' in action;
};

/** The component under its own tag, its element `inert` while `off` says so. */
function freezing<Api extends ComponentApi & { element: CustomElementConstructor; tagName: string }>(api: Api, off: (element: Drawn) => boolean): Api {
  const Base = api.element as new () => Drawn;
  class Frozen extends Base {
    protected updated(changed: PropertyValues): void {
      super.updated(changed);
      this.toggleAttribute('inert', off(this));
    }
  }
  return { ...api, tagName: `megh-${api.tagName}`, element: Frozen };
}

const button = (element: Drawn): boolean => closed(element) && postback(element.context.componentModel.properties);

/** The basic catalog, under its own id, with inputs and postback buttons that turn off when their surface closes. */
export const chatCatalog = basicCatalog.derive({
  catalogId: basicCatalog.id,
  components: [...basicCatalog.components.values()].map(api => {
    if (api.name === 'Button') return freezing(api, button);
    return INPUTS.has(api.name) ? freezing(api, closed) : api;
  }),
});
