# TPD — Messaging

PRD feature 11. Messaging between a client of a tenant and a member of that tenant, for support, booking and the like. Not a user-to-user chat room. What is said is a2ui 1.0: the member (usually an AI agent) sends surfaces, the client answers with the renderer's action, the same JSON filled in. Rendering is the client's (Lit, Flutter and the like).

## Scope

Decided by the user:

- **Who talks:** a client (`guest`, `prospect`, `client`) and a member of the tenant (staff, a provider, or a machine such as an agent). The conversation is the client–member pair; no thread id is named.
- **Tenant:** a scope bound once, when messaging is constructed. One tenant's messages never reach another.
- **API:** `send(card, from, to)`; `send_event(signal, from, to)` for what is not a message (typing now, more such as waiting later); the backend listens with `on` and `on_event` the same way the browser does. No ids, surface ids or broker calls in user code.
- **a2ui:** minimal code, structs and serde, a2ui 1.0 (trika-rs is a reference, not a dependency). Plain text is an a2ui `Text`. A fluent builder with canned helpers; one button alone, rows, columns and several cards work.
- **Display, set once at construction, not per message:** the avatar is a function of the sender id returning an image, a vector or text; a timestamp; a read mark that is an emoji character. All three are fields of the message, not parts of its surface (#385).
- **Transport:** HTTP and SSE over the existing broker, very minimal glue, as kyrios-rs does it (store, then publish with the message id; a `HistoryProvider` reads the store). (a) a browser that is offline queues its sends; (b) the broker holds what is sent while the browser is away and delivers it on reconnect; (c) on reconnect the browser gets everything since the last it had, from the broker's queue or from the database. After a restart the browser fetches with `since`; the queue is not stored.
- **Forms from a schema:** little helpers layered on the builder. A typed value is the body of a card, with an optional title and subtitle and a row of buttons (approve/reject, or send). A filled value is shown as fields; an empty or prefilled form is inputs from a JSON schema, an entity's own (`ToSchema`) or any schema. A receipt or a payment is a filled form; a client intake is a form from the client's schema. Raw a2ui is a schema with optional data filled.
- **Labels:** a message may carry labels, plain strings shown with it.
- **Field order:** an entity's fields show in the type's order (`serde_json` and `utoipa` with `preserve_order`). The caller drops fields a form should not show (`Schema::without`).
- Unread counts are dropped. External connectors are future scope, not part of this TPD.
- **Attachments:** the user browses for files and attaches one or more to a message, as in Slack, in a custom a2ui component of megh's own catalog (`azuik.com:megh`, an identifier only). A file is referenced as the model's file data (`fileUri`, `mimeType`, `displayName`); serving it to a model is the agent framework's (trika), not megh's. A preview is the basic catalog's `Image`, `AudioPlayer` or `Video` by media type, with a download button for every file. The routes' absolute base is set once (`with_files_at`). megh's extra a2ui components live in their own package.
- **Client identity (11.8):** "login" is only how the browser comes to hold a token whose `sub` is the client; megh has no sign-in for clients and no `kind` field: a guest is a `clients` row with placeholder names. A guest gets its identity from a megh route, with no code in the host app. When the chat shows who the guest is, `client_id` is replaced on its messages and attachments by the matched client's and the guest is soft-deleted with the id it moved to (as Chatwoot's contact merge, Intercom's visitor conversion and Zendesk's user merge do); the browser that was the guest is then answered as that client. With no match, the guest is filled in and becomes the client. Checking who someone is (a one-time code) is the app's.
- One feature, one PR.
- **Web chat (#337):** a visitor on a website chats in `<megh-chat>`, both sides drawn, each message a2ui 1.0. The visitor's typed text is a surface with a `Text` component; a press is a2ui's `action`. A member may also send a2ui it already has (`createSurface`, `updateComponents`, `updateDataModel`, `deleteSurface`).
- **Guests cost nothing until they answer (#337):** a visit writes no client, no session and no message. The guest id is stable across reloads, so the same history is shown and the greeting is not repeated. The guest is written when it first answers; later it moves to a known client (`identify`).
- **Events (#337):** megh defines a few stock signals (opened, typing, thinking, read, reaction, moved); every other event and its payload is the library user's (`Custom`), in both directions.
- **Entities as a2ui components (11.14, #368):** an entity's schema, as its `ToSchema` gives it, describes it as a custom a2ui component for an agent to use. Sane defaults: `tenant_id`, `id` and `deleted_at` are left out; every other field stays, read-only ones too. The caller leaves out more (`without`, `only`) or keeps a default-dropped field (starting from `Schema::of`). Rendering is not part of it. megh does not depend on trika; the app hands the schema to its catalog.

## Built

- `migrations/{postgres,sqlite}/0001_initial.sql`: `messages (tenant_id, id, client_id, member_id, sender, body jsonb, read_at, created_at, reactions jsonb, reply_to uuid, avatar jsonb, time text, mark text, mark_read text, metadata jsonb)`.
- `src/messaging/surface.rs`:
  - `Surface` (`new`, `text`, `title`, `subtitle`, `image`, `field`, `fields`, `rows`, `button`, `row`, `column`, `card`, `carousel`, `input`, `number`, `text_area` (a multi-line `TextField`, variant `longText`), `choice`, `calendar`, `inputs`, `filled`, `labels`, `messages`), canned `approval`, `selection`, `login`, `logout`, `times`, `date`, `range`, `intake`, `feedback(Scale)` (a rating, a comment `text_area` and Send).
  - `title` is a bold `Text` (a2ui 1.0 `Text` has only `body` and `caption`), `subtitle` a caption. `image(url, text)` is an `Image` with `text` as its description. `fields(&value)`: one `field` per property of a serializable value, in its order; a property with no value is left out. `rows(&[T])`: a header row of the property names, then one row of values per item, every cell of equal weight so the columns line up.
  - A label is the schema's `title`, else the property name with `_` as spaces and a capital first letter (`postal_code` is "Postal code"), in `inputs`, `fields` and `rows`.
  - `row`, `column`, `card` and `carousel` give each component their closure returns an id of its own, so any surface nests, canned ones included (`column(|_| Surface::intake())`).
  - `inputs(Schema)`: per property, in order: an enum is a `choice`, a `date`/`date-time` a `calendar`, a number a `number`, a boolean a `CheckBox`, an object a nested column of its own inputs (bound under `/{name}/…`), anything else an `input`; each is labelled, choices and dates too. `filled(&data)`: the data model the inputs show.
  - `Schema::of::<T: ToSchema>()` resolves `$ref`, merges `allOf` (a flattened struct's fields come first) and takes a nullable `oneOf` or `type` as its type; `Schema::from(Value)` does the same for any schema; `without(&[..])` drops properties. `intake()` is the `Client` schema without `tenant_id`, `id`, `attributes`, `created_at`, `updated_at` and `deleted_at`.
  - `labels(&[..])`: a row of caption texts first in the message.
  - `attachment(label, key)`: `{"component": "Attachment", "catalogId": "azuik.com:megh", "label", "value": {"@path": "/key"}}`, its value a list of file data, sent with the surface's data. `attached(&[FileData])`: per file an `Image` (`image/*`, with the name as description), `AudioPlayer` (`audio/*`) or `Video` (`video/*`) with `url: fileUri`, none for another type; then the file's name as a caption and a Download button opening `{fileUri}?download`.
  - a2ui 1.0 as `@a2ui/web_core` 0.15.0 bundles it: `"version": "1.0"`, a binding is `{"@path": …}`, a function call `{"@call": …}`, and a component id is an identifier (a nested id is `c0_c1`).
  - A sent surface carries nothing but its own components: the avatar, time and read mark are fields of the message (see Chat surfaces).
- `Cargo.toml`: `serde_json` and `utoipa` with `preserve_order`, so JSON keys and schema properties keep their declared order.
- `src/messaging/message.rs`:
  - `Messaging::new(pool, broker, tenant_id)`, `with_avatar(fn(Uuid) -> Avatar)`, `with_timestamp(TimeFormat)`, `with_read_mark(ReadMark)`.
  - `send(surface, from, to) -> Message`: stored, then published on `tenants/{t}/clients/{client}/members/{member}` with the message id as event id. A pair of two members or two clients is `MessagingError::NotAPair`.
  - `send_event(Signal, from, to)`: `TypingOn`, `TypingOff`, `Read(up_to)`; published, not stored. A read marks what the other side sent up to `up_to` (`read_at`, the kept mark turned to the read emoji) and carries that emoji as `mark`.
  - `on(me, |Message|)`, `on_event(me, |Notice|)`: follow `me`'s topics on the broker (a member hears all its clients) and are not handed `me`'s own.
  - `History`: the broker's `HistoryProvider` for these topics, from `messages`; `*` for either side is any. A first look (`history_limit`) gives the latest `limit` messages, oldest first; a catch-up after an id gives the oldest after it.
  - `with_files_at(base)`: the absolute URL the routes are mounted at (`https://app.example.com/api/v1`); a file's `fileUri` is `{base}/tenants/{tenant_id}/attachments/{id}`, which an `<img>`, the download button and a model all load.
  - `router(cap, base)`: the browser's routes, signed in as a client (token `sub`): `POST /tenants/{tenant_id}/members/{member_id}/messages` `{body}`, `…/events` `{signal}` and `…/attachments`, and `GET /tenants/{tenant_id}/attachments/{id}`; takes the `Broker` from an `Extension`. `MessagingError::NotFound` is 404, `File` (an upload's temporary file unreadable) 500.
- `src/messaging/attachment.rs`:
  - `File { name, mime_type, bytes }`; `FileData { file_uri, mime_type, display_name }`, serialized camelCase as the model's `fileData`.
  - `Messaging::attach(File, from, to) -> FileData` keeps the file in `attachments` for the pair (`NotAPair` otherwise); `Messaging::file(&FileData) -> File` reads it back within the tenant. Neither is capped: the agent's own code calls them.
  - Upload: multipart `files[]`, read with `axum-params`' `Params` and `UploadFile` directly (megh's `Input` drops the uploads' temporary files before the handler runs), each kept with `attach` from the client to the member, in order; answers `[FileData]`. The route has `tower-http`'s `RequestBodyLimitLayer::new(cap)`: a larger body is 413 and nothing is kept. (axum's `DefaultBodyLimit` would not apply: `axum-params` reads the raw body.)
  - Download: the bytes with their `Content-Type`, `Content-Disposition: inline`, or `attachment; filename="…"` with `?download` (the name in printable ASCII, anything else and quotes as `_`), and `Content-Security-Policy: sandbox` and `X-Content-Type-Options: nosniff`, so an uploaded SVG or HTML opened from its URL runs no script; only the pair's client reads it, anyone else gets 404.
- `migrations/{postgres,sqlite}/0001_initial.sql`: `attachments (tenant_id, id, client_id, member_id, name, mime_type, bytes bytea, created_at)`, key `(tenant_id, id)`.
- `Cargo.toml`: `tower-http` with `limit`, `tokio` with `io-util` (reading an upload).
- `ui/sdk/src/messaging.ts`: `Chat({base, events, tenant, client, member})` with `on`, `on_event`, `send`, `send_event`, `close`. It follows the pair's topic with `history_limit=50`; the browser's `EventSource` reconnects with `Last-Event-ID`; a send that cannot reach the server is queued in memory and sent in order on `online`.
- `ui/a2ui` (`@megh/a2ui` 0.1.0), megh's a2ui components beyond the basic catalog, on `@a2ui/web_core` 0.15.0, `lit` and `zod` 3 (web_core's own major); `ui/sdk` keeps no dependencies:
  - `catalog.json`: the catalog `azuik.com:megh` with `Attachment` (`label`, `value`, `weight`), as a2ui 1.0 catalog JSON.
  - `src/index.ts`: `AttachmentApi`; `upload(place, files)` posts `files[]` to the pair with the cookie and parses the answer as `FileData[]`, throwing on a refusal such as 413; `AttachmentElement` (Lit, shadow DOM, `--a2ui-*` variables): a label and a multiple file input, each chosen file uploaded and shown as a chip with its name and a remove button, the list written to the bound path; `meghCatalog({base, tenant, member})` is a web_core `Catalog` of id `azuik.com:megh` whose element uploads to that member (one custom element, `megh-attachment-{member}`, per member), registered beside the basic catalog: `new MessageProcessor([basicCatalog, meghCatalog(place)], answered)`.
- Tests: `tests/messaging_surface_test.rs` (36), `tests/messaging_broker_test.rs` (11), `tests/messaging_attachment_test.rs` (5), `ui/sdk/test/messaging.test.ts` (5), `ui/a2ui/test/attachment.test.ts` (4: the catalog id, a basic-catalog surface holding `Attachment` loads in web_core with no error, the upload request and its refusal).
- Checked against `@a2ui/web_core` 0.15.0: every canned surface, a typed review card with labels, a `Client` form and a raw-schema form, each sent through `Messaging` on Postgres with avatar, timestamp and read mark, then a read. All 29 messages pass its bundled 1.0 JSON schemas and load in its v1.0 `MessageProcessor` with the v1 basic catalog. The read turns the mark to `doneAll`, and pressing the form's Send, resolved by web_core, gives an action whose context holds the filled values. A sample conversation of every canned surface, product cards with images, a nested intake and log in, and a receipt in rows, built by the builder and sent through Postgres, renders with `@a2ui/lit` 0.15.0 on web_core's v1.0 core in a browser; presses come back with the filled values. Not drawn by Flutter.
- Run live (scratch server, real Postgres, HTTP and SSE): the agent's card, the agent's typing, the client's answer, typing and read all reached the other side; the stored mark turned to `doneAll`; after a server restart a reconnect with the last id received the missed message from the database. Not run in a real browser.
- Attachments run live (scratch server, real Postgres and HTTP, `router(5 MB, base)`, a real browser with `@a2ui/lit` 0.15.0 and `meghCatalog`): the agent's `attachment` surface rendered the field; an image, a WAV and a PDF chosen were uploaded and shown as chips, a fourth was removed; Send carried the three as file data; the agent read each back with `file` (bytes and type intact) and replied with `attached` of them and a text file it attached itself: the image previewed from its `fileUri`, the audio player loaded, each file had its caption and Download, and `?download` answered `attachment; filename="area.png"`. A 6 MB upload was 413, a 1 KB one 200. `Video` was checked only as builder JSON; the element's upload is not an automated test, only this live run; sign-in was a fixed token, not a real session.
- Client identity (issue #258):
  - `JwtSession::issue_client(tenant_id, client_id)` (`src/auth/token.rs`, async): a token with `sub` the client, `aud` the tenant and the client's grants: its role's in the tenant and its own; a client not yet stored has the role the business's `mint` gives it, carried in `roles` (TPD-grants, #341). A tenant whose clients chat gives their roles `tenants:read members:read messages:create events:create attachments:create attachments:read`. `jwt_session`'s renewal: a session with a user renews as before; one with no user but a client (`"client"`: the tenant and the client) renews as that client, followed to the client it moved to.
  - `src/messaging/identity.rs`:
    - `guests(jwt) -> OpenApiRouter<AppContext>`: `POST /tenants/{tenant_id}/guests`, no token needed, mounted inside the session layer. The client of the bearer token the website kept (#345), else the session's client for this tenant, followed to the client it moved to, or else a new guest (`Guest` as first, last and display name, written with its token's role); kept in the session; answers `{client_id, token, expires_in}` with the token of `issue_client` and sets no cookie. A token or session client of another tenant is not used there.
    - `Messaging::identify(guest, client)`, one transaction: the guest soft-deleted with `moved_to = client` (`NotFound` unless it is a live client of the tenant), then `WITH moved AS (UPDATE messages SET client_id = $client … RETURNING member_id) SELECT DISTINCT member_id FROM moved`, then the same update on `attachments`; after the commit, `Signal::Moved(client)` from each of those members to the guest, so an open widget calls the guest route again and follows the client's topic.
    - `follows(token, topic) -> bool`, the broker's authorizer: a token follows a messaging topic of its tenant (`aud`) whose client or member is its `sub`; no token follows nothing. `on` and `on_event` subscribe with the listener's own identity (`sub` the party, `aud` the tenant), so they work behind it.
  - `Signal::Moved(Uuid)`, published, not stored; `MessagingError` gains `Session` and `Token` (500). `ui/sdk`: `Signal` has `{ moved }`.
  - `migrations/{postgres,sqlite}/0001_initial.sql`: `clients.moved_to`.
  - Tests: `tests/messaging_identity_test.rs` (11): the known client's token and its scope, refused in another tenant; a first visit makes a guest that the same session stays, another tenant another guest; an expired guest token renewed from the session; `identify` moves messages and attachments, soft-deletes the guest with `moved_to` and tells the widget; afterwards the same session is the client by the route and by renewal; only a live guest is identified; `follows` for a client and a member; both sides hear each other on a `follows` broker.
  - Examples on Postgres, sharing `examples/common/identity.rs`: a salon served on a local port (the guest route, messaging and booking behind `jwt_session` and the authorizer, the event stream, a `follows` broker with `History`), its agent (a machine member with `on`, booking over HTTP with its own token) and a browser over HTTP and SSE keeping its own cookies. The one-time code is the month and year (`112026`).
    - `examples/identity_guest.rs` (A): a haircut, a stylist, a day and that day's open times from `slots:search`, intake, the code; with Ada's email the chat moves to her and the browser, told `moved`, becomes her; with `-- new` (Grace) the guest is filled in and is the client; the appointment card, Book, and the appointment is booked for that client.
    - `examples/identity_upfront.rs` (B): email first; Ada gets the code and the move, Grace (`-- new`) the intake with her email filled in and the code; then the booking.
    - `examples/identity_known.rs` (C): the host issues `issue_client` for Ada; the browser chats and books with it as a bearer token.
  - Run live on Postgres, all five cases: each booked for the right client; after a move the guest had 0 messages and the client all of them (14), the guest row soft-deleted with `moved_to`; Grace's guest row held her name and email. Not run in a real browser or with the `ui/sdk` `Chat`; CSRF (`csrf_unless_bearer`) was not mounted in the examples.

### The web chat (#337)

As its developer writes it, XYZ Salon: each item of the chat (text, quick replies with icons, a product catalog with images, prices and counts, booking times with a calendar behind More, a reaction, an attachment, feedback, a client intake bound to `Client`) and the website. `// NEW` marks what #337 added. An icon name is one of the basic catalog's (a2ui 1.0 `Icon`), else an `svgPath`.

Built, by file:
- `src/messaging/surface.rs`: `Reply` and `quick_replies` (at most 13; a button with an icon has a `Row` of `Icon` and label); `Schema::only`; `Scale::{Words, Icons, Slider}` (`Stars` removed), feedback sent as `rating`; `Surface::a2ui` keeps every message as written.
- `src/messaging/message.rs`: `Signal` gains `Opened`, `ThinkingOn`, `ThinkingOff`, `Reacted`, `Custom(Value)` (no longer `Copy`); `Reaction`, `Message.reactions`, `Message::action`, `Message::text`, `Action`; a reaction replaces the reactor's earlier one on that message; `with_greeting`: `on` answers `Opened` from a client with no stored messages by publishing the greeting, and stores it 1 ms before the client's first message when that is the pair's only one; `Party::id` is public; the browser's `send` route writes the guest (`answered`).
- `src/messaging/identity.rs`: the guest route takes the client from the bearer token (#345: tenant-matching, signed here, expired less than a year ago), else the session, else a new uuid v7 written nowhere; `answered` inserts the guest row (`ON CONFLICT DO NOTHING`) and keeps it in the session when there is one.
- `src/auth/token.rs`: `JwtSession::decode` is `pub(crate)`. `messages.reactions` and `reply_to` in `migrations/{postgres,sqlite}/0001_initial.sql`.
- `ui/sdk/src/messaging.ts`: `Chat.on` hears both sides; `Chat` sends `opened` once its stream first opens (not before, so the member's unstored greeting cannot arrive before the browser hears; not again on a reconnect); `Signal` and `Reaction` types. `ui/a2ui/src/chat.ts`: `ChatElement` (`<megh-chat>`), exported from `@megh/a2ui`, which gains `@a2ui/lit` 0.16, `@a2ui/web_core` 0.16.1, `uuid` and `@megh/auth`.
- Tests: `tests/messaging_surface_test.rs` (49), `tests/messaging_broker_test.rs` (22) and `tests/messaging_identity_test.rs` (13), the last two each on SQLite and Postgres; `ui/sdk/test/messaging.test.ts` (7), `ui/a2ui/test/chat.test.ts` (15).
- Run live on Postgres over HTTP and SSE, in a browser, `<megh-chat>` bundled with Vite: visits and reloads wrote 0 clients and 0 messages; the first press wrote the guest, then the greeting, the press and the times in that order; the intake created Ada, `identify` moved 7 messages and the widget followed `moved`; Confirm booked the appointment through `appointments`; the rating and a reaction worked; a reload redrew the whole history with its read marks and reaction. With `opened` sent once the stream is open, five fresh loads each drew the greeting and stored nothing.

**The server, wired once.**
```rust
let broker = Broker::new().with_authorizer(messaging::follows).with_history_provider(History::new(pool.clone()));
let messaging = Messaging::new(pool.clone(), broker.clone(), salon)
    .with_avatar(|_| Avatar::Image("https://xyzsalon.com/logo.png".into()))
    .with_timestamp(TimeFormat("%a %H:%M"))
    .with_read_mark(mark)
    .with_files_at("https://api.xyzsalon.com/api/v1")
    .with_greeting(welcome);                                    // NEW: shown to a visitor with no history; stored only once they answer
// routes unchanged: guests(jwt), messaging::router(5 << 20, …), /events
let replying = messaging.clone();
messaging.on(Party::Member(agent), move |message| drop(tokio::spawn(answer(replying.clone(), agent, message))));
messaging.on_event(Party::Member(agent), widget_events);
```

**The agent.**
```rust
async fn answer(messaging: Messaging, agent: Uuid, message: Message) -> Result<(), SalonError> {
    let me = Party::Member(agent);
    messaging.send_event(Signal::ThinkingOn, me, message.from).await?;                      // NEW: "thinking…" in the widget
    match (message.action(), message.text()) {                                              // NEW: Message::action, Message::text
        (Some(action), _) => messaging.send(step(&messaging, me, message.from, action).await?, me, message.from).await.map(drop)?,
        (None, Some(text)) if text.contains("thank") =>
            messaging.send_event(Signal::Reacted { message: message.id, emoji: "👍".into() }, me, message.from).await?,  // NEW: a reaction
        (None, Some(text)) => messaging.send(Surface::new().text(&format!("You said \"{text}\". Pick a service to start.")), me, message.from).await.map(drop)?,
        (None, None) => (),
    };
    Ok(())
}

async fn step(messaging: &Messaging, me: Party, from: Party, action: Action) -> Result<Surface, SalonError> {
    let chosen = &action.context;                       // NEW: carries the surface's filled data too (the service chosen earlier), not only its inputs
    match action.name.as_str() {
        "service" => Ok(times(chosen, &open_times(chosen, today()).await?)),
        "more_dates" => Ok(Surface::new().text("Which day suits you?").calendar("day").button("Show times", "day").filled(chosen)),
        "day" => Ok(times(chosen, &open_times(chosen, chosen["day"].as_str()).await?)),
        "slot" => Ok(catalog(chosen, &products().await?)),
        "cart" => Ok(intake(chosen)),
        "intake" => book(messaging, from, chosen).await,
        "photos" => Ok(Surface::new().text("Got them, thank you!").attached(&[messaging.attach(price_list(), me, from).await?])),
        "rating" => Ok(Surface::new().text("Thanks for your feedback. See you soon!")),
        _ => Ok(Surface::new().text("Sorry, I did not get that.")),
    }
}
```

**The surfaces.**
```rust
// simple text and a quick reply of items, each with an optional icon
fn welcome() -> Surface {
    Surface::new()
        .title("Welcome to XYZ Salon")
        .text("Which service do you want to book?")
        .quick_replies("service", &[                                         // NEW: up to 13; a press sends action "service", context {"service": "mens_haircut"}
            Reply::new("Men's Haircut", "mens_haircut").icon("person"),
            Reply::new("Hair Color", "hair_color").icon("favorite"),
            Reply::new("Women's Haircut", "womens_haircut"),
        ])
}

// booking times; More opens a calendar ("more_dates")
fn times(chosen: &Value, slots: &[Slot]) -> Surface {
    let shown = slots.iter().map(|slot| (slot.label.as_str(), slot.starts_at.as_str())).collect::<Vec<_>>();
    Surface::new()
        .text("These times are open:")
        .choice("slot", &shown)
        .row(|row| row.button("Book this time", "slot").button("More dates", "more_dates"))
        .filled(chosen)
}

// a catalog of products with images and prices, a count each, then submit
fn catalog(chosen: &Value, products: &[Product]) -> Surface {
    Surface::new()
        .text("Anything to take home?")
        .carousel(|cards| products.iter().fold(cards, |cards, product| cards.card(|card| card
            .image(&product.image_url, &product.name)
            .title(&product.name)
            .subtitle(&product.price)                                        // "$24.00"
            .number("Count", &format!("cart/{}", product.id)))))
        .button("Add to booking", "cart")
        .filled(chosen)
}

// a client intake bound to the Client entity
fn intake(chosen: &Value) -> Surface {
    let who = Schema::of::<Client>().only(&["first_name", "last_name", "email", "mobile_phone"]);   // NEW: Schema::only
    Surface::new().text("Who is the booking for?").inputs(who).button("Book", "intake").filled(chosen)
}

// booked: text, then an attachment field for the client's photos, then feedback
async fn book(messaging: &Messaging, guest: Party, chosen: &Value) -> Result<Surface, SalonError> {
    let person: Person = serde_json::from_value(chosen.clone())?;
    let client = match known(&person.email).await? {
        Some(client) => messaging.identify(guest.id(), client).await.map(|_| client)?,    // the anonymous chat moves to the known client
        None => fill_guest(guest.id(), &person).await?,                                    // the guest becomes the client
    };
    let booked = create_appointment(client, chosen).await?;
    Ok(Surface::new()
        .text(&format!("Booked for {}. See you then!", booked.starts_at))
        .text("Want to show us the style you have in mind?")
        .attachment("Photos", "photos")
        .button("Send", "photos"))
}

// feedback: words or a slider of n stops with Send, or icons such as stars, each sending its rating; the action is "rating"
Surface::feedback(Scale::Words(&["Excellent", "Good", "Bad"]));
Surface::feedback(Scale::Icons { icon: "star", count: 5 });                  // NEW
Surface::feedback(Scale::Slider { stops: 10 });                              // NEW: replaces Scale::Stars, which was a slider
```

**The salon's own events.**
```rust
#[derive(Deserialize)]
#[serde(tag = "name", content = "payload", rename_all = "snake_case")]
enum Widget { Preferences { language: String }, Hidden, FullScreen }

fn widget_events(notice: Notice) {
    match notice.signal {
        Signal::Custom(event) => match serde_json::from_value::<Widget>(event) { _ => () },   // NEW: Signal::Custom; the salon decides
        _ => (),
    }
}
```

**The website.**
```html
<script type="module">import '@megh/a2ui'</script>
<megh-chat id="chat" base="https://api.xyzsalon.com/api/v1" events="https://api.xyzsalon.com/events" tenant="…" member="…"></megh-chat>
<script type="module">
  const chat = document.getElementById('chat')
  chat.send_event({ custom: { name: 'preferences', payload: { language: 'en' } } })
  document.addEventListener('visibilitychange', () => document.hidden && chat.send_event({ custom: { name: 'hidden' } }))
  chat.addEventListener('megh-event', (event) => event.detail.name === 'full_screen' && chat.requestFullscreen())
</script>
<style>
  megh-chat [data-from="client"] { margin-inline-start: auto }
</style>
```
The widget draws every surface above, a reaction picker on each message, the typing (`.typing`) and thinking (`.thinking`) indicators, the read marks and the composer. The host page sets a2ui's markdown renderer (`setMarkdownRenderer(renderMarkdown)` from `@a2ui/markdown-it`, for `title`'s bold), the icon font and the `--a2ui-*` colours.

**Interfaces.**
```rust
impl Messaging {
    pub fn with_greeting(self, greeting: fn() -> Surface) -> Self;
}
pub enum Signal { Opened, TypingOn, TypingOff, ThinkingOn, ThinkingOff, Read(Uuid), Reacted { message: Uuid, emoji: String }, Moved(Uuid), Custom(Value) }
impl Message {
    pub fn action(&self) -> Option<Action>;          // the body is a2ui's `action`
    pub fn text(&self) -> Option<String>;            // the body is a surface of one `Text`
}
pub struct Action { pub name: String, pub surface_id: String, pub context: Value }
impl Surface {
    pub fn quick_replies(self, key: &str, replies: &[Reply]) -> Self;
    pub fn a2ui(messages: Vec<Value>) -> Self;       // a model's own a2ui, every message as written
}
pub struct Reply { /* label, value, icon */ }
impl Reply {
    pub fn new(label: &str, value: &str) -> Self;
    pub fn icon(self, name: &str) -> Self;
}
impl Schema {
    pub fn only(self, names: &[&str]) -> Self;
}
pub enum Scale { Words(&'static [&'static str]), Icons { icon: &'static str, count: u8 }, Slider { stops: u8 } }
```
```ts
// ui/a2ui/src/chat.ts, exported from @megh/a2ui, registered as <megh-chat>
export class ChatElement extends LitElement {
  base: string; events: string; tenant: string; member: string
  send_event(signal: Signal): Promise<void>       // stock or { custom: { name, payload? } }
}                                                 // dispatches 'megh-event' with a member's Custom payload
```

**Wire.**
```json
[{"version": "1.0", "createSurface": {"surfaceId": "0193…", "catalogId": "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
  "components": [{"id": "root", "component": "Text", "text": "Do you sell shampoo?"}]}}]
```
```json
{"version": "1.0", "action": {"name": "service", "surfaceId": "0193…", "sourceComponentId": "c2", "timestamp": "2026-11-29T10:15:30.000Z",
  "context": {"service": "mens_haircut"}, "userMessage": "Men's Haircut"}}
```
```json
"opened"   "thinking_on"   {"reacted": {"message": "0193…", "emoji": "👍"}}   {"custom": {"name": "hidden"}}
```

**Identity.**
1. First visit: the guest route answers a new guest id (uuid v7) and a signed token for it, which `<megh-chat>` keeps in the website's `localStorage` (#345). No `clients` row, no session row, no message, no cookie. With no history the widget shows the greeting, not stored.
2. Reload: the same token sent back as a bearer token, the same guest id: its history, or the greeting again if it has none; nothing duplicated.
3. First answer: the guest's `clients` row, then the greeting, then the answer are written.
4. Intake: a known client: `identify` moves the chat there and the widget follows `moved`; none: the guest's row is filled in and is the client.

**Stored.** A reaction is kept on its message (`messages.reactions`), so it shows after a reload. Opened, typing, thinking and custom events are published, not stored.

**Tests.** `tests/messaging_surface_test.rs`: quick replies with and without an icon; `Schema::only`; each `Scale`; `Surface::a2ui` keeps every message as written. `tests/messaging_broker_test.rs`: each new signal reaches the other side; a reaction is stored and in history; `Message::action` and `Message::text`. `tests/messaging_identity_test.rs`: a visit writes no client and no session; a reload is the same guest; the first answer writes the guest, the greeting and the answer; `identify` after that. `ui/sdk/test/messaging.test.ts`: the client's own message is heard. `ui/a2ui/test/chat.test.ts`: greeting with no history; both sides drawn in order; a press posts the action; the composer posts a `Text` surface; a reaction; indicators; a custom event both ways; `moved` reconnects.

### Reply-to (PRD 11.2, #337)

A reply is an ordinary message with `reply_to`, the id of the message of the same pair it answers.
```rust
// the agent answers a message the client sent: from and to come from that message
messaging.reply(Surface::new().text("Yes, 10:00 is free."), &question).await?;
```
```rust
impl Messaging {
    /// Sends the surface as a reply to `message`, from its recipient to its sender.
    pub async fn reply(&self, surface: Surface, message: &Message) -> Result<Message, MessagingError>;
}
pub struct Message { /* … */ pub reply_to: Option<Uuid> }
```
```ts
chat.send(body, replyTo)   // ui/sdk Chat: send(body: unknown, reply_to?: string)
```
- `POST …/members/{member_id}/messages` takes `{"body": […], "reply_to": "…"}`; a `reply_to` that is not a message of this client and member is 404.
- Wire and history: `{"kind": "message", "id": "…", "reply_to": "…", "body": […], "reactions": [], "created_at": "…"}`; `reply_to` is `null` on a message that answers none.
- Stored: `messages.reply_to UUID`, nullable, beside `reactions`.
- `<megh-chat>`: a Reply button on each message; pressing it shows the quoted message above the composer (`.replying`, with a cancel ×) and the next typed text is sent with `reply_to`. A reply shows a quote of the original above it (`blockquote.reply`): its `Text` components' texts outside megh's frame (avatar, time, labels), or "a message"; clicking the quote scrolls to the original (`li[data-message]`).
- Built in `src/messaging/message.rs` (`reply`, `Message.reply_to`; `insert` writes a message that answers another only if that one is of the same pair, else `NotFound`), `migrations/{postgres,sqlite}/0001_initial.sql`, `ui/sdk/src/messaging.ts` and `ui/a2ui/src/chat.ts`.
- Tests: `tests/messaging_broker_test.rs`: `reply` names the message, goes from its recipient to its sender and is in history; the browser's route keeps `reply_to` and refuses one of another pair. `ui/sdk/test/messaging.test.ts`: `send(body, reply_to)` posts it. `ui/a2ui/test/chat.test.ts`: Reply quotes the message above the composer and the typed text is sent with `reply_to`; a reply can be cancelled; a reply is drawn with a quote of the original, without the frame's avatar, time and labels.
- Run live on Postgres in a browser: the agent's `reply` to a typed question was drawn with its quote; the visitor's Reply to that answer was sent with `reply_to` and heard by the agent; after a reload both replies kept their quotes from history.

**The greeting's id (#392).** The greeting a client is shown and the one stored are one message: its id is a UUID v7 with the time of the client's id and, as its other bits, the client's id XOR the member's (`message.rs`, private). Nothing is written for it before the client's first message.

- A `reply_to` of that id is kept while the pair has no member message, so the first message can answer the greeting; any other id not of the pair is still 404.
- The greeting is stored when the pair has no message older than the answer, so two first messages sent at once store one greeting.
- `<megh-chat>` draws a message id once: a second tab's `opened` publishes the greeting again.

**A refused send (#392).** A send the server answers with a status outside 2xx is dropped from the queue; `Chat.send` then rejects and `send_event` stays silent. `<megh-chat>` puts back the typed text, the quoted message and the open surfaces, with no error text.

```ts
try { await chat.send(body, replyTo) }
catch { /* refused: keep the text */ }
```

A message queued while offline and refused later is still lost: its `send` has already resolved.

**Tests (#392).** `tests/messaging_identity_test.rs` or `tests/messaging_broker_test.rs`: a reply to the greeting shown is kept and stored, as the first message and after one; two first messages sent at once store one greeting; another unknown `reply_to` is 404. `ui/sdk/test/messaging.test.ts`: a refused send rejects and is not sent again; a refused event does not. `ui/a2ui/test/chat.test.ts`: a refused send puts back the text, the quote and the open surface; a message id heard twice is drawn once.

### A website's guest holds a bearer token (#345)

A website is cross-site to the API, so a `SameSite=Lax` cookie is not sent from it, and a guest cookie replaced a signed-in member's `jwt_token` in the same browser. A website's guest therefore holds a bearer token, never a cookie, as Intercom, Zendesk and Chatwoot keep their visitor's identity on the website's own origin.

```ts
const chat = new Chat({ base, events, tenant, client: guest.client_id, member, token: guest.token })
```

- `src/messaging/identity.rs`: the guest route reads `Authorization: Bearer` (no longer the cookie), answers `{client_id, token, expires_in}` and sets no cookie. A token expired less than a year ago (`KEPT`) is still that guest, and the answer is a fresh token for it.
- `src/auth/token.rs`: `JwtSession::decode_within(jwt, within)`, the claims of a token signed here that expired less than `within` ago; `client_cookie` removed.
- `ui/sdk/src/messaging.ts`: `ChatConfig.token`. With it, every call carries `Authorization: Bearer` and no cookie; the stream is read with npm `eventsource` (5.1, MIT) and a fetch that adds the header, since the browser's `EventSource` cannot send one. Without it, cookies as before.
- `ui/a2ui/src/chat.ts`: `<megh-chat>` keeps the answered token in `localStorage` under `megh-guest:{tenant}`, sends it to the guest route on the next visit, and gives it to `Chat`; `token` is readable for the attachment field. `ui/a2ui/src/index.ts`: `Place.token`; `upload` sends it as a bearer token, else cookies.
- `examples/common/identity.rs`: the browser keeps the answered token and sends it.
- Tests: `tests/messaging_identity_test.rs` (no cookie; a member's cookie left alone; a reload with the token; a token expired 364 days ago is the same guest and can say, 366 days or another secret a new guest); `ui/sdk/test/messaging.test.ts` (stream and sends with the token); `ui/a2ui/test/chat.test.ts` (the newest token is sent back; stream and sends with it); `ui/a2ui/test/attachment.test.ts` (upload with the token).

### Entities as a2ui components (11.14, #368)

```rust
let catalog = Catalog::basic()                                          // trika
    .with_component("Client", Schema::component::<Client>().into())
    .with_component("Contact", Schema::component::<Client>().only(&["first_name", "last_name", "email", "mobile_phone"]).into())
    .with_component("ClientRecord", Schema::of::<Client>().without(&["tenant_id", "deleted_at"]).into());   // keeps `id`
```

- `src/messaging/surface.rs`: `Schema::component::<T: ToSchema>()` is `Schema::of::<T>()` without `tenant_id`, `id` and `deleted_at`, shaped as the basic catalog's components are: each property is the `common_types.json` type of its value (`DynamicString`, `DynamicNumber`, `DynamicBoolean`, `DynamicStringList`, else `DynamicValue`), so it takes a literal, a `@path` binding or a function call; a string's `enum` or `format` constrains the literal branch of `DynamicString`'s own union (`oneOf` of the constrained string, `DataBinding`, `FunctionCall`), where the prompt finds its values; each keeps its description; `weight` is added as the basic catalog writes it. `required` is the type's. `From<Schema> for Value`. `only` and `without` also drop the names they leave out from `required`. A reference's own `description` (utoipa writes a field's doc comment beside its `$ref`) is kept over its target's, and a merged `allOf` (a flattened struct) is described as itself, not as its parts.
- `src/billing/mod.rs`: `ToSchema` on `Subscription`, `SubscriptionItem`, `Plan`, `PlanPrice`, `AddOn`, `SubscriptionStatus`, `BillingInterval`, `AddOnType`, a doc comment on each entity and each field; `JsonText` fields are described as the JSON they hold (`Vec<String>`, a map, an object). `src/booking/client.rs`: `Client`'s doc comment.
- Tests: `tests/messaging_surface_test.rs` (15): the default fields left out and the rest kept in order, then `weight`; read-only fields and `attributes` kept; `without` and `only`; keeping a default-dropped field from `Schema::of`; a field left out is no longer required; each property's dynamic type; a format and an enum on the literal branch; `weight`; the component described as its entity; each billing entity and every property described, its enums as enums.
- Checked against trika (local `f79833a`, `a2ui-express` 0.4.3): a catalog of the basic one plus `Client`, `Subscription`, `SubscriptionItem`, `Plan`, `PlanPrice` and `AddOn` loads in the crate; the prompt lists each component with its description, every data property bindable (only `weight` static, as in the basic catalog), its enums and descriptions; a surface with literal and `@path` properties passes `catalog.check`. A live agent (`Format::a2ui`, `catalog.guard()`, compact prompt) drew a `Column` of `Client` and `Subscription`, every property bound to its data model, in one call that compiled.

### Chat surfaces (#385)

megh carries messages between two parties, a person or a program, and reads none of their data. `<megh-chat>` draws the other side's a2ui and passes back what the user did.

**Rules.**
1. A surface is the sender's a2ui, sent and drawn unchanged: never renamed, wrapped or edited.
2. The avatar, time and read mark are fields of the message, drawn around the surface. The read mark is an emoji character, as a reaction is.
3. The open surface is the other side's newest surface in the thread. A tap or any message the user sends closes it, and so does a newer message that is not an update of it; an update (`updateComponents`, `updateDataModel`) leaves it open. A reaction, typing or another signal closes nothing.
4. A closed surface stays on screen with its values. Its inputs and postback buttons cannot be used; a button without a postback (`openUrl`) stays usable.
5. A surface is non-blocking unless its `createSurface.metadata.extensions.megh_blocking` is `true`, which any sender, a model included, writes. While a blocking surface with a postback button is open, the typing box is off.
6. A tap shows in the thread as the user's message: its `userMessage`, else the action's name.
7. When the sender set `sendDataModel`, every message the user sends while that surface is open carries its data as `metadata.a2uiRendererDataModel`. Only the open surface is sent. A closed form shows the values it was sent with, after a reload too.
8. A surface the chat cannot draw, an unknown component included, is answered with a2ui's `error` message, from the library's own validation, once: none is sent for a surface whose error is already in the thread, after a reload too.
9. A host page may add its own catalogs.

**Wire.**
```json
{"id": "…", "from": {}, "to": {}, "avatar": {"image": "…"}, "time": "Tue 10:15", "mark": "✓",
 "reply_to": null, "reactions": [], "body": [], "metadata": {}}
{"kind": "event", "signal": {"read": "…"}, "mark": "✓✓"}
```

**Interfaces.**
```rust
impl Surface { pub fn blocking(self) -> Self; }          // builder surfaces; a model writes the extension itself
pub struct ReadMark { pub sent: String, pub read: String }
pub struct Message { /* … */ pub avatar: Option<Value>, pub time: Option<String>, pub mark: Option<String>, pub metadata: Value }
pub struct Notice { /* … */ pub mark: Option<String> }   // replaces `updates`; `Icon` is removed
```
```ts
chat.send(body, replyTo?, metadata?)                     // ui/sdk Chat; POST …/messages takes {body, reply_to?, metadata?}
class ChatElement { catalogs: Catalog<ComponentApi>[] }  // property, not an attribute
```

**Calling code.**
```rust
messaging.send(Surface::times("Pick a time", &slots).blocking(), agent, client).await?;
```

**Stored.** `messages` gains `avatar`, `time`, `mark`, `mark_read` and `metadata` in `0001_initial.sql`; an existing database is altered by hand.

**Look.** `<megh-chat>` adds one default stylesheet to the page it is in (`<style data-megh-chat>`, once, however many chats). Every rule is under `:where()`, so any rule of the host's wins.
- The client's messages (the person using the chat) are bubbles on the right, the other side's on the left; the time and read mark sit under the message; the typing box is a rounded bar.
- A closed surface's `a2ui-surface` carries `data-closed`; the open one does not. Under it the `--a2ui-*` variables make each field's value read as plain text.
- Only what is off is muted: an `inert` button or attachment field draws itself at half opacity (`:host([inert])`); a link button looks as it did (#390).
- A message's reaction picker and Reply are hidden until the pointer is over it or it has focus; each message is focusable (`tabindex="0"`), so a tap shows them (#390).
- While the typing box is off (rule 5), its placeholder is "Choose an option above".

```ts
<a2ui-surface data-closed .surface=${surface}></a2ui-surface>   // closed; a host styles megh-chat a2ui-surface[data-closed]
```

**Freezing.** The renderer has no read-only mode, so the chat derives the basic catalog (`Catalog.derive`, same id): each input and Button sets `inert` on itself once its surface is closed. Checked in the built-in browser: a frozen button sends nothing, a frozen field takes no focus, an `openUrl` button still opens.

**Web chat source.** `ui/a2ui` is written afresh; typing, thinking, reactions, reply, the read mark, attachments, custom events, `moved` and the guest token keep working.

**Tests.** Each rule has a test that fails first: Rust tests for the builder, the message fields, storage and history; `ui/a2ui` tests on the real a2ui library; then a live run in a real browser with screenshots.

**Work.**
- [x] Rules 1 and 2: surfaces unchanged, avatar, time and mark on the message (issue #385)
- [x] Rules 3 to 5: one open surface, freezing, blocking (issues #385, #380)
- [x] Rules 6 and 7: the tap in the thread, data with the message (issue #385)
- [x] Rules 8 and 9: errors back to the sender, host catalogs (issue #385)
- [x] The default look: bubbles, a frozen look for closed surfaces, the blocked box's placeholder (issue #385)
- [x] Muting only what is off; the reaction row on hover or focus (issue #390)
- [x] A reply to the greeting, and a refused send keeps the typed text (issue #392)
- [ ] Entity components (#381)
- [ ] One form of editable and fixed fields (#370)

## Decided, not built

Only the unmarked items under Work.

## Open

- A guest token keeps working until it expires (the token lifetime): a widget that misses `Moved` (offline at that moment) and sends before its next renewal stores that message under the guest. The client routes do not check that `sub` is a live client, so a member token there is taken as a client.
- `on` subscribes in a spawned task, so a message sent in the same instant as `on` is called may not be heard live (it is in history).
- The browser's offline queue is in memory: a page reload while offline loses it.
- A host page's own catalog decides for itself whether its inputs stay usable after their surface closes: the chat freezes the basic catalog and `Attachment` only.
- The event stream marks no end of history, so an `error` waits for 500 ms without a message; a history delivery stalled longer than that can send it twice.
- Messages posted from the browser carry no avatar, time or mark: the route's `Messaging` has none configured.
- `<megh-chat>` takes its client from the guest route (cases A and B); case C's bearer token is not carried by the element.
- A visitor who comes back over a year after its token expired, or whose website storage was cleared, is a new guest, the earlier unanswered greeting lost (nothing was stored).
- a2ui's `ChoicePicker` binds a list: a picked value arrives in the context as `["…"]`.
