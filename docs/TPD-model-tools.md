# TPD — Model tools

PRD feature 13. Issue #349.

## Scope

Decided by the user (2026-12-09, 2026-12-10):

- megh does not serve MCP. An app binds `megh::model::router()` beside, or instead of, the plain routes; the caller (trika, agentivity) registers it as any REST API, and may rename its tools.
- A tool is a projection, after [Writing effective tools for AI agents](https://www.anthropic.com/engineering/writing-tools-for-agents): one request mapped onto one or more existing operations (megh's own handlers), and its answer mapped from theirs. A tool is those few lines; no new SQL, schema or lookup machinery.
- No id in or out: an update by id is unstable, and a small model invents the id it read. Things are named as a person names them; a lookup is itself an operation, a list with a filter. None found is a 404, several a 409 listing them; nothing changes.
- Tool names are the function names, with no prefix.
- Who a client is, is each tenant's preference, kept in the model layer and never a database constraint: one or more field sets, such as `(first name, phone)` or `(first name, email)`, or `(first name, last name, date of birth)`; inside a set every field must match, the sets are tried in order.
- A draft invoice has a number too, from its own sequence (`D-2026-0001`), so a tool can name it; the gapless invoice number is still given when it is sent.
- A stock count changes by paying an invoice for the product, as it does now; no tool of its own.

## Built

- `src/model/mod.rs`: `router()`; `ClientKey`, matched by the tenant's client identity as an AIP-160 filter on the clients list (a phone matches any of the client's phones); `one()`: none is a 404, several a 409 listing them.
- `src/model/booking.rs`: `find_open_times`, `book_appointment`, `reschedule_appointment`, `update_appointment`, `search_appointments`; open times follow the `slots:search` pages.
- `src/model/clients.rs`: `find_client`, `save_client` (a new client's `name` is its first and last name).
- `src/model/billing.rs`: `search_products`, `search_invoices`, `record_payment` (dated today), `update_invoice`.
- `src/tenant/model.rs`: `ClientField`, `ClientIdentity`, `set_client_identity`, `client_identity`; column `tenants.client_identity`.
- `src/billing/ids.rs`, `src/billing/invoice.rs`: `Numbered::Draft`, `Formats::draft`, `Formats::with_drafts`, `ids::drafts()`; column `draft_number` on `billing_invoices` (unique per tenant) and its history; a PUT keeps it, a PATCH of it is refused; the counters' `document` may be `draft`.
- The handlers the tools call are `pub(crate)`: clients list, create, patch; services and products list; `:stock`; `slots:search`; reservations hold; appointments list, create, patch, delete and their verbs; invoices list, get and their verbs; payments create.
- Tests: `tests/model_tools_test.rs`, on PostgreSQL and SQLite.

### How the caller reads

```rust
let (model, spec) = megh::model::router().split_for_parts();            // opt-in
let app = Router::new()
    .nest("/api/v1/model", model)
    .route("/api/v1/model/openapi.json", get(move || ready(Json(spec.clone()))));
```

A tool is `POST /tenants/{tenant_id}/tools/{name}` with a JSON body, and reads as its chain of operations:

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
| `book_appointment` | `client`, `service`, `from`, `to`, `payment_method` | clients list, services list, slots:search, reservations hold, appointments create | `Booked {starts_at, ends_at, status}` |
| `reschedule_appointment` | `client`, `starts_at`, `from`, `to` | clients list, appointments list, slots:search, appointments patch | `Booked` |
| `update_appointment` | `client`, `starts_at`, `status`: confirmed, completed, cancelled | clients list, appointments list, `:confirm` / `:complete` / delete | `Booked` |
| `search_appointments` | `client`, `from?`, `to?` | clients list, appointments list | `[Booked]` |
| `find_client` | `client` | clients list | `[{first_name, last_name, email, phone}]` |
| `save_client` | `client`, `changes` | clients list, clients patch, or clients create when none | `{first_name, last_name, email, phone}` |
| `search_products` | `sku?`, `name?` | products list, products `:stock` | `[{sku, name, price, on_hand}]` |
| `search_invoices` | `status?` | invoices list | `[{number, draft_number, status, date, due_date, total, balance_due}]` |
| `record_payment` | `invoice` (its number or draft number), `amount`, `method` | invoices list, payments create, invoices get | the invoice as `search_invoices` answers it |
| `update_invoice` | `invoice` (its number or draft number), `action`: send, accept, decline, void | invoices list, `:send` / `:accept` / `:decline` / `:void` | the same |

The tenant's client identity (`src/tenant/model.rs`, a `client_identity` JSON column on `tenants`; none set is the default):

```rust
pub enum ClientField { FirstName, LastName, Email, Phone, BirthDate }
pub struct ClientIdentity(pub Vec<Vec<ClientField>>);   // default [[FirstName, Phone], [FirstName, Email]]
pub async fn set_client_identity(db: &Db, tenant_id: Uuid, identity: &ClientIdentity) -> Result<(), sqlx::Error>;
```

Draft numbers (`src/billing/ids.rs`, `src/billing/invoice.rs`, a `draft_number` column on `billing_invoices`): an invoice gets one when it is created, `D-{year}-{0001}` unless the app's `Formats::with_drafts` says otherwise, and keeps it. A tool's `invoice` is its number or its draft number.

Times in the request's offset; money as `"120.00 USD"`; empty values left out.

## Decided, not built

Nothing.

## Open

Nothing.
