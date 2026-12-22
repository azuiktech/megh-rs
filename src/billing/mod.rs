//! Plans, prices, add-ons and subscriptions: the megh-go billing tables (created by migration 0005) as row types.
//! Prices are `BIGINT` micros of the row's `currency`; the accessors turn them into `Money`.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::JsonText;
use crate::money::{Money, MoneyError, from_micros, iso};

pub mod balance;
pub mod draft;
pub mod history;
pub mod ids;
pub mod lifecycle;
pub mod payment;
pub mod trade;
pub mod trade_line;
pub mod value;
pub use api::{openapi, router};
pub mod tax;
pub mod totals;

mod api {
    use utoipa::{Modify, OpenApi};
    use utoipa_axum::router::OpenApiRouter;

    use crate::auth::openapi::{Granted, SignedIn};
    use crate::auth::rest::AppContext;

    #[derive(OpenApi)]
    #[openapi(
        info(title = "megh billing", description = "Taxes, trades and payments."),
        tags(
            (name = "taxes", description = "Percentage taxes a line can carry."),
            (name = "trades", description = "A trade between a buyer and a seller, one of them the tenant, from the RFQ to the receipt: its `stage` moves `rfq`, `quote`, `order`, `invoice`, `receipt` while its id and number stay. A draft is changed by the side whose move it is; `:send` sends it and the other side answers with `:revise`, `:accept` or `:decline`."),
            (name = "tradeLines", description = "The products and services of a trade, with quantity, unit price (none on an RFQ), discount and taxes. Changed only while the trade is a draft."),
            (name = "tradeHistory", description = "Every state of every trade, oldest first: the trade's columns as they stood and a `history_id`. Read only; filter by `id`, `stage`, `status`, `updated_at` and any other field."),
            (name = "tradeLineHistory", description = "Every state of every trade line, oldest first, the same way. Read only."),
            (name = "payments", description = "Money received for a sent trade, by cash, cheque, card or bank transfer; a refund is the `refunded` part of the payment."),
        ),
        modifiers(&SignedIn),
        security(("session" = []), ("bearer" = [])),
    )]
    struct Billing;

    /// The billing API's OpenAPI description: title and how requests are signed in.
    pub fn openapi() -> utoipa::openapi::OpenApi {
        Billing::openapi()
    }

    /// All billing routes, to be nested under a prefix such as `/api/v1`, each documented with its grants.
    pub fn router() -> OpenApiRouter<AppContext> {
        let mut router = OpenApiRouter::with_openapi(Billing::openapi())
            .merge(super::trade::routes())
            .merge(super::trade_line::routes())
            .merge(super::history::routes())
            .merge(super::payment::routes())
            .merge(super::tax::routes());
        Granted.modify(router.get_openapi_mut());
        router
    }
}

mod subscriptions;
pub use subscriptions::{BillingError, CancelWhen, Subscriptions};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[derive(sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum SubscriptionStatus {
    Trialing,
    Active,
    PastDue,
    Canceled,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[derive(sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum BillingInterval {
    Monthly,
    Yearly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[derive(sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum AddOnType {
    Recurring,
    OneTime,
}

/// What a tenant can subscribe to.
#[crate::entity(table = "plans")]
#[derive(
    Debug, Clone, Serialize, Deserialize, PartialEq, validator::Validate, ToSchema, sqlx::FromRow,
)]
pub struct Plan {
    /// The plan's id.
    pub id: Uuid,
    /// The plan's stock-keeping code, unique among plans.
    pub sku: String,
    /// The plan's name, as a customer sees it.
    pub name: String,
    /// What the plan is for.
    pub description: Option<String>,
    /// What the plan includes, one line each.
    #[sqlx(try_from = "Option<String>")]
    #[schema(value_type = Vec<String>)]
    pub features: JsonText<Vec<String>>,
    /// The most of each thing the plan allows, by name.
    #[sqlx(try_from = "Option<String>")]
    #[schema(value_type = BTreeMap<String, i64>)]
    pub limits: JsonText<BTreeMap<String, i64>>,
    /// The app's own data about the plan.
    #[sqlx(try_from = "Option<String>")]
    #[schema(value_type = Object)]
    pub metadata: JsonText<serde_json::Value>,
    /// Whether the plan can be subscribed to.
    pub active: Option<bool>,
    /// When the plan was created.
    pub created_at: Option<DateTime<Utc>>,
}

/// One price of a plan: how often it is billed, what it costs and the seats it includes.
#[crate::entity(table = "plan_prices")]
#[derive(
    Debug, Clone, Serialize, Deserialize, PartialEq, validator::Validate, ToSchema, sqlx::FromRow,
)]
pub struct PlanPrice {
    /// The price's id.
    pub id: Uuid,
    /// The plan this price is for.
    pub plan_id: Uuid,
    /// The price's stock-keeping code, unique among prices.
    pub sku: String,
    /// How often the price is billed.
    pub interval: BillingInterval,
    /// The ISO 4217 code of the amounts, such as USD.
    pub currency: Option<String>,
    /// What each interval costs, in millionths of `currency`.
    pub base_price: i64,
    /// What each seat beyond the included ones costs per interval, in millionths of `currency`.
    pub per_seat_price: Option<i64>,
    /// How many seats the base price includes.
    pub included_seats: Option<i64>,
    /// The free trial a new subscription starts with, in nanoseconds, as megh-go stores a Go `time.Duration`.
    pub trial_duration: Option<i64>,
    /// The app's own data about the price.
    #[sqlx(try_from = "Option<String>")]
    #[schema(value_type = Object)]
    pub metadata: JsonText<serde_json::Value>,
    /// Whether the price can be subscribed to.
    pub active: Option<bool>,
}

impl PlanPrice {
    pub fn base(&self) -> Result<Money<'static, iso::Currency>, MoneyError> {
        money(self.base_price, &self.currency)
    }

    pub fn per_seat(&self) -> Result<Money<'static, iso::Currency>, MoneyError> {
        money(self.per_seat_price.unwrap_or_default(), &self.currency)
    }

    /// The free trial a new subscription starts with, if any.
    pub fn trial(&self) -> Option<Duration> {
        self.trial_duration
            .filter(|nanoseconds| *nanoseconds > 0)
            .map(Duration::nanoseconds)
    }
}

/// Something a subscription can add, billed every interval or once.
#[crate::entity(table = "add_ons")]
#[derive(
    Debug, Clone, Serialize, Deserialize, PartialEq, validator::Validate, ToSchema, sqlx::FromRow,
)]
pub struct AddOn {
    /// The add-on's id.
    pub id: Uuid,
    /// The add-on's stock-keeping code, unique among add-ons.
    pub sku: String,
    /// The add-on's name, as a customer sees it.
    pub name: String,
    /// What the add-on gives.
    pub description: Option<String>,
    /// Whether the add-on is billed every interval or once.
    #[serde(rename = "type")]
    #[sqlx(rename = "type")]
    pub kind: AddOnType,
    /// What one unit costs, in millionths of `currency`.
    pub price: i64,
    /// The ISO 4217 code of the price, such as USD.
    pub currency: Option<String>,
    /// How often a recurring add-on is billed.
    pub interval: Option<BillingInterval>,
    /// What one of quantity counts, such as seat or GB.
    pub unit: Option<String>,
    /// The app's own data about the add-on.
    #[sqlx(try_from = "Option<String>")]
    #[schema(value_type = Object)]
    pub metadata: JsonText<serde_json::Value>,
    /// Whether the add-on can be attached.
    pub active: Option<bool>,
}

