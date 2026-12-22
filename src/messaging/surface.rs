//! Surface: a fluent builder of a2ui 1.0 messages.

use itertools::Itertools;
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::attachment::FileData;

const CATALOG: &str = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";
const VERSION: &str = "1.0";
const MEGH: &str = "azuik.com:megh";

/// How feedback is given: one of a few words, a row of icons (each sends its rating), or a slider of n stops.
pub enum Scale {
    Words(&'static [&'static str]),
    Icons { icon: &'static str, count: u8 },
    Slider { stops: u8 },
}

/// A quick reply: its label, the value it answers and an icon shown before the label.
pub struct Reply {
    label: String,
    value: String,
    icon: Option<String>,
}

impl Reply {
    pub fn new(label: &str, value: &str) -> Self {
        Self {
            label: label.to_string(),
            value: value.to_string(),
            icon: None,
        }
    }

    pub fn icon(self, name: &str) -> Self {
        Self {
            icon: Some(name.to_string()),
            ..self
        }
    }
}

/// A JSON schema of an object, whose properties become a form's inputs.
#[derive(Debug, Clone, PartialEq)]
pub struct Schema(Value);

impl Schema {
    /// The schema of an entity, as its `ToSchema` gives it, with every reference resolved.
    pub fn of<T: utoipa::ToSchema>() -> Self {
        let mut named = Vec::new();
        T::schemas(&mut named);
        let refs = named
            .into_iter()
            .map(|(name, schema)| (name, json!(schema)))
            .collect::<Map<_, _>>();
        Self(resolved(&json!(T::schema()), &refs))
    }

