# TPD — Billing

**Status:** B1 (money and entities) and B2 (`Subscriptions` lifecycle) shipped. Ports megh-go's plans, prices, add-ons and subscriptions; megh-go has no price calculation, invoicing or payment-provider calls, so neither does this.
**Modules:** `src/billing/mod.rs`, `src/billing/subscriptions.rs`, `src/money.rs`, `migrations/{postgres,sqlite}/0001_initial.sql` (the tables).
**Related:** `TPD-tenants.md` (a subscription belongs to a tenant).

## 1. Delivery

| # | Feature | Status | PR / issue |
|---|---|---|---|
| B1 | `megh::money` and the billing row types with `Money` accessors | `[x]` | #47 / #45 |
| B2 | `Subscriptions`: plans, prices, add-ons, subscribe, change seats, cancel, add-on attach and detach | `[x]` | #48 / #46 |
| B3 to B5e | A first, larger document model (vendors, orders, credit notes, applications, payment terms, series): types, migration 0017 and CRUD routes, with the shared OpenAPI modifiers in `megh::auth::openapi`. Cut to the simple model of section 6 in S1; the history is in `CHANGELOG.md` | `[x]` | #172 to #184 |
| S1 | Simplify: tax, invoice, invoice line, payment only; migration `0018_billing_simplified.sql` replaces 0017 (the old shape is dropped once when found); helpers use `T::TABLE_NAME`; routes and tests rewritten | `[x]` | #186 / #185 |
| S2 | Numbering (`billing::ids`): the `Ids` trait (`scope`, `id`) the app implements, `Numbering::new(prefix, separator, Middle, padding)` as the ready-made format (`Middle` none, year, year and month, date; a longer format than a `Name` is refused), `issue(connection, org, Numbered, date, &ids)`; table `billing_counters` (migration `0019_billing_counters.sql`), one row per org, kind (`invoice`, `payment`) and scope, taken with one `INSERT … ON CONFLICT DO UPDATE … RETURNING` in the caller's transaction, so numbers are never skipped or repeated | `[x]` | #188 / #187 |
| S3 | `POST …/trades/{id}:open` and `:void` (`billing::lifecycle`, like booking's appointment verbs): `:open` needs a line (409), live taxes of the org on the lines (400), takes the number from the app's invoice `Ids` (the scope is the invoice date), stores each line's `sub_total` and `total` and the invoice's `sub_total`, `tax_total`, `total`, `amount_paid = 0`, `balance_due = total`, keeps `bill_to` as drafted (the customer org has no address yet), in one transaction; `:void` only an open invoice with `amount_paid = 0` (409 otherwise), keeping its number. `billing::totals`: a line's base (quantity times price less the discount), its tax (the sum of its tax percents, on the rounded base) and total are each rounded to the currency's minor unit, half up (`Money::round`); the invoice is the sum of its lines. The app gives the router `Formats` (invoice and payment `Ids`) as an axum `Extension` | `[x]` | #190 / #189 |
| S4 | Payments keep the invoice balance (`billing::balance`: `record`, `replace`, `patch`, `remove`, each one transaction that locks the invoice first and refreshes it): `amount_paid` is the sum of `amount` less `refunded` over the processing and succeeded payments, `balance_due` is the total less that; a payment for an invoice that is not open is a 409, one that pays more than is owed a 409 (nothing recorded, no number used); the payment's number comes from the app's payment `Ids` (`Formats`, scope: the payment date) when it is recorded and is never changed (a body that sets `number` is a 400); a PUT or PATCH may not move the payment to another invoice; a refund is a PATCH of `refunded`; changing or deleting a payment of an invoice that is not open is a 409 | `[~]` | #192 / #191 |
| S5 | `parent_id` on `organizations`; a customer org must have the seller as its parent; creating a `Client` creates its org | `[ ]` | — |
| S6 | Products sold with services (section 7): `Client.role` (#228); products, the price ledger and stock, invoice `kind`, party and PO fields, stock changes on payment, appointment products (#229) | `[~]` | #228, #229 / #227 |
| S7 | Trades from RFQ to receipt (section 8): one `Trade` with a `stage` (`rfq`, `quote`, `order`, `invoice`, `receipt`), `buyer_*` and `seller_*` replacing `kind` and the party, `sent_by`, statuses `draft`, `sent`, `declined`, `expired`, `void`; verbs `:send` (`:open` kept as another name), `:revise`, `:accept`, `:decline`, `:void`; one number from the first send; unpriced lines on an RFQ; a paid invoice is a receipt; every state of a trade and its lines kept in read-only history tables (`billing_trade_history`, `billing_trade_line_history`) with `GET` list and get routes. A tenant party making its own moves is not done yet | `[~]` | — |
| S8 | The prefix of a trade's number (section 9): the business, the counterparty or the app's own function; one number for the trade's life | `[x]` | #363 / #362 |

## 2. Money (`megh::money`)

The price columns are `BIGINT` millionths of a unit of the row's `currency` (`VARCHAR(3)`), as in megh-go: `20000000` with `USD` is $20.00. The scale is one constant; Rust code uses `rusty-money` 0.5 (`Money`, `iso`, decimal amounts, ISO 4217 currencies).

```rust
pub const MICROS_PER_UNIT: i64 = 1_000_000;
pub fn from_micros(micros: i64, currency: &str) -> Result<Money<'static, iso::Currency>, MoneyError>;   // InvalidCurrency for an unknown code
pub fn to_micros(money: &Money<iso::Currency>) -> Result<i64, MoneyError>;                              // Overflow, or PrecisionLoss beyond 6 decimals; never rounds
pub use rusty_money::{iso, Money, MoneyError};
```

Kept as `BIGINT` rather than `NUMERIC` so rows are portable with megh-go and exact on any database (SQLite has no exact decimal type).

## 3. Entities (`megh::billing`)

Plain row types, one per table, with `#[entity]` (`crud::create`, `crud::upsert`, `crud::replace`; 2026-11-19, replacing `#[derive(Table)]` and `TableEntity`) and no relations. Nullable columns are `Option`; JSON kept in text columns is `JsonText<T>` (`megh::JsonText`), where NULL and `null` read as the default. Verified against a real megh-go database (1 plan, 1 price, 81 subscriptions).

```rust
pub enum SubscriptionStatus { Trialing, Active, PastDue, Canceled, Expired }   // text column
pub enum BillingInterval { Monthly, Yearly }
pub enum AddOnType { Recurring, OneTime }                                       // column `type`, field `kind`

pub struct Plan { id, sku, name, description, features: JsonText<Vec<String>>, limits: JsonText<BTreeMap<String, i64>>, metadata, active, created_at }
pub struct PlanPrice { id, plan_id, sku, interval, currency, base_price: i64, per_seat_price, included_seats, trial_duration, metadata, active }
pub struct AddOn { id, sku, name, description, kind, price: i64, currency, interval, unit, metadata, active }
pub struct PlanAddOn { plan_id, add_on_id }
pub struct Subscription { id, tenant_id, plan_id, price_id, status, seats, current_period_start, current_period_end, trial_ends_at, cancel_at_period_end, external_id, metadata, created_at, updated_at }
pub struct SubscriptionItem { id, subscription_id, add_on_id, quantity, metadata }

impl PlanPrice { pub fn base(&self) -> Result<Money, MoneyError>; pub fn per_seat(&self) -> Result<Money, MoneyError>; pub fn trial(&self) -> Option<Duration> }
impl AddOn { pub fn price(&self) -> Result<Money, MoneyError> }
```

`PlanPrice::trial_duration` is nanoseconds because megh-go stores a Go `time.Duration` (a real row holds `2592000000000000`, 30 days); `trial()` converts it.

## 4. `Subscriptions` (`billing::subscriptions`, feature `postgres`; #48 / #46)

```rust
impl Subscriptions {                       // holds the injected pool, like Tenants
    pub fn new(pool: PgPool) -> Self;
    pub async fn create_plan(&self, plan: &Plan) -> Result<Plan, BillingError>;        // also list_plans, plan(id), plan_by_sku
    pub async fn add_price(&self, price: &PlanPrice) -> Result<PlanPrice, BillingError>;
    pub async fn create_add_on(&self, add_on: &AddOn) -> Result<AddOn, BillingError>;  // also attach_plan_add_on
    pub async fn subscription(&self, tenant_id: Uuid) -> Result<Subscription, BillingError>;
    pub async fn subscribe(&self, tenant_id: Uuid, price_id: Uuid, seats: i64, metadata: Value) -> Result<Subscription, BillingError>;
    pub async fn change_seats(&self, tenant_id: Uuid, seats: i64) -> Result<Subscription, BillingError>;
    pub async fn cancel(&self, tenant_id: Uuid, when: CancelWhen) -> Result<Subscription, BillingError>;   // Now | AtPeriodEnd
    pub async fn attach_add_on(&self, tenant_id: Uuid, add_on_id: Uuid, quantity: i64, metadata: Value) -> Result<Subscription, BillingError>;
    pub async fn detach_add_on(&self, tenant_id: Uuid, add_on_id: Uuid) -> Result<Subscription, BillingError>;
}
pub enum BillingError { NotFound, InvalidSeats, Database(sqlx::Error) }   // #[non_exhaustive]
```

`list_plans` returns the active plans only (`active = true`). megh-go preloads each plan's prices and add-ons and a subscription's add-ons through GORM relations; here every call returns the plain row, and there is no accessor for a subscription's add-ons yet (attach and detach return the `Subscription`).

Behaviour follows megh-go: `subscribe` replaces the organization's subscription (unique per organization), uses the price's included seats as a minimum, starts a trial (`trialing`, `trial_ends_at`) when the price has a trial, and sets the period end one month or one year ahead; seats are at least 1; an add-on quantity below 1 becomes 1 and re-attaching updates it; `cancel(Now)` sets `canceled`, `cancel(AtPeriodEnd)` sets `cancel_at_period_end`. `subscribe` reads and then upserts (megh-go used a transaction), so two simultaneous first subscriptions of one organization end with a unique-index error for one of them. Unlike megh-go, `subscribe` takes no plan id: the price row names its plan.

## 5. Limits

- Postgres only, like the rest of megh-rs (the `Table` derive builds Postgres SQL).
- No price arithmetic beyond `Money`: no amount-due, proration or invoices (megh-go has none).

## 6. Invoices and payments (the simple model)

Fields follow HubSpot's invoice, line item and payment objects (the stored amounts, `bill_to`, the refund kept on the payment); product and inventory come from Odoo and Zoho. Module `megh::billing`: one file per entity with its routes, as booking does (`tax`, `invoice` with `:open` and `:void`, `invoice_line`, `payment`), the router and OpenAPI in `mod.rs`, and `value`, `ids`, `totals`, `lifecycle`, `balance`, `draft`; every entity is `Entity<Uuid, XData>` keyed by `(org_id, id)` like `Client`; `Address`, `Attributes` and `Name` are those of `booking::value`. Tables `billing_taxes`, `billing_trades`, `billing_trade_lines`, `billing_payments` (prefixed so `CREATE TABLE IF NOT EXISTS` cannot meet an application's own `invoices` or `payments`).

- **Values** (`billing::value`): `Micros` (millionths of the invoice's currency), `Currency` (ISO 4217), `Quantity`, `Percent`, `PaymentMethod` (`cash | cheque | card | bank_transfer | other`).
- **`Tax`:** name and a percentage.
- **`Trade`:** the party is set by `party_id` and `party_kind` (section 7); `number` is `None` while a draft; `status` `draft | open | void`; `date`, `due_date`, `currency`, `bill_to` (the customer's address, copied at `:open`), `comments`; `sub_total`, `tax_total`, `total`, `amount_paid`, `balance_due` (stored, as HubSpot does, so overdue and unpaid are plain `WHERE` clauses). Created only as a draft; changed or deleted only while a draft (409 otherwise); `status`, `customer_id` and `number` are not patched (400).
- **`TradeLine`:** a product (no table yet), a service with its appointment, or neither; quantity, unit price, discount percent, tax ids. Locked with its invoice. A line names a product or a service, not both.
- **`Payment`:** one payment pays one open invoice (409 if draft or void; 400 if not the org's); its number is made when it is recorded; `amount > 0`; `refunded` between nothing and `amount`; `method`, `status` `processing | succeeded | failed | void`; `trade_id` is not patched.
- **Numbers:** the app passes an `Ids` function (S2) and the result is stored as a `Name`; a row of `billing_counters` per org, kind of document and scope numbers them, and a new scope (a new year, say) starts at 1.
- **Later:** a fixed-amount discount or tax (usually a voucher applied to a payment); credit notes and vendor credits; orders and purchases (with stock); an org's own address, tax id and base currency for the invoice header; exchange rates; payment terms; recurring invoices for customers. Not now, on purpose.

## 7. Products sold with services (S6, #227)

Products bought and sold alongside the services booking has: the colour used in a hair colour appointment, a tooth in a dental RCT. Not full inventory management: there are no stock moves; payments change the stock. Invoice, bill and PO follow Xero (one invoice with a type; a PO is a payable draft). Decisions: `docs/clarifications.md`, 2026-10-27.

**Booking** (`src/booking`):

```rust
pub role: Option<Name>,                 // on ClientData, as on ProviderData: "patient", "supplier"

#[table(name = "products", keys = ["tenant_id", "id"])]
pub struct ProductData {
    pub tenant_id: Uuid,                // the owner
    pub sku: Name,                      // unique per owner
    pub name: Name,
    pub description: String,
    pub unit: Name,                     // what one of quantity counts: tube, ml, piece
    pub price: Micros,                  // the current price of one unit
    pub currency: Currency,
    pub attributes: Attributes,         // grouping, as for a service
}

pub unit: Name,                         // on ServiceData, "session" unless given
pub price: Micros,                      // on ServiceData, required on create
pub currency: Currency,

#[table(name = "stocks", keys = ["tenant_id", "id"])]
pub struct StockData {
    pub tenant_id: Uuid,                // the tenant holding it; the product may be another tenant's
    pub product_id: Uuid,
    pub on_hand: Quantity,              // read-only; changed only by payments
}

#[table(name = "prices", keys = ["tenant_id", "id"])]
pub struct PriceData {
    pub tenant_id: Uuid,
    pub item_id: Uuid,
    pub item_kind: ItemKind,            // Product | Service
    pub price: Micros,
    pub currency: Currency,
    pub effective_at: DateTime<Utc>,
}

pub products: Vec<Used>,                // on AppointmentData, a JSON column, default []
pub struct Used { pub product_id: Uuid, pub quantity: Quantity }
```

- A product or service holds its current `price` and `unit`. `Price` is the ledger of its prices: a create, and a `PUT` or `PATCH` that changes `price` or `currency`, adds a row effective at that moment, in the same transaction. Nobody writes the ledger directly; rows are never changed or deleted.
- Routes: products CRUD (a repeated SKU of the owner is a 409) and `GET /products/{id}:stock`, the tenant's stock of it; `GET /prices`, `/prices/{id}` and `GET /stocks`, `/stocks/{id}`, read only. A stock row has its own id and one row per tenant and product.
- Services stored before prices cost 0 USD a session, with no ledger row until their price changes.
- Booking an appointment checks each product against the tenant's `on_hand` (409 if too little), with the provider and resource fit. A PATCH of `products` is checked the same way. A booked appointment holds no stock. The app enters its invoice lines at the item's current price.

**Billing** (`src/billing`):

```rust
pub kind: InvoiceKind,                  // on InvoiceData: Receivable | Payable
pub party_id: Uuid,                     // replaces customer_id
pub party_kind: PartyKind,              // Client | Tenant
pub reference: String,                  // the PO number, or the supplier's bill number
pub delivery_date: Option<NaiveDate>,
pub deliver_to: Option<Address>,
```

- The other party is a client (a supplier is a client with a role) or a tenant. A PO is a payable invoice that is still a draft; it has no entity of its own.
- `Payment` is unchanged; it is the receipt, one per invoice in practice. When it becomes `succeeded`, a receivable invoice's product lines leave the invoice tenant's stock (409 if too little) and a payable invoice's enter it. A full refund, `failed`, `void` or a deleted payment undoes that change. The products move once per invoice: while it has a succeeded payment not refunded in full. In the transaction that already locks the invoice and refreshes its balance.

**Schema** (`migrations/{postgres,sqlite}/0001_initial.sql`): tables `products`, `stocks`, `prices`; `clients.role` (nullable); `services.unit`, `price`, `currency` (defaults `session`, 0, `USD`); `appointments.products` (default `[]`); on `billing_trades`, `party_id` (no tenant foreign key, index `billing_trades_party`), `party_kind` (default `tenant`), `kind` (default `receivable`), `reference`, `delivery_date`, `deliver_to`.

## 8. Trades from RFQ to receipt (S7)

One entity, `Trade`, carries a trade from the request for a quotation to the receipt. Its id and number never change; its `stage` moves forward. The main row always holds the current state. Every change to it, the verbs and balance refreshes included, copies the new state into a history table with the same columns, so the negotiation is the trade's history; there is no row per version in the main table and no link between rows. This supersedes `kind`, `party_id` and `party_kind` (sections 6 and 7) and the `open` status.

```rust
pub enum Stage { Rfq, Quote, Order, Invoice, Receipt }            // default Invoice
pub enum Side { Buyer, Seller }
pub enum TradeStatus { Draft, Sent, Declined, Expired, Void }
pub enum PartyKind { Client, Tenant }

pub struct Trade {                         // table billing_trades
    pub tenant_id: Uuid,                   // the owner: the buyer or the seller
    pub id: Uuid,
    pub stage: Stage,
    pub status: TradeStatus,
    pub sent_by: Option<Side>,             // who sent it last; the other side moves next
    pub buyer_id: Uuid, pub buyer_kind: PartyKind,
    pub seller_id: Uuid, pub seller_kind: PartyKind,
    pub number: Option<Name>,              // given on the first send, kept to the receipt
    pub reference: String,                 // the buyer's reference, shared by an RFQ's copies to several suppliers
    // date, due_date, currency, bill_to, comments, delivery_date, deliver_to, the amounts, attributes: as before
}
pub unit_price: Option<Micros>,            // on TradeLine; None only while the trade is an RFQ
```

- **Parties:** exactly one of buyer and seller is `(tenant, tenant_id)`; the other is a client of the tenant or another tenant (400 otherwise). They are set on create and a PUT; a PATCH does not change them, nor `status`, `stage`, `sent_by` or `number`, which only the verbs change.
- **Whose move:** a draft is written by the side that did not send it last (the owner before the first send); a sent trade is answered by the side that did not send it. The owner makes its own side's moves and a client party's, through the app. When the other party is a tenant, its moves are its own: the owner's attempt is a 409, and so is an edit of a draft that tenant is writing. Reading and answering a trade as the other tenant is not done yet.
- **Verbs** (`POST …/trades/{id}:{verb}`, one transaction each, the row locked):

| Verb | On | Effect |
|---|---|---|
| `:send` (or `:open`) | a draft | Needs a line, and a price on every line unless an RFQ (a missing price counts as 0 there); totals fixed, `balance_due = total`; the number taken on the first send; `sent_by` = the mover |
| `:revise` | a sent trade | Back to `draft` for the answering side to change and send back |
| `:accept` | a sent RFQ, quote or order | The next stage as a `draft`, written by the seller (quote, invoice) or the buyer (order). Accepting a quote expires the buyer's other RFQs and quotes with the same non-empty `reference` |
| `:decline` | a sent trade | `declined` |
| `:void` | a sent trade with nothing paid | `void`, keeping the number |

- **Payments** are for a sent trade at the `invoice` or `receipt` stage (409 otherwise). Refreshing the balance sets the stage to `receipt` when a payment leaves nothing due and back to `invoice` when a refund leaves something due. Stock leaves the tenant when it is the seller and enters it when it is the buyer, as before.
- **Several suppliers:** one trade per supplier with the buyer's `reference`; each is numbered and negotiated on its own.
- **History:** `billing_trade_history` and `billing_trade_line_history` have the columns of `billing_trades` and `billing_trade_lines`, without their constraints, plus `history_id` (a UUID v7, so it orders the states in time and carries the timestamp). The key is `(tenant_id, history_id)`. One row is written, in the same transaction, after every create, PUT, PATCH, delete, verb and balance refresh; deleting a trade writes the final state of the trade and of each of its lines. It is a ledger, not the audit trail: there is no create, update or delete route, and database triggers refuse `UPDATE` and `DELETE` on both tables.

```rust
pub struct TradeHistory { pub history_id: Uuid, #[serde(flatten)] pub trade: Trade }
pub struct TradeLineHistory { pub history_id: Uuid, #[serde(flatten)] pub line: TradeLine }
```

| Route | Use |
|---|---|
| `GET /tenants/{t}/tradeHistory?filter=…` | Every state of the tenant's trades, oldest first, with AIP-160 filters, e.g. `id = "<trade>"`, `stage = "quote"`, `id = "<trade>" AND status = "sent"` |
| `GET /tenants/{t}/tradeHistory/{history_id}` | One state |
| `GET /tenants/{t}/tradeLineHistory?filter=trade_id = "<trade>"` | Every state of a trade's lines |
| `GET /tenants/{t}/tradeLineHistory/{history_id}` | One line state |

- **Not done:** the other tenant's view and moves (their grants are on their own tenant); expiry by `due_date`.

## 9. The prefix of a trade's number (S8, #362)

One trade has one number through its life: it is made at the first send, as before, and no change of stage touches it. The app chooses its prefix in code; nothing is saved per tenant. Payment and draft numbers are unchanged.

### How the caller reads

```rust
// The default: AC-2026-0001 for Acme Clinic, payments PAY-0001
.layer(Extension(Formats::default()))

// Another ready-made prefix
let trades = TradeNumbering::new(Prefix::Counterparty(Short::Initials), "-", Middle::Year, 4)?;
.layer(Extension(Formats::new(trades, Numbering::new("PAY", "-", Middle::None, 4)?)))

// Loaded from a string, and written back to the same string
let trades: TradeNumbering = "{business:letters}-{year}-{count:4}".parse()?;
assert_eq!(trades.to_string(), "{business:letters}-{year}-{count:4}");

// The app's own function: the whole number
fn branch(trade: &Trade, parties: &Parties, count: i64) -> Name { .. }
Formats::new(branch, payments)

// One fixed prefix for every tenant, as today
Formats::new(Numbering::new("INV", "-", Middle::Year, 4)?, payments)
```

A function has one endless count. An app that wants its count to start again (each year, say) implements `TradeIds`.

### The string

`prefix separator [date separator] count`, with the same separator in both places:

| Part | Written |
|---|---|
| Prefix | `{business:initials}`, `{business:letters}`, `{counterparty:initials}`, `{counterparty:letters}` |
| Date | none, `{year}`, `{yearmonth}`, `{date}` |
| Count | `{count:4}`, the digits it is padded to |

The default is `{business:initials}-{year}-{count:4}`. `new` and `parse` accept the same formats, so each one written loads back equal; a separator may not hold `{` or `}`. Any other string is a `NumberingError`. Read and written with `parse-display` (decided 2026-12-12).

### Interfaces (`src/billing/ids.rs`)

```rust
/// A name as a prefix, in capitals, at most 4 characters.
pub enum Short {
    Initials,       // Acme Clinic: AC
    FirstLetters,   // Acme Clinic: ACME
}

/// Whose name the prefix is made from.
pub enum Prefix {
    Business(Short),
    Counterparty(Short),
}

/// The names of the two parties: the tenant that owns the trade, and the other one.
pub struct Parties { pub business: String, pub counterparty: String }

/// How a trade's number is made, at its first send.
pub trait TradeIds {
    fn scope(&self, on: NaiveDate) -> String;
    fn id(&self, trade: &Trade, parties: &Parties, sequence: i64) -> Name;
}

/// Prefix, separator, optional date part, separator, sequence.
pub struct TradeNumbering { /* private */ }
impl TradeNumbering {
    pub fn new(prefix: Prefix, separator: &str, middle: Middle, padding: usize) -> Result<Self, NumberingError>;
}
impl Default for TradeNumbering { /* Business(Initials), "-", Year, 4 */ }
impl Display for TradeNumbering {}
impl FromStr for TradeNumbering { type Err = NumberingError; }
impl TradeIds for TradeNumbering {}
impl<F: Fn(&Trade, &Parties, i64) -> Name> TradeIds for F {}
impl TradeIds for Numbering {}               // a fixed prefix; the parties are not looked at

impl Formats {
    pub fn new(trade: impl TradeIds + Send + Sync + 'static, payment: impl Ids + Send + Sync + 'static) -> Self;
}
impl Default for Formats {}                  // TradeNumbering::default() and PAY-0001
```

`Short`, `Prefix` and `Middle` implement `Display` and `FromStr` too, as the parts of the string. `Ids` is unchanged, for payments and drafts. No column or migration is added.

`src/billing/lifecycle.rs` reads the parties' names and makes the number in the transaction of the first send; `examples/booking.rs` uses `Formats::default()`. Tests: `tests/billing_trade_number_test.rs`, on PostgreSQL and SQLite.

### Rules

- **Shortening:** signs are left out and a word of signs only is skipped; the first letters are those of the first word, so Al Care is `AL`.
- **Empty name:** a name with no letter or digit gives `INV`.
- **Counterparty name:** a client's `name`, or the other tenant's `name`.
- **Date part:** from the trade's date at the first send.

## Decided (from the clarifications)

- `totals::invoice` returns `Result<Amounts, TotalsError>`; `TooLarge` on overflow.
- `subscribe` refuses fewer than 1 seat (`InvalidSeats`), as `change_seats` does.
- A `PUT` that changes a line's `trade_id` is a 400, as `PATCH` is; a line never changes invoice.
- Invoice writes run in a transaction in which `ensure_draft` locks the invoice `FOR UPDATE` and line checks lock it `FOR SHARE`.
