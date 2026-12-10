# TPD — Model-friendly APIs

PRD feature 13. Issue #349.

## Scope

Decided by the user (2026-12-09):

- An agent reaches megh's REST API as MCP tools, one per operation. That is not model friendly: a task takes several calls, every response carries fields a model does not need, and a list takes AIP-160 filters a model rarely needs.
- **megh does not serve MCP.** It exposes facilities. The app that starts the server chooses what to bind: the plain REST routes, megh's model routes, or its own. If the app binds nothing, megh hosts no model route. megh's model routes are one built-in projection; a caller of the library is free to write its own.
- **The translation stays on the caller's side.** The caller (trika, agentivity) registers whichever endpoints it wants, as any REST API, and is not changed.
- **Every model route has its own request and response types**, documented by utoipa, and delegates to the existing handlers. The schema is generated from the type the route sends, so payload and schema match by construction; a change to a handler or a field fails to compile. No hand-kept description (Arazzo was rejected), no rewriting of JSON, no hidden-field marks.
- **Tasks** combine several operations into one route. **Views** are one operation with a model-shaped request and response: a limited set of CRUD operations, with plain parameters instead of AIP-160 filters.
- `Arc` is allowed where a library's signature asks for it.

## Built

- `src/model/mod.rs`: `router()`, the routes below; `Grants` documents their grants and leaves each operation id as its handler's name. `money()` writes an amount as `"50.00 USD"`.
- `src/model/booking.rs`: the tasks `book_appointment` and `reschedule_appointment`: search one slot a page following `next_page_token`, hold, book; or get, search, move. No slot is a 409.
- `src/model/appointment.rs`: `get_appointment`, `cancel_appointment`, `list_appointments` (the AIP-160 filter built from `client_id`, `from` ≤ `starts_at`, `starts_at` < `to`).
- `src/model/catalog.rs`: `list_services` (every page), `find_client` (`email`, or any phone, equal).
- `src/model/billing.rs`: `get_invoice`.
- `src/auth/openapi.rs`: `Grants` (grants only) beside `Granted` (grants and the `{tag}_{handler}` id, used by the plain routers, unchanged).
- Delegated to, now `pub(crate)`: `availability::search`, `reservation::hold`, `appointment::{create, get, patch, delete, list}`, `service::list`, `client::list`, `invoice::get`; `rest::MAX_PAGE_SIZE`.
- Tests: `tests/model_apis_test.rs`, on PostgreSQL and SQLite.

### How the caller reads

```rust
let (plain, _) = OpenApiRouter::new().merge(megh::booking::router()).merge(megh::billing::router()).split_for_parts();
let (model, model_spec) = megh::model::router().split_for_parts();       // opt-in
let app = Router::new()
    .nest("/api/v1", plain)
    .nest("/api/v1/model", model)
    .route("/api/v1/model/openapi.json", get(move || ready(Json(model_spec.clone()))))
    .with_state(AppContext { pool });
```

The model routes have the plain routes' paths, so the authorizer asks the same grants (`appointments:read:{id}` for `GET …/appointments/{id}`); a task asks its own (`book_appointment:create`).

An agent registers it with trika as it is:

```rust
registry.register(McpConfig! { name: "ledger".into(), url: format!("{base}/api/v1/model"), spec_url: Some(format!("{base}/api/v1/model/openapi.json")), auth });
```

Each tool is named as its function: a model route's operation id is its handler's name, without the `{tag}_` prefix the plain routers add. Nobody binds both the plain and the model routes as tools, so the names need not be unique across them.

```text
book_appointment  reschedule_appointment  get_appointment  list_appointments
cancel_appointment  list_services  find_client  get_invoice
```

### Interfaces

`src/model/mod.rs`:

```rust
/// megh's built-in model routes, each tagged by its resource. Bound only by an app that merges them.
pub fn router() -> OpenApiRouter<AppContext>;
```



Tasks: `POST /tenants/{tenant_id}/tasks/book_appointment` and `…/tasks/reschedule_appointment`.

```rust
pub struct BookAppointment { pub tenant_id: Uuid, pub client_id: Uuid, pub service_id: Uuid, pub from: DateTime<FixedOffset>, pub to: DateTime<FixedOffset>, pub providers: Vec<Fields>, pub payment: Payment }
pub struct RescheduleAppointment { pub tenant_id: Uuid, pub appointment_id: Uuid, pub from: DateTime<FixedOffset>, pub to: DateTime<FixedOffset> }
pub struct Booked { pub appointment_id: Uuid, pub starts_at: DateTime<FixedOffset>, pub ends_at: DateTime<FixedOffset>, pub resource_id: Uuid, pub provider_ids: Vec<Uuid> }
```

Views. `tenant_id` and `id` come from the path. An absent value or empty text is not sent (`skip_serializing_if`); a list is always sent. Money is a decimal string with its currency, `"50.00 USD"`.

```rust
/// GET    /tenants/{tenant_id}/appointments/{id}   get_appointment    -> AppointmentView   (appointment::get)
/// DELETE /tenants/{tenant_id}/appointments/{id}   cancel_appointment -> AppointmentView   (appointment::delete)
pub struct AppointmentView {
    pub id: Uuid,
    pub client_id: Uuid,
    pub service_id: Uuid,
    pub resource_id: Uuid,
    pub provider_ids: Vec<Uuid>,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub status: Status,
    pub note: String,
}

/// GET /tenants/{tenant_id}/appointments?client_id=&from=&to=&page_token=   list_appointments -> Appointments
/// (appointment::list, the AIP-160 filter built from the parameters given)
pub struct ListAppointments { pub tenant_id: Uuid, pub client_id: Option<Uuid>, pub from: Option<DateTime<FixedOffset>>, pub to: Option<DateTime<FixedOffset>>, pub page_token: Option<String> }
pub struct Appointments { pub appointments: Vec<AppointmentView>, pub next_page_token: Option<String> }

/// GET /tenants/{tenant_id}/services   list_services -> Vec<ServiceView>   (service::list, every page)
pub struct ServiceView { pub id: Uuid, pub name: String, pub description: String, pub price: String }

/// GET /tenants/{tenant_id}/clients?email=&phone=   find_client -> Vec<ClientView>   (client::list, email or any phone equal)
pub struct FindClient { pub tenant_id: Uuid, pub email: Option<String>, pub phone: Option<String> }
pub struct ClientView { pub id: Uuid, pub name: String, pub email: Option<String>, pub phone: Option<String> }   // phone: mobile, else work, else home

/// GET /tenants/{tenant_id}/invoices/{id}   get_invoice -> InvoiceView   (invoice::get)
pub struct InvoiceView { pub id: Uuid, pub number: Option<String>, pub status: InvoiceStatus, pub date: NaiveDate, pub due_date: NaiveDate, pub total: String, pub amount_paid: String, pub balance_due: String }
```


## Decided, not built

Nothing.

## Open

Nothing.