impl AddOn {
    pub fn price(&self) -> Result<Money<'static, iso::Currency>, MoneyError> {
        money(self.price, &self.currency)
    }
}

#[crate::entity(table = "plan_add_ons", keys = ["plan_id", "add_on_id"])]
#[derive(
    Debug, Clone, Serialize, Deserialize, PartialEq, Eq, validator::Validate, sqlx::FromRow,
)]
pub struct PlanAddOn {
    pub plan_id: Uuid,
    pub add_on_id: Uuid,
}

/// A tenant's subscription to a plan at one of its prices.
#[crate::entity(table = "subscriptions")]
#[derive(
    Debug, Clone, Serialize, Deserialize, PartialEq, validator::Validate, ToSchema, sqlx::FromRow,
)]
pub struct Subscription {
    /// The subscription's id.
    pub id: Uuid,
    /// The tenant that subscribes.
    pub tenant_id: Uuid,
    /// The plan subscribed to.
    pub plan_id: Uuid,
    /// The price of the plan subscribed to.
    pub price_id: Uuid,
    /// Where the subscription is in its life.
    pub status: SubscriptionStatus,
    /// How many seats are paid for.
    pub seats: Option<i64>,
    /// When the period being billed started.
    pub current_period_start: Option<DateTime<Utc>>,
    /// When the period being billed ends.
    pub current_period_end: Option<DateTime<Utc>>,
    /// When the free trial ends.
    pub trial_ends_at: Option<DateTime<Utc>>,
    /// Whether the subscription ends when the current period does.
    pub cancel_at_period_end: Option<bool>,
    /// The subscription's id at the payment provider.
    pub external_id: Option<String>,
    /// The app's own data about the subscription.
    #[sqlx(try_from = "Option<String>")]
    #[schema(value_type = Object)]
    pub metadata: JsonText<serde_json::Value>,
    /// When the subscription was created.
    pub created_at: Option<DateTime<Utc>>,
    /// When the subscription last changed.
    pub updated_at: Option<DateTime<Utc>>,
}

/// An add-on attached to a subscription.
#[crate::entity(table = "subscription_items")]
#[derive(
    Debug, Clone, Serialize, Deserialize, PartialEq, validator::Validate, ToSchema, sqlx::FromRow,
)]
pub struct SubscriptionItem {
    /// The item's id.
    pub id: Uuid,
    /// The subscription the add-on is attached to.
    pub subscription_id: Uuid,
    /// The add-on attached.
    pub add_on_id: Uuid,
    /// How many units of the add-on.
    pub quantity: Option<i64>,
    /// The app's own data about the item.
    #[sqlx(try_from = "Option<String>")]
    #[schema(value_type = Object)]
    pub metadata: JsonText<serde_json::Value>,
}

fn money(
    micros: i64,
    currency: &Option<String>,
) -> Result<Money<'static, iso::Currency>, MoneyError> {
    from_micros(micros, currency.as_deref().unwrap_or_default())
}
