//! Trade: one trade between a buyer and a seller, from the request for a quotation to the receipt. Its `stage`
//! moves forward (`rfq`, `quote`, `order`, `invoice`, `receipt`) while its id and number stay; every state it has
//! been in is kept in its history (`billing::history`). A draft is edited by the side whose move it is; `:send` gives it its number on
//! the first send and fixes its totals, and the other side answers with `:revise`, `:accept` or `:decline`. Whether
//! it is paid or overdue follows from `amount_paid`, `balance_due` and `due_date`.

use std::sync::Arc;

use crate::{Db, On};
use axum::Extension;
use axum::extract::State;
use axum::routing::post;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;
use validator::Validate;

use super::draft::{Document, Lock, ensure_draft, refuse_changes};
use super::history;
use super::ids::{self, Formats, Ids, Numbered};
use super::lifecycle;
use super::value::{Currency, Micros};
use crate::auth::crud;
use crate::auth::rest::{ApiError, ApiResult, AppContext, Changes, Input, Key, ListRequest, Page};
use crate::booking::value::{Address, Attributes, Name};

/// What the trade is called now. The stage moves forward only; a paid invoice becomes a receipt.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, sqlx::Type, ToSchema,
)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Rfq,
    Quote,
    Order,
    #[default]
    Invoice,
    Receipt,
}

impl Stage {
    /// The stage an accepted trade moves to, and the side that writes it; `None` for an invoice or a receipt,
    /// which are paid, not accepted.
    pub fn next(self) -> Option<(Stage, Side)> {
        match self {
            Stage::Rfq => Some((Stage::Quote, Side::Seller)),
            Stage::Quote => Some((Stage::Order, Side::Buyer)),
            Stage::Order => Some((Stage::Invoice, Side::Seller)),
            Stage::Invoice | Stage::Receipt => None,
        }
    }
}

/// The two sides of a trade.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Buyer,
    Seller,
}

impl Side {
    pub fn other(self) -> Side {
        match self {
            Side::Buyer => Side::Seller,
            Side::Seller => Side::Buyer,
        }
    }
}

/// Where the trade stands inside its stage. `paid` follows from the amounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum TradeStatus {
    /// Being written by the side whose move it is; editable.
    Draft,
    /// Sent by `sent_by` and frozen; the other side answers.
    Sent,
    Declined,
    /// Another supplier's quote for the same `reference` was accepted.
    Expired,
    Void,
}

/// What a party's id names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum PartyKind {
    Client,
    Tenant,
}

#[crate::entity(table = "billing_trades", keys = ["tenant_id", "id"], timestamps, soft_delete)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Validate, sqlx::FromRow, ToSchema)]
pub struct Trade {
    /// The owner: the tenant that raised the trade, its buyer or its seller.
    pub tenant_id: Uuid,
    #[serde(default = "Uuid::now_v7")]
    pub id: Uuid,
    #[serde(default)]
    pub stage: Stage,
    pub status: TradeStatus,
    /// Who sent it last; the other side moves next. `None` until the first send.
    #[serde(default)]
    pub sent_by: Option<Side>,
    pub buyer_id: Uuid,
    pub buyer_kind: PartyKind,
    pub seller_id: Uuid,
    pub seller_kind: PartyKind,
    /// Made by the app's `TradeIds` on the first send, and kept from the RFQ to the receipt.
    #[schema(value_type = Option<String>)]
    pub number: Option<Name>,
    /// Given when the trade is created, from its own run (`D-2026-0001`), and kept.
    #[serde(default)]
    #[schema(value_type = Option<String>, read_only)]
    pub draft_number: Option<Name>,
    pub date: NaiveDate,
    /// When payment is due; before the invoice stage, how long the trade's offer stands.
    pub due_date: NaiveDate,
    pub currency: Currency,
    /// The buyer's address.
    #[serde(default)]
    #[sqlx(json(nullable))]
    pub bill_to: Option<Address>,
    #[serde(default)]
    pub comments: String,
    /// The buyer's reference: an RFQ sent to several suppliers is one trade per supplier with the same reference.
    #[serde(default)]
    pub reference: String,
    #[serde(default)]
    pub delivery_date: Option<NaiveDate>,
    #[serde(default)]
    #[sqlx(json(nullable))]
    pub deliver_to: Option<Address>,
    /// Worked out from the lines and fixed on each send (HubSpot stores the same amounts).
    #[serde(default)]
    pub sub_total: Micros,
    #[serde(default)]
    pub tax_total: Micros,
    #[serde(default)]
    pub total: Micros,
    #[serde(default)]
    pub amount_paid: Micros,
    #[serde(default)]
    pub balance_due: Micros,
    #[serde(default)]
    #[sqlx(json)]
    #[schema(value_type = Object)]
    pub attributes: Attributes,
}