    /// The schema of an entity as an a2ui component: `Schema::of::<T>()` without `tenant_id`, `id` and `deleted_at`,
    /// each property the a2ui dynamic type of its value, and a `weight` in a Row or Column, as the basic catalog's are.
    pub fn component<T: utoipa::ToSchema>() -> Self {
        let schema = Self::of::<T>()
            .without(&["tenant_id", "id", "deleted_at"])
            .0;
        let properties = schema["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, property)| (name.clone(), dynamic(property)));
        let weight = json!({"type": "number", "description": "The relative weight of this component within a Row or Column. This is similar to the CSS 'flex-grow' property. Note: this may ONLY be set when the component is a direct descendant of a Row or Column."});
        let properties = properties
            .chain([("weight".to_string(), weight)])
            .collect::<Map<_, _>>();
        Self(merged(schema, json!({"properties": properties})))
    }

    /// The schema with only the named properties, in its own order.
    pub fn only(self, names: &[&str]) -> Self {
        self.kept(|name| names.contains(&name))
    }

    /// The schema without the named properties.
    pub fn without(self, names: &[&str]) -> Self {
        self.kept(|name| !names.contains(&name))
    }

    /// The schema with the properties `keep` takes, each still required only if it was.
    fn kept(self, keep: impl Fn(&str) -> bool) -> Self {
        let mut schema = self.0;
        schema
            .get_mut("properties")
            .and_then(Value::as_object_mut)
            .into_iter()
            .for_each(|properties| properties.retain(|name, _| keep(name)));
        schema
            .get_mut("required")
            .and_then(Value::as_array_mut)
            .into_iter()
            .for_each(|required| required.retain(|name| name.as_str().is_some_and(&keep)));
        Self(schema)
    }
}

impl From<Schema> for Value {
    fn from(schema: Schema) -> Self {
        schema.0
    }
}

impl From<Value> for Schema {
    fn from(schema: Value) -> Self {
        Self(resolved(&schema, &Map::new()))
    }
}

/// The schema as one object: references followed, `allOf` merged, and a value that may be null taken as its type.
fn resolved(schema: &Value, refs: &Map<String, Value>) -> Value {
    let named = schema["$ref"]
        .as_str()
        .and_then(|path| refs.get(path.rsplit('/').next()?));
    let parts = ["allOf", "oneOf", "anyOf"]
        .iter()
        .find_map(|key| schema[key].as_array().map(|parts| (*key, parts)));
    match (named, parts) {
        (Some(target), _) => merged(resolved(target, refs), description(schema)),
        (None, Some(("allOf", parts))) => merged(
            undescribed(
                parts
                    .iter()
                    .map(|part| resolved(part, refs))
                    .fold(json!({}), joined),
            ),
            description(schema),
        ),
        (None, Some((_, parts))) => parts
            .iter()
            .map(|part| resolved(part, refs))
            .filter(|part| part["type"] != "null")
            .fold(json!({}), joined),
        (None, None) => plain(schema, refs),
    }
}

/// A merged schema without the descriptions of the parts it was merged from: it is described as itself.
fn undescribed(mut schema: Value) -> Value {
    schema.as_object_mut().into_iter().for_each(|schema| {
        schema.remove("description");
    });
    schema
}

/// A property as a2ui's `common_types.json` type of its value, which a literal, a `@path` binding or a function call
/// gives; a string's `enum` or `format` constrains the literal branch of `DynamicString`'s own union.
fn dynamic(property: &Value) -> Value {
    let kind = match (
        property["type"].as_str(),
        property["items"]["type"].as_str(),
    ) {
        (Some("string"), _) => "DynamicString",
        (Some("number" | "integer"), _) => "DynamicNumber",
        (Some("boolean"), _) => "DynamicBoolean",
        (Some("array"), Some("string")) => "DynamicStringList",
        _ => "DynamicValue",
    };
    let reference = json!({"$ref": format!("common_types.json#/$defs/{kind}")});
    let constraint = ["enum", "format"]
        .iter()
        .filter_map(|key| {
            property
                .get(*key)
                .map(|value| (key.to_string(), value.clone()))
        })
        .collect::<Map<_, _>>();
    let typed = match (kind, constraint.is_empty()) {
        ("DynamicString", false) => {
            json!({"oneOf": [merged(json!({"type": "string"}), Value::Object(constraint)), {"$ref": "common_types.json#/$defs/DataBinding"}, {"$ref": "common_types.json#/$defs/FunctionCall"}]})
        }
        _ => reference,
    };
    merged(typed, description(property))
}

/// The description a reference gives beside its `$ref`, which wins over its target's.
fn description(schema: &Value) -> Value {
    schema
        .get("description")
        .map(|text| json!({"description": text}))
        .unwrap_or_default()
}

fn plain(schema: &Value, refs: &Map<String, Value>) -> Value {
    let kind = schema["type"]
        .as_array()
        .and_then(|kinds| kinds.iter().find(|kind| *kind != "null"))
        .map(|kind| json!({"type": kind}));
    let properties = schema["properties"].as_object().map(|properties| json!({"properties": properties.iter().map(|(name, property)| (name.clone(), resolved(property, refs))).collect::<Map<_, _>>()}));
    let typed = merged(schema.clone(), kind.unwrap_or_default());
    match (properties, typed["type"].is_null()) {
        (Some(properties), true) => merged(merged(typed, properties), json!({"type": "object"})),
        (Some(properties), false) => merged(typed, properties),
        (None, _) => typed,
    }
}

fn joined(base: Value, part: Value) -> Value {
    let properties = merged(base["properties"].clone(), part["properties"].clone());
    let whole = merged(base, part);
    merged(whole, json!({"properties": properties}))
}

fn bound(key: &str) -> Value {
    json!({"@path": format!("/{key}")})
}

fn merged(base: Value, extra: Value) -> Value {
    Value::Object(
        base.as_object()
            .into_iter()
            .chain(extra.as_object())
            .flatten()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}

fn options(pairs: &[(&str, &str)]) -> Vec<Value> {
    pairs
        .iter()
        .map(|(label, value)| json!({"label": label, "value": value}))
        .collect()
}

fn picker(key: &str, choices: &[(&str, &str)]) -> Value {
    json!({"options": options(choices), "value": bound(key), "variant": "mutuallyExclusive"})
}

fn date_input(key: &str) -> Value {
    json!({"value": bound(key), "enableDate": true})
}

fn open_url(url: &str) -> Value {
    json!({"functionCall": {"@call": "openUrl", "args": {"url": url}}})
}

fn shown(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// A property name as people read it: `postal_code` is "Postal code".
fn readable(name: &str) -> String {
    let spaced = name.replace('_', " ");
    let mut letters = spaced.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// The component under the id `prefix`, with every id it names renamed beneath it.
fn beneath(mut component: Value, prefix: &str) -> Value {
    let renamed = |name: &Value| json!(format!("{prefix}_{}", name.as_str().unwrap_or_default()));
    ["id", "child"].iter().for_each(|key| {
        component
            .get_mut(*key)
            .into_iter()
            .for_each(|name| *name = renamed(name))
    });
    component
        .get_mut("children")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .for_each(|name| *name = renamed(name));
    component
}

/// Every button's event carries the inputs and the filled data of the surface, each top-level key bound, so the action
/// holds what was filled and chosen; a value the button names itself is kept.
fn answering(components: Vec<Value>, data: &Value) -> Vec<Value> {
    let inputs = components
        .iter()
        .filter_map(|c| {
            c["value"]["@path"]
                .as_str()?
                .split('/')
                .nth(1)
                .map(str::to_string)
        })
        .collect::<Vec<_>>();
    let filled = data
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, _)| key.clone());
    let context = Value::Object(
        inputs
            .into_iter()
            .chain(filled)
            .unique()
            .map(|key| (key.clone(), bound(&key)))
            .collect(),
    );
    components
        .into_iter()
        .map(|component| with_context(component, &context))
        .collect()
}

fn with_context(mut component: Value, context: &Value) -> Value {
    component
        .pointer_mut("/action/event")
        .and_then(Value::as_object_mut)
        .into_iter()
        .for_each(|event| {
            let named = event.get("context").cloned().unwrap_or_default();
            event.insert("context".to_string(), merged(context.clone(), named));
        });
    component
}

/// `root` renamed `content` in a ready-made message's components, and wherever a component names it.
fn rerooted(mut message: Value) -> Value {
    let rename = |name: &mut Value| {
        Some(name)
            .filter(|name| *name == "root")
            .into_iter()
            .for_each(|name| *name = json!("content"))
    };
    ["/createSurface/components", "/updateComponents/components"]
        .iter()
        .for_each(|path| {
            message
                .pointer_mut(path)
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
                .for_each(|component| {
                    ["id", "child"]
                        .iter()
                        .for_each(|key| component.get_mut(*key).into_iter().for_each(rename));
                    component
                        .get_mut("children")
                        .and_then(Value::as_array_mut)
                        .into_iter()
                        .flatten()
                        .for_each(rename);
                })
        });
    message
}

/// What surrounds a surface when it is sent: the sender's avatar, the time shown, and the read mark's icons
/// (sent, read), kept in the data model so a read can change it.
#[derive(Default)]
pub(super) struct Frame {
    pub avatar: Option<Value>,
    pub time: Option<String>,
    pub mark: Option<(Value, Value)>,
}

impl Frame {
    fn footer(&self) -> Vec<Value> {
        let time = self.time.iter().map(
            |text| json!({"id": "time", "component": "Text", "variant": "caption", "text": text}),
        );
        let mark = self
            .mark
            .iter()
            .map(|_| json!({"id": "mark", "component": "Icon", "name": bound("meta/mark")}));
        time.chain(mark).collect()
    }

    fn wrap(&self, top: &[String]) -> Vec<Value> {
        let footer = self.footer();
        let ids = footer
            .iter()
            .map(|part| part["id"].clone())
            .collect::<Vec<_>>();
        let row =
            (!ids.is_empty()).then(|| json!({"id": "footer", "component": "Row", "children": ids}));
        let body = top
            .iter()
            .map(|id| json!(id))
            .chain(row.iter().map(|_| json!("footer")))
            .collect::<Vec<_>>();
        let outer = self
            .avatar
            .iter()
            .map(|_| json!("avatar"))
            .chain([json!("body")])
            .collect::<Vec<_>>();
        let frame = [
            json!({"id": "root", "component": "Row", "children": outer}),
            json!({"id": "body", "component": "Column", "children": body}),
        ];
        frame
            .into_iter()
            .chain(self.avatar.clone())
            .chain(row)
            .chain(footer)
            .collect()
    }

    /// The data model: the surface's data, and the read mark's icons under `meta`.
    fn model(&self, data: &Value) -> Value {
        let meta = self.mark.as_ref().map_or(
            json!({}),
            |(sent, read)| json!({"meta": {"mark": sent, "sent": sent, "read": read}}),
        );
        let model = merged(data.clone(), meta);
        model
            .as_object()
            .filter(|fields| !fields.is_empty())
            .map_or(json!({}), |_| json!({"dataModel": model}))
    }

    fn is_empty(&self) -> bool {
        self.avatar.is_none() && self.time.is_none() && self.mark.is_none()
    }

    /// The frame's components around the top-level ids: a column of them when there is nothing to frame them with.
    fn around(&self, top: &[String]) -> Vec<Value> {
        match self.is_empty() {
            true => vec![json!({"id": "root", "component": "Column", "children": top})],
            false => self.wrap(top),
        }
    }

    /// A ready-made `createSurface` with the frame around its content and the read mark in its data model.
    fn framing(&self, message: Value) -> Value {
        let create = &message["createSurface"];
        let components = create["components"]
            .as_array()
            .into_iter()
            .flatten()
            .cloned()
            .chain(self.around(&["content".to_string()]));
        let model = self.model(&create["dataModel"]);
        let framed = merged(
            merged(
                create.clone(),
                json!({"components": components.collect::<Vec<_>>()}),
            ),
            model,
        );
        merged(message, json!({"createSurface": framed}))
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Surface {
    components: Vec<Value>,
    top: Vec<String>,
    data: Value,
    labels: Vec<String>,
    ready: Option<Vec<Value>>,
}

impl Surface {
    pub fn new() -> Self {
        Self::default()
    }

    /// A model's own a2ui 1.0 messages (`createSurface`, `updateComponents`, `updateDataModel`, `deleteSurface`), each
    /// kept in order with its own surface id; when sent, its `root` is renamed `content` and framed like any surface.
    pub fn a2ui(messages: Vec<Value>) -> Self {
        Self {
            ready: Some(messages),
            ..Self::default()
        }
    }

    /// The surface, sent as blocking: while it is open the typing box is off.
    pub fn blocking(self) -> Self {
        unimplemented!("#385")
    }

    /// The a2ui 1.0 messages that create the surface `surface_id` and fill it.
    pub fn messages(&self, surface_id: &str) -> Vec<Value> {
        self.framed(surface_id, &Frame::default())
    }

    pub(super) fn framed(&self, surface_id: &str, frame: &Frame) -> Vec<Value> {
        match &self.ready {
            Some(messages) => messages
                .iter()
                .cloned()
                .map(rerooted)
                .map(|message| framed_ready(message, frame))
                .collect(),
            None => self.built(surface_id, frame),
        }
    }

    fn built(&self, surface_id: &str, frame: &Frame) -> Vec<Value> {
        let (top, labels) = self.labelled();
        let outer = frame.around(&top);
        let components = answering(
            outer
                .into_iter()
                .chain(labels)
                .chain(self.components.clone())
                .collect(),
            &self.data,
        );
        let create = merged(
            json!({"surfaceId": surface_id, "catalogId": CATALOG, "sendDataModel": true}),
            frame.model(&self.data),
        );
        vec![
            json!({"version": VERSION, "createSurface": create}),
            json!({"version": VERSION, "updateComponents": {"surfaceId": surface_id, "components": components}}),
        ]
    }

    /// The top-level ids with the labels' row first, and the labels' components.
    fn labelled(&self) -> (Vec<String>, Vec<Value>) {
        let ids = (0..self.labels.len())
            .map(|n| format!("label{n}"))
            .collect::<Vec<_>>();
        let texts = self.labels.iter().zip(&ids).map(
            |(text, id)| json!({"id": id, "component": "Text", "variant": "caption", "text": text}),
        );
        let row =
            (!ids.is_empty()).then(|| json!({"id": "labels", "component": "Row", "children": ids}));
        let top = row
            .iter()
            .map(|_| "labels".to_string())
            .chain(self.top.clone())
            .collect();
        (top, row.into_iter().chain(texts).collect())
    }

    fn next_id(&self) -> String {
        format!("c{}", self.components.len())
    }

    fn push(self, id: String, parts: Vec<Value>) -> Self {
        Self {
            components: [self.components, parts].concat(),
            top: [self.top, vec![id]].concat(),
            ..self
        }
    }

    fn leaf(self, component: &str, props: Value) -> Self {
        let id = self.next_id();
        let node = merged(json!({"id": id, "component": component}), props);
        self.push(id, vec![node])
    }

    fn nest(
        self,
        build: impl FnOnce(Surface) -> Surface,
        shape: impl FnOnce(&str, Vec<String>) -> Vec<Value>,
    ) -> Self {
        let id = self.next_id();
        let inner = build(Surface::new());
        let kids = inner.top.iter().map(|kid| format!("{id}_{kid}")).collect();
        let parts = shape(&id, kids)
            .into_iter()
            .chain(inner.components.into_iter().map(|part| beneath(part, &id)))
            .collect();
        let data = merged(self.data.clone(), inner.data);
        Self {
            data,
            ..self.push(id, parts)
        }
    }

    fn pressable(self, title: &str, action: Value) -> Self {
        let id = self.next_id();
        let button =
            json!({"id": id, "component": "Button", "child": format!("{id}t"), "action": action});
        let label = json!({"id": format!("{id}t"), "component": "Text", "text": title});
        self.push(id, vec![button, label])
    }

    pub fn text(self, text: &str) -> Self {
        self.leaf("Text", json!({"text": text}))
    }

    pub fn title(self, text: &str) -> Self {
        self.leaf("Text", json!({"text": format!("**{text}**")}))
    }

    pub fn subtitle(self, text: &str) -> Self {
        self.leaf("Text", json!({"text": text, "variant": "caption"}))
    }

    /// An image; `text` describes it to those who cannot see it.
    pub fn image(self, url: &str, text: &str) -> Self {
        self.leaf("Image", json!({"url": url, "description": text}))
    }

    /// One line: the name and its value.
    pub fn field(self, name: &str, value: &str) -> Self {
        let id = self.next_id();
        let row =
            json!({"id": id, "component": "Row", "children": [format!("{id}n"), format!("{id}v")]});
        let label = json!({"id": format!("{id}n"), "component": "Text", "variant": "caption", "text": name});
        let shown = json!({"id": format!("{id}v"), "component": "Text", "text": value});
        self.push(id, vec![row, label, shown])
    }

    /// One field per property of `value`, in its order; a property with no value is left out.
    pub fn fields(self, value: &impl Serialize) -> Self {
        let value = serde_json::to_value(value).unwrap_or_default();
        let present = value
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, value)| !value.is_null());
        present.fold(self, |surface, (name, value)| {
            surface.field(&readable(name), &shown(value))
        })
    }

    /// A header row of the items' property names, then one row of values per item.
    pub fn rows<T: Serialize>(self, items: &[T]) -> Self {
        let values = items
            .iter()
            .map(|item| serde_json::to_value(item).unwrap_or_default())
            .collect::<Vec<_>>();
        let names = values
            .first()
            .and_then(Value::as_object)
            .map(|first| first.keys().map(|name| readable(name)).collect::<Vec<_>>())
            .unwrap_or_default();
        let cell = |row: Surface, text: String, extra: Value| {
            row.leaf("Text", merged(json!({"text": text, "weight": 1}), extra))
        };
        let headed = self.row(|row| {
            names.into_iter().fold(row, |row, name| {
                cell(row, name, json!({"variant": "caption"}))
            })
        });
        values.iter().fold(headed, |surface, value| {
            surface.row(|row| {
                value
                    .as_object()
                    .into_iter()
                    .flatten()
                    .fold(row, |row, (_, item)| cell(row, shown(item), json!({})))
            })
        })
    }

    /// One input per property of the schema, in its order, bound to the data model under the property's name.
    pub fn inputs(self, schema: Schema) -> Self {
        self.inputs_under("", &schema.0)
    }

    fn inputs_under(self, path: &str, schema: &Value) -> Self {
        let properties = schema["properties"].as_object().into_iter().flatten();
        let label = |name: &str, property: &Value| {
            property["title"]
                .as_str()
                .map_or_else(|| readable(name), str::to_string)
        };
        properties.fold(self, |surface, (name, property)| {
            surface.input_for(&format!("{path}{name}"), &label(name, property), property)
        })
    }

    fn input_for(self, key: &str, label: &str, property: &Value) -> Self {
        match (
            property["type"].as_str(),
            property["format"].as_str(),
            property["enum"].as_array(),
        ) {
            (_, _, Some(choices)) => {
                let pairs = choices
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|choice| (choice, choice))
                    .collect::<Vec<_>>();
                self.leaf(
                    "ChoicePicker",
                    merged(picker(key, &pairs), json!({"label": label})),
                )
            }
            (Some("string"), Some("date" | "date-time"), _) => self.leaf(
                "DateTimeInput",
                merged(date_input(key), json!({"label": label})),
            ),
            (Some("integer" | "number"), _, _) => self.number(label, key),
            (Some("boolean"), _, _) => {
                self.leaf("CheckBox", json!({"label": label, "value": bound(key)}))
            }
            (Some("object"), _, _) => {
                self.column(|column| column.inputs_under(&format!("{key}/"), property))
            }
            _ => self.input(label, key),
        }
    }

    /// The data model the inputs show, such as a value to correct.
    pub fn filled(self, data: &impl Serialize) -> Self {
        let data = merged(
            self.data.clone(),
            serde_json::to_value(data).unwrap_or_default(),
        );
        Self { data, ..self }
    }

    /// A row of buttons, one per reply (at most 13); a press sends the action `key` with `{key: value}` in its context.
    pub fn quick_replies(self, key: &str, replies: &[Reply]) -> Self {
        self.row(|row| {
            replies
                .iter()
                .take(13)
                .fold(row, |row, reply| row.reply(key, reply))
        })
    }

    fn reply(self, key: &str, reply: &Reply) -> Self {
        let id = self.next_id();
        let action = json!({"event": {"name": key, "context": {key: reply.value}, "userMessage": reply.label}});
        let button =
            json!({"id": id, "component": "Button", "child": format!("{id}t"), "action": action});
        let label = json!({"id": format!("{id}t"), "component": "Text", "text": reply.label});
        let shown = reply.icon.iter().map(|icon| {
            let icon = json!({"id": format!("{id}i"), "component": "Icon", "name": icon});
            let row = json!({"id": format!("{id}r"), "component": "Row", "children": [format!("{id}i"), format!("{id}t")]});
            vec![merged(button.clone(), json!({"child": format!("{id}r")})), row, icon]
        });
        let parts = shown
            .into_iter()
            .flatten()
            .chain(reply.icon.is_none().then(|| button.clone()))
            .chain([label])
            .collect();
        self.push(id, parts)
    }

    /// Strings shown with the message.
    pub fn labels(self, labels: &[&str]) -> Self {
        Self {
            labels: labels.iter().map(|label| label.to_string()).collect(),
            ..self
        }
    }

    /// A button; `event` is the name of the action sent back when it is pressed.
    pub fn button(self, title: &str, event: &str) -> Self {
        self.pressable(
            title,
            json!({"event": {"name": event, "userMessage": title}}),
        )
    }

    pub fn row(self, build: impl FnOnce(Surface) -> Surface) -> Self {
        self.nest(build, |id, kids| {
            vec![json!({"id": id, "component": "Row", "children": kids})]
        })
    }

    pub fn column(self, build: impl FnOnce(Surface) -> Surface) -> Self {
        self.nest(build, |id, kids| {
            vec![json!({"id": id, "component": "Column", "children": kids})]
        })
    }

    pub fn card(self, build: impl FnOnce(Surface) -> Surface) -> Self {
        self.nest(build, |id, kids| {
            vec![
                json!({"id": id, "component": "Card", "child": format!("{id}b")}),
                json!({"id": format!("{id}b"), "component": "Column", "children": kids}),
            ]
        })
    }

    /// Cards side by side in a horizontal list.
    pub fn carousel(self, build: impl FnOnce(Surface) -> Surface) -> Self {
        self.nest(build, |id, kids| {
            vec![
                json!({"id": id, "component": "List", "direction": "horizontal", "children": kids}),
            ]
        })
    }

    /// A text field whose value is kept in the data model under `key`.
    pub fn input(self, label: &str, key: &str) -> Self {
        self.leaf("TextField", json!({"label": label, "value": bound(key)}))
    }

    pub fn number(self, label: &str, key: &str) -> Self {
        self.leaf(
            "TextField",
            json!({"label": label, "value": bound(key), "variant": "number"}),
        )
    }

    /// A multi-line text field whose value is kept in the data model under `key`.
    pub fn text_area(self, label: &str, key: &str) -> Self {
        self.leaf(
            "TextField",
            json!({"label": label, "value": bound(key), "variant": "longText"}),
        )
    }

    /// megh's attachment field: the user browses for files and attaches them; the data model holds them under `key`
    /// as a list of file data.
    pub fn attachment(self, label: &str, key: &str) -> Self {
        self.leaf(
            "Attachment",
            json!({"catalogId": MEGH, "label": label, "value": bound(key)}),
        )
    }

    /// Each file: a preview where it is an image, audio or video, its name, and a button that downloads it.
    pub fn attached(self, files: &[FileData]) -> Self {
        files.iter().fold(self, |surface, file| {
            let named = surface.preview(file).leaf(
                "Text",
                json!({"text": file.display_name, "variant": "caption"}),
            );
            named.pressable("Download", open_url(&format!("{}?download", file.file_uri)))
        })
    }

    fn preview(self, file: &FileData) -> Self {
        let shown = json!({"url": file.file_uri, "description": file.display_name});
        match file.mime_type.split('/').next() {
            Some("image") => self.leaf("Image", shown),
            Some("audio") => self.leaf("AudioPlayer", shown),
            Some("video") => self.leaf("Video", json!({"url": file.file_uri})),
            _ => self,
        }
    }

    pub fn choice(self, key: &str, choices: &[(&str, &str)]) -> Self {
        self.leaf("ChoicePicker", picker(key, choices))
    }

    pub fn calendar(self, key: &str) -> Self {
        self.leaf("DateTimeInput", date_input(key))
    }

    /// The fields, the question, and an approve and a reject button.
    pub fn approval(question: &str, fields: &[(&str, &str)]) -> Self {
        let shown = fields.iter().fold(Self::new(), |surface, (name, value)| {
            surface.field(name, value)
        });
        shown
            .text(question)
            .row(|row| row.button("Approve", "approve").button("Reject", "reject"))
    }

    pub fn selection(prompt: &str, choices: &[(&str, &str)], counted: bool) -> Self {
        let picked = Self::new().text(prompt).choice("selected", choices);
        match counted {
            true => picked.number("Count", "count").button("Send", "submit"),
            false => picked.button("Send", "submit"),
        }
    }

    pub fn login(url: &str) -> Self {
        Self::new().pressable("Log in", open_url(url))
    }

    pub fn logout(url: &str) -> Self {
        Self::new().pressable("Log out", open_url(url))
    }

    pub fn times(prompt: &str, slots: &[(&str, &str)]) -> Self {
        Self::new()
            .text(prompt)
            .choice("slot", slots)
            .button("Send", "submit")
    }

    pub fn date(prompt: &str) -> Self {
        Self::new()
            .text(prompt)
            .calendar("from")
            .button("Send", "submit")
    }

    pub fn range(prompt: &str) -> Self {
        Self::new()
            .text(prompt)
            .calendar("from")
            .calendar("to")
            .button("Send", "submit")
    }

    /// The client's own schema as a form, without what the server sets.
    pub fn intake() -> Self {
        let client = Schema::of::<crate::booking::client::Client>().without(&[
            "tenant_id",
            "id",
            "attributes",
            "created_at",
            "updated_at",
            "deleted_at",
        ]);
        Self::new().inputs(client).button("Send", "submit")
    }

    /// A rating and a comment, sent as the action `rating`; with icons, each icon sends its own rating.
    pub fn feedback(scale: Scale) -> Self {
        match scale {
            Scale::Words(words) => Self::new()
                .choice(
                    "rating",
                    &words.iter().map(|word| (*word, *word)).collect::<Vec<_>>(),
                )
                .text_area("Comment", "comment")
                .button("Send", "rating"),
            Scale::Slider { stops } => Self::new()
                .leaf(
                    "Slider",
                    json!({"label": "Rating", "min": 1, "max": stops, "value": bound("rating")}),
                )
                .text_area("Comment", "comment")
                .button("Send", "rating"),
            Scale::Icons { icon, count } => Self::new()
                .text_area("Comment", "comment")
                .row(|row| (1..=count).fold(row, |row, rating| row.rated(icon, rating))),
        }
    }

    fn rated(self, icon: &str, rating: u8) -> Self {
        let id = self.next_id();
        let action = json!({"event": {"name": "rating", "context": {"rating": rating}, "userMessage": rating.to_string()}});
        let button =
            json!({"id": id, "component": "Button", "child": format!("{id}i"), "action": action});
        let shown = json!({"id": format!("{id}i"), "component": "Icon", "name": icon});
        self.push(id, vec![button, shown])
    }
}

/// A ready-made message as it is sent: one that creates its surface gets the frame.
fn framed_ready(message: Value, frame: &Frame) -> Value {
    match message.get("createSurface") {
        Some(_) => frame.framing(message),
        None => message,
    }
}
