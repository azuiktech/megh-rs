# TPD — Model tools

PRD feature 13. Issues #349, #352, #364, #366.

## Scope

Decided by the user (2026-12-09, 2026-12-10):

- megh does not serve MCP. An app binds `megh::model::router()` beside, or instead of, the plain routes; the caller (trika, agentivity) registers it as any REST API, and may rename its tools.
- A tool is a projection, after [Writing effective tools for AI agents](https://www.anthropic.com/engineering/writing-tools-for-agents): one request mapped onto one or more existing operations (megh's own handlers), and its answer mapped from theirs. A tool is those few lines; no new SQL, schema or lookup machinery.
- No id in or out: an update by id is unstable, and a small model invents the id it read. Things are named as a person names them; a lookup is itself an operation, a list with a filter. None found is a 404, several a 409 listing them; nothing changes.
- Tool names are the function names, with no prefix.
- Who a client is, is each tenant's preference, kept in the model layer and never a database constraint: one or more field sets, such as `(first name, phone)` or `(first name, email)`, or `(first name, last name, date of birth)`; inside a set every field must match, the sets are tried in order.
- A draft invoice has a number too, from its own sequence (`D-2026-0001`), so a tool can name it; the gapless invoice number is still given when it is sent.
- A stock count changes by paying an invoice for the product, as it does now; no tool of its own.
- A trade (RFQ, quote, order, invoice) is made and changed by tools too (2026-12-10): `create_trade`, `change_trade_lines`; `update_invoice` and `search_invoices` are renamed `update_trade` and `search_trades`, the first with `revise`, the second filtered by stage and reference. A line is named by its position. A stage moves by `accept`, then `send`.

## Built

- `src/model/mod.rs`: `router()`; `ClientKey`, matched by the tenant's client identity as an AIP-160 filter on the clients list (a phone matches any of the client's phones); `one()`: none is a 404, several a 409 listing them.
- `src/model/booking.rs`: `find_open_times`, `book_appointment`, `reschedule_appointment`, `update_appointment`, `search_appointments`; open times follow the `slots:search` pages.
- `src/model/clients.rs`: `find_client`, `save_client` (a new client's `name` is its first and last name).
- `src/model/billing.rs`: `search_catalog`, `record_payment` (dated today; takes `trade`, answers `TradeSummary`).
- `src/model/trades.rs`: `create_trade`, `change_trade_lines`, `update_trade`, `search_trades`; `TradeSummary`, `TradeLineSummary`. A draft's line totals are worked out when it is sent, as for any trade.
- `src/tenant/model.rs`: `ClientField`, `ClientIdentity`, `set_client_identity`, `client_identity`; column `tenants.client_identity`.
- `src/billing/ids.rs`, `src/billing/trade.rs`: `Numbered::Draft`, `Formats::draft`, `Formats::with_drafts`, `ids::drafts()`; column `draft_number` on `billing_trades` (unique per tenant) and its history; a PUT keeps it, a PATCH of it is refused; the counters' `document` may be `draft`.
- The handlers the tools call are `pub(crate)`: clients list, create, patch; services and products list; `:stock`; `slots:search`; reservations hold; appointments list, create, patch, delete and their verbs; trades list, get and their verbs; payments create.
- Also `pub(crate)` for the trade tools: trades create, tradeLines list, create, patch, delete, products get.
- Tests: `tests/model_tools_test.rs`, on PostgreSQL and SQLite.

### How the caller reads

```rust
let (tools, spec) = megh::model::router().split_for_parts();            // opt-in; spec names no tenant
let app = Router::new()
    .nest("/api/v1/tenants/{tenant_id}", tools)
    .route("/api/v1/model/openapi.json", get(move || ready(Json(spec.clone()))));
```

A tool is `POST /tools/{name}` with a JSON body. The tenant is in the mount, whose value axum hands to the tools ([Captures from outer routes](https://docs.rs/axum/latest/axum/struct.Router.html#captures-from-outer-routes)): a caller that makes tools of the document asks the model for no tenant, and its base URL is one tenant's. The authorizer refuses a tenant that is not the caller's (403), and a `tenant_id` in the body or the query is never read (`Input`, `src/auth/rest.rs`): tools mounted without a tenant answer 400.

A tool reads as its chain of operations:

```rust
/// reschedule_appointment → clients list → appointments list → slots:search → appointments patch
async fn reschedule_appointment(State(ctx): State<AppContext>, Input(r): Input<Reschedule>) -> ApiResult<Json<Booked>> {
    let client = one(client::list(State(ctx.clone()), Input(clients(r.tenant_id, &r.client))).await?)?;
    let current = one(appointment::list(State(ctx.clone()), Input(at(r.tenant_id, client.id, r.starts_at))).await?)?;
    let slot = first(availability::search(State(ctx.clone()), Input(window(&current, r.from, r.to))).await?)?;
    appointment::patch(State(ctx), Input(moved(&current, &slot))).await.map(Booked::from).map(Json)
}
```

### Interfaces

`src/model/mod.rs`:

```rust
pub fn router() -> OpenApiRouter<AppContext>;
/// A client named by its fields; the list filter is the first field set of the tenant's client identity the key gives.
pub struct ClientKey { pub first_name: Option<String>, pub last_name: Option<String>, pub email: Option<String>, pub phone: Option<String>, pub birth_date: Option<NaiveDate> }
fn one<T>(page: Page<T>) -> ApiResult<T>;          // none: 404; several: 409 listing them
```

| Tool | Takes | Operations | Answers |
|---|---|---|---|
| `find_open_times` | `service`, `from`, `to` | services list, slots:search | `[{starts_at, ends_at}]`, up to 10 |
| `book_appointment` | `client`, `service`, `from`, `to`, `payment_method` | clients list, services list, slots:search, reservations hold, appointments create | `Booked {starts_at, ends_at, status, attributes}` |
| `reschedule_appointment` | `client`, `starts_at`, `from`, `to` | clients list, appointments list, slots:search, appointments patch | `Booked` |
| `update_appointment` | `client`, `starts_at`, `status`: confirmed, completed, cancelled | clients list, appointments list, `:confirm` / `:complete` / delete | `Booked` |
| `search_appointments` | `client`, `from?`, `to?` | clients list, appointments list | `[Booked]` |
| `find_client` | `text?`: each word found, in any case, in the first or last name, the email or a phone | clients list | `[{first_name, last_name, email, phone, attributes}]` |
| `save_client` | `client`, `changes` | clients list, clients patch, or clients create when none | `{first_name, last_name, email, phone, attributes}` |
| `search_catalog` | `page_token?`; `kind?`: product, service; `text?`: each word found, in any case, in the name, SKU (products) or description, as `(name = "*word*" OR …) AND …` | products list, products `:stock`, services list | `{items, next_page_token}`, the items `CatalogEntry {kind, name, price, sku?, on_hand?, duration?, description, attributes}`: products, then services; a service's duration is its steps together, such as `45m` |
| `record_payment` | `trade` (its number or draft number), `amount`, `method` | trades list, payments create, trades get | `TradeSummary` |

The tenant's client identity (`src/tenant/model.rs`, a `client_identity` JSON column on `tenants`; none set is the default):

```rust
pub enum ClientField { FirstName, LastName, Email, Phone, BirthDate }
pub struct ClientIdentity(pub Vec<Vec<ClientField>>);   // default [[FirstName, Phone], [FirstName, Email]]
pub async fn set_client_identity(db: &Db, tenant_id: Uuid, identity: &ClientIdentity) -> Result<(), sqlx::Error>;
```

Draft numbers (`src/billing/ids.rs`, `src/billing/trade.rs`, a `draft_number` column on `billing_trades`): an invoice gets one when it is created, `D-{year}-{0001}` unless the app's `Formats::with_drafts` says otherwise, and keeps it. A tool's `invoice` is its number or its draft number.

`search_catalog` is paged ([AIP-158](https://google.aip.dev/158)), so a whole catalogue can be read: 20 entries in all on a page, a size the caller does not choose, as each product takes a stock lookup. `next_page_token` is the kind and key of the page's last row, null on the last page, and is given back with the same `kind` and `text`; one megh did not give is a 400.

```js
search_catalog({ text: "oil" })                      // { items: [...], next_page_token: "..." }
search_catalog({ text: "oil", page_token: "..." })   // { items: [...], next_page_token: null }
```

Times in the request's offset; money as `"120.00 USD"`; empty values left out.

### Trade tools

Trade tools (issue #352). The other party is a client, named by its `ClientKey` (a supplier is a client with the role `supplier`); a tenant is never looked up by its name (2026-12-10).

| Tool | Takes | Operations | Answers |
|---|---|---|---|
| `create_trade` | `stage`: rfq, quote, order, invoice; `buyer` or `seller`: `ClientKey`, the tenant the other side; `reference?`, `date`, `due_date`, `currency`; `lines`: `[{sku?, description?, quantity, unit_price?}]` | clients list, products list (each SKU), trades create, tradeLines create (each line, at positions 1, 2, …) | `TradeSummary` |
| `change_trade_lines` | `trade` (its number or draft number); `set?`: `[{position, description?, quantity?, unit_price?}]`, `add?`: as `create_trade`'s lines, `remove?`: `[position]` | trades list, tradeLines list, tradeLines patch, create, delete | `TradeSummary` |
| `update_trade` (was `update_invoice`) | `trade`, `action`: send, revise, accept, decline, void | trades list, the verb | `TradeSummary` |
| `search_trades` (was `search_invoices`) | `status?`, `stage?`, `reference?`, `number?` (its number or draft number) | trades list | `[TradeSummary]` |

A line with a SKU takes the product's name as its description when none is given; a line's price is only what is given (an RFQ has none). Amounts are decimal strings in the trade's currency (`"80.00"`). `record_payment` takes `trade` too and answers `TradeSummary`.

```rust
/// What a trade tool answers, with its stage, reference and lines.
pub struct TradeSummary { number, draft_number, stage, status, sent_by: Option<Side>, reference, date, due_date, total, balance_due, lines: Vec<TradeLineSummary>, attributes }
pub struct TradeLineSummary { position: i32, sku: Option<String>, description: String, quantity: String, unit_price: Option<String>, total: String }
```

## Decided, not built

Nothing.

## Open

Nothing.