impl Trade {
    /// The owner's side: the party that is the tenant itself.
    pub fn owner_side(&self) -> Side {
        if self.buyer_kind == PartyKind::Tenant && self.buyer_id == self.tenant_id {
            Side::Buyer
        } else {
            Side::Seller
        }
    }

    /// The side whose move it is: the side that did not send it last, or the owner before the first send.
    pub fn mover(&self) -> Side {
        self.sent_by
            .map(Side::other)
            .unwrap_or_else(|| self.owner_side())
    }

    /// The party on `side`.
    pub fn party(&self, side: Side) -> (Uuid, PartyKind) {
        match side {
            Side::Buyer => (self.buyer_id, self.buyer_kind),
            Side::Seller => (self.seller_id, self.seller_kind),
        }
    }
}

impl Document for Trade {
    /// The move is the other party's, and the other party is a tenant, who writes for itself.
    fn held(p: &str) -> String {
        let owner = format!(
            "(CASE WHEN {p}buyer_kind = 'tenant' AND {p}buyer_id = {p}tenant_id THEN 'buyer' ELSE 'seller' END)"
        );
        format!(
            "(COALESCE(CASE {p}sent_by WHEN 'buyer' THEN 'seller' WHEN 'seller' THEN 'buyer' END, {owner}) <> {owner} \
             AND (CASE {owner} WHEN 'buyer' THEN {p}seller_kind ELSE {p}buyer_kind END) = 'tenant')"
        )
    }
}

/// What a new trade must be: a draft never sent, so without a number, and not yet a receipt.
fn check(trade: &Trade) -> ApiResult<()> {
    let bad = |message: &str| Err(ApiError::BadRequest(message.into()));
    match trade {
        Trade { status, .. } if *status != TradeStatus::Draft => {
            bad("a trade is a draft until it is sent")
        }
        Trade {
            number: Some(_), ..
        } => bad("the number is made when the trade is first sent"),
        Trade {
            sent_by: Some(_), ..
        } => bad("sent_by is set when the trade is sent"),
        Trade {
            stage: Stage::Receipt,
            ..
        } => bad("a trade becomes a receipt when it is paid"),
        _ => Ok(()),
    }
}

/// The tenant must be the buyer or the seller, not both; the other party must be a client of the tenant or another
/// tenant (400 otherwise).
async fn ensure_party(db: impl Into<On<'_>>, trade: &Trade) -> ApiResult<()> {
    let own = |id: Uuid, kind: PartyKind| kind == PartyKind::Tenant && id == trade.tenant_id;
    let (other_id, other_kind) = match (
        own(trade.buyer_id, trade.buyer_kind),
        own(trade.seller_id, trade.seller_kind),
    ) {
        (true, false) => (trade.seller_id, trade.seller_kind),
        (false, true) => (trade.buyer_id, trade.buyer_kind),
        _ => {
            return Err(ApiError::BadRequest(
                "the tenant is either the buyer or the seller".into(),
            ));
        }
    };
    let query = "SELECT CASE WHEN $3 = 'client' \
                 THEN EXISTS (SELECT 1 FROM clients WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL) \
                 ELSE EXISTS (SELECT 1 FROM tenants WHERE id = $2) END";
    let found: bool = Db::query_scalar(query)
        .bind(trade.tenant_id)
        .bind(other_id)
        .bind(other_kind)
        .fetch_one(db)
        .await?;
    found.then_some(()).ok_or_else(|| {
        ApiError::BadRequest("the other party is not a client of the tenant or a tenant".into())
    })
}

/// The custom methods: `:send` (or `:open`) a draft; `:revise`, `:accept` or `:decline` a sent trade; `:void` it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum Verb {
    #[serde(rename = ":send", alias = ":open")]
    Send,
    #[serde(rename = ":revise")]
    Revise,
    #[serde(rename = ":accept")]
    Accept,
    #[serde(rename = ":decline")]
    Decline,
    #[serde(rename = ":void")]
    Void,
}

#[derive(Debug, Deserialize, Validate)]
pub struct Action {
    #[serde(flatten)]
    pub key: Key,
    pub verb: Verb,
}

#[derive(OpenApi)]
#[openapi(paths(act))]
struct Actions;

pub fn routes() -> OpenApiRouter<AppContext> {
    OpenApiRouter::with_openapi(Actions::openapi())
        .routes(routes!(list, create))
        .routes(routes!(get, replace, patch, delete))
        .route("/tenants/{tenant_id}/trades/{id}/{verb}", post(act))
}

/// `:send` (or `:open`) a draft: it needs a line, takes its number from the app's `Ids` on the first send, works out
/// the totals of its lines and of itself, and is no longer changed; the other side answers. `:revise` gives a sent
/// trade back to the other side as a draft (a counter-offer), `:accept` moves it to its next stage as a draft and
/// expires the other suppliers' trades with the same reference, and `:decline` ends it. `:void` a sent trade nothing
/// was paid on; it keeps its number.
#[utoipa::path(
    post,
    path = "/tenants/{tenant_id}/trades/{id}:{verb}",
    tag = "trades",
    params(
        ("tenant_id" = Uuid, Path),
        ("id" = Uuid, Path),
        ("verb" = String, Path, description = "send, open, revise, accept, decline or void"),
    ),
    responses((status = 200, body = inline(Trade)), (status = 400), (status = 404), (status = 409)),
)]
pub(crate) async fn act(
    State(ctx): State<AppContext>,
    Extension(formats): Extension<Formats>,
    Input(action): Input<Action>,
) -> ApiResult<Trade> {
    match action.verb {
        Verb::Send => lifecycle::send(&ctx.pool, &formats, &action.key).await,
        Verb::Void => lifecycle::void(&ctx.pool, &action.key).await,
        verb => lifecycle::answer(&ctx.pool, &action.key, verb).await,
    }
}

#[utoipa::path(
    get,
    path = "/tenants/{tenant_id}/trades",
    tag = "trades",
    params(
        ("tenant_id" = Uuid, Path),
        ("filter" = Option<String>, Query, description = "AIP-160 filter (https://google.aip.dev/160) on any field of the entity; other names are looked up in `attributes`."),
        ("page_size" = Option<u16>, Query),
        ("page_token" = Option<String>, Query),
    ),
    responses((status = 200, body = inline(Page<Trade>))),
)]
pub(crate) async fn list(
    State(ctx): State<AppContext>,
    Input(request): Input<ListRequest>,
) -> ApiResult<Page<Trade>> {
    crud::list(&ctx.pool, &request).await
}

#[utoipa::path(
    get,
    path = "/tenants/{tenant_id}/trades/{id}",
    tag = "trades",
    params(("tenant_id" = Uuid, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = inline(Trade)), (status = 404)),
)]
pub(crate) async fn get(State(ctx): State<AppContext>, Input(key): Input<Key>) -> ApiResult<Trade> {
    crud::get(&ctx.pool, &key).await
}

#[utoipa::path(
    post,
    path = "/tenants/{tenant_id}/trades",
    tag = "trades",
    params(("tenant_id" = Uuid, Path)),
    request_body = Trade,
    responses((status = 200, body = inline(Trade)), (status = 400), (status = 409)),
)]
pub(crate) async fn create(
    State(ctx): State<AppContext>,
    formats: Option<Extension<Formats>>,
    Input(data): Input<Trade>,
) -> ApiResult<Trade> {
    check(&data)?;
    let drafts = formats.map_or_else(
        || Arc::new(ids::drafts()) as Arc<dyn Ids + Send + Sync>,
        |Extension(formats)| formats.draft,
    );
    let mut transaction = ctx.pool.begin().await?;
    ensure_party(&mut transaction, &data).await?;
    let draft_number = ids::issue(
        &mut transaction,
        data.tenant_id,
        Numbered::Draft,
        data.date,
        drafts.as_ref(),
    )
    .await?;
    let created = crud::create(
        &mut transaction,
        Trade {
            draft_number: Some(draft_number),
            ..data
        },
        None,
    )
    .await?;
    history::trade(&mut transaction, created.tenant_id, created.id).await?;
    transaction.commit().await?;
    Ok(created)
}

#[utoipa::path(
    put,
    path = "/tenants/{tenant_id}/trades/{id}",
    tag = "trades",
    params(("tenant_id" = Uuid, Path), ("id" = Uuid, Path)),
    request_body = Trade,
    responses((status = 200, body = inline(Trade)), (status = 400), (status = 404), (status = 409)),
)]
async fn replace(State(ctx): State<AppContext>, Input(body): Input<Trade>) -> ApiResult<Trade> {
    let mut transaction = ctx.pool.begin().await?;
    ensure_draft::<Trade>(&mut transaction, body.tenant_id, body.id, Lock::Update).await?;
    let current: Trade = crud::get(
        &mut transaction,
        &Key {
            tenant_id: body.tenant_id,
            id: body.id,
        },
    )
    .await?;
    let kept = (body.status, body.stage, body.sent_by, &body.number)
        == (
            current.status,
            current.stage,
            current.sent_by,
            &current.number,
        );
    kept.then_some(()).ok_or_else(|| {
        ApiError::BadRequest("only a verb changes the status, stage, sent_by or number".into())
    })?;
    let body = Trade {
        draft_number: current.draft_number,
        ..body
    };
    ensure_party(&mut transaction, &body).await?;
    let replaced = crud::replace(&mut transaction, body, None).await?;
    history::trade(&mut transaction, replaced.tenant_id, replaced.id).await?;
    transaction.commit().await?;
    Ok(replaced)
}

/// Change some fields (JSON merge patch, RFC 7396): fields given are changed, fields set to null are reset.
#[utoipa::path(
    patch,
    path = "/tenants/{tenant_id}/trades/{id}",
    tag = "trades",
    params(("tenant_id" = Uuid, Path), ("id" = Uuid, Path)),
    request_body = Object,
    responses((status = 200, body = inline(Trade)), (status = 400), (status = 404), (status = 409)),
)]
async fn patch(State(ctx): State<AppContext>, Input(body): Input<Changes>) -> ApiResult<Trade> {
    let mut transaction = ctx.pool.begin().await?;
    ensure_draft::<Trade>(
        &mut transaction,
        body.key.tenant_id,
        body.key.id,
        Lock::Update,
    )
    .await?;
    refuse_changes(
        &body,
        &[
            "status",
            "stage",
            "sent_by",
            "number",
            "draft_number",
            "buyer_id",
            "buyer_kind",
            "seller_id",
            "seller_kind",
        ],
    )?;
    let patched: Trade = crud::patch(&mut transaction, body, None).await?;
    history::trade(&mut transaction, patched.tenant_id, patched.id).await?;
    transaction.commit().await?;
    Ok(patched)
}

#[utoipa::path(
    delete,
    path = "/tenants/{tenant_id}/trades/{id}",
    tag = "trades",
    params(("tenant_id" = Uuid, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = inline(Trade)), (status = 404), (status = 409)),
)]
async fn delete(State(ctx): State<AppContext>, Input(key): Input<Key>) -> ApiResult<Trade> {
    let mut transaction = ctx.pool.begin().await?;
    ensure_draft::<Trade>(&mut transaction, key.tenant_id, key.id, Lock::Update).await?;
    let deleted = crud::delete(&mut transaction, &key, None).await?;
    history::trade(&mut transaction, key.tenant_id, key.id).await?;
    history::lines_of(&mut transaction, key.tenant_id, key.id, true).await?;
    transaction.commit().await?;
    Ok(deleted)
}
