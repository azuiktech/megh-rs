//! Trade tools: an RFQ, quote, order or invoice named by its number or draft number, its lines by their position.

use axum::extract::State;
use axum::{Extension, Json};
use futures_util::future::{OptionFuture, try_join_all};
use futures_util::stream::{self, StreamExt, TryStreamExt};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;
use validator::Validate;

use super::{ClientKey, is, listing, micros, money, one, request, the_client};
use crate::auth::rest::{ApiError, ApiResult, AppContext, Changes, Input, Key};
use crate::billing::ids::Formats;
use crate::billing::trade::{self, Action, Side, Stage, Trade, TradeStatus, Verb};
use crate::billing::trade_line::{self, TradeLine};
use crate::billing::value::{Currency, Quantity};
use crate::booking::product::{self, Product};
use crate::booking::value::Attributes;

/// A trade as a model reads it; `number` once it is sent.
#[derive(Debug, Serialize, ToSchema)]
pub struct TradeSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft_number: Option<String>,
    pub stage: Stage,
    pub status: TradeStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_by: Option<Side>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reference: String,
    pub date: chrono::NaiveDate,
    pub due_date: chrono::NaiveDate,
    pub total: String,
    pub balance_due: String,
    pub lines: Vec<TradeLineSummary>,
    #[schema(value_type = Object)]
    pub attributes: Attributes,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TradeLineSummary {
    pub position: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    pub description: String,
    pub quantity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_price: Option<String>,
    pub total: String,
}

/// A line to add: a product named by its SKU, or a description.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct NewLine {
    pub sku: Option<String>,
    pub description: Option<String>,
    #[schema(value_type = String)]
    pub quantity: Quantity,
    /// In the trade's currency, such as `"12.00"`; an RFQ has none.
    #[schema(value_type = Option<String>)]
    pub unit_price: Option<Decimal>,
}

/// What changes on the line at `position`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct LineChange {
    pub position: i32,
    pub description: Option<String>,
    #[schema(value_type = Option<String>)]
    pub quantity: Option<Quantity>,
    #[schema(value_type = Option<String>)]
    pub unit_price: Option<Decimal>,
}

/// `create_trade`: the tenant is the other side of the `buyer` or `seller` named.
#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct CreateTrade {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    pub stage: Stage,
    pub buyer: Option<ClientKey>,
    pub seller: Option<ClientKey>,
    #[serde(default)]
    pub reference: String,
    pub date: chrono::NaiveDate,
    pub due_date: chrono::NaiveDate,
    #[schema(value_type = String, example = "USD")]
    pub currency: Currency,
    pub lines: Vec<NewLine>,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct ChangeTradeLines {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    pub trade: String,
    #[serde(default)]
    pub set: Vec<LineChange>,
    #[serde(default)]
    pub add: Vec<NewLine>,
    /// The positions of the lines to remove.
    #[serde(default)]
    pub remove: Vec<i32>,
}

#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TradeAction {
    Send,
    Revise,
    Accept,
    Decline,
    Void,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct UpdateTrade {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    /// Its number or draft number.
    pub trade: String,
    pub action: TradeAction,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct SearchTrades {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    pub status: Option<TradeStatus>,
    pub stage: Option<Stage>,
    pub reference: Option<String>,
    /// Its number or its draft number, such as `INV-2026-0001` or `D-2026-0001`.
    pub number: Option<String>,
}

pub fn routes() -> OpenApiRouter<AppContext> {
    OpenApiRouter::new()
        .routes(routes!(create_trade))
        .routes(routes!(change_trade_lines))
        .routes(routes!(update_trade))
        .routes(routes!(search_trades))
}

/// Make an RFQ, quote, order or invoice with the client named as the buyer or the seller, and its lines.
#[utoipa::path(post, path = "/tools/create_trade", tag = "trades",
    request_body = CreateTrade, responses((status = 200, body = TradeSummary), (status = 400), (status = 404), (status = 409)))]
async fn create_trade(
    State(ctx): State<AppContext>,
    Extension(formats): Extension<Formats>,
    Input(new): Input<CreateTrade>,
) -> ApiResult<Json<TradeSummary>> {
    let (other, client_side, tenant_side) = match (&new.buyer, &new.seller) {
        (Some(buyer), None) => Ok((buyer, "buyer", "seller")),
        (None, Some(seller)) => Ok((seller, "seller", "buyer")),
        _ => Err(ApiError::BadRequest(
            "name the buyer or the seller; the tenant is the other side".into(),
        )),
    }?;
    let client = the_client(&ctx, new.tenant_id, other).await?;
    let lines = try_join_all(
        new.lines
            .iter()
            .map(|line| line_fields(&ctx, new.tenant_id, line, &new.currency)),
    )
    .await?;
    let trade = json!({"tenant_id": new.tenant_id, "stage": new.stage, "status": "draft", "reference": new.reference, "date": new.date,
        "due_date": new.due_date, "currency": new.currency, format!("{client_side}_kind"): "client", format!("{client_side}_id"): client.id,
        format!("{tenant_side}_kind"): "tenant", format!("{tenant_side}_id"): new.tenant_id});
    let created = trade::create(
        State(ctx.clone()),
        Some(Extension(formats)),
        Input(request(trade)?),
    )
    .await?;
    add_lines(&ctx, &created, lines, 1).await?;
    trade_of(&ctx, created).await.map(Json)
}

/// Set, add or remove lines of a draft trade, each line named by its position.
#[utoipa::path(post, path = "/tools/change_trade_lines", tag = "trades",
    request_body = ChangeTradeLines, responses((status = 200, body = TradeSummary), (status = 400), (status = 404), (status = 409)))]
async fn change_trade_lines(
    State(ctx): State<AppContext>,
    Input(change): Input<ChangeTradeLines>,
) -> ApiResult<Json<TradeSummary>> {
    let trade = the_trade(&ctx, change.tenant_id, &change.trade).await?;
    let current = lines_of(&ctx, &trade).await?;
    let at = |position: i32| {
        current
            .iter()
            .find(|line| line.position == position)
            .ok_or(ApiError::NotFound)
    };
    let sets = change
        .set
        .iter()
        .map(|set| {
            at(set.position).and_then(|line| Ok((key(line), set_fields(set, &trade.currency)?)))
        })
        .collect::<ApiResult<Vec<_>>>()?;
    let removes = change
        .remove
        .iter()
        .map(|position| at(*position).map(key))
        .collect::<ApiResult<Vec<_>>>()?;
    let added = try_join_all(
        change
            .add
            .iter()
            .map(|line| line_fields(&ctx, change.tenant_id, line, &trade.currency)),
    )
    .await?;
    stream::iter(sets)
        .then(|(key, changes)| {
            trade_line::patch(State(ctx.clone()), Input(Changes { key, changes }))
        })
        .try_collect::<Vec<_>>()
        .await?;
    stream::iter(removes)
        .then(|key| trade_line::delete(State(ctx.clone()), Input(key)))
        .try_collect::<Vec<_>>()
        .await?;
    add_lines(
        &ctx,
        &trade,
        added,
        current
            .iter()
            .map(|line| line.position)
            .max()
            .unwrap_or_default()
            + 1,
    )
    .await?;
    trade_of(&ctx, trade).await.map(Json)
}

/// Send, revise (a counter-offer), accept (on to its next stage), decline or void the trade named.
#[utoipa::path(post, path = "/tools/update_trade", tag = "trades",
    request_body = UpdateTrade, responses((status = 200, body = TradeSummary), (status = 400), (status = 404), (status = 409)))]
async fn update_trade(
    State(ctx): State<AppContext>,
    Extension(formats): Extension<Formats>,
    Input(update): Input<UpdateTrade>,
) -> ApiResult<Json<TradeSummary>> {
    let trade = the_trade(&ctx, update.tenant_id, &update.trade).await?;
    let verb = match update.action {
        TradeAction::Send => Verb::Send,
        TradeAction::Revise => Verb::Revise,
        TradeAction::Accept => Verb::Accept,
        TradeAction::Decline => Verb::Decline,
        TradeAction::Void => Verb::Void,
    };
    let action = Action {
        key: Key::from((update.tenant_id, trade.id)),
        verb,
    };
    let changed = trade::act(State(ctx.clone()), Extension(formats), Input(action)).await?;
    trade_of(&ctx, changed).await.map(Json)
}

/// Up to 20 trades, newest first; with the status, stage and reference given.
#[utoipa::path(post, path = "/tools/search_trades", tag = "trades",
    request_body = SearchTrades, responses((status = 200, body = Vec<TradeSummary>)))]
async fn search_trades(
    State(ctx): State<AppContext>,
    Input(search): Input<SearchTrades>,
) -> ApiResult<Json<Vec<TradeSummary>>> {
    let filters = [
        search.status.map(|status| is("status", status)),
        search.stage.map(|stage| is("stage", stage)),
        search.reference.map(|reference| is("reference", reference)),
        search.number.as_deref().map(numbered),
    ];
    let filter = filters
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" AND ");
    let mut found = trade::list(
        State(ctx.clone()),
        Input(listing(search.tenant_id, &filter)?),
    )
    .await?
    .items;
    found.sort_by_key(|trade| std::cmp::Reverse(trade.id));
    try_join_all(found.into_iter().map(|trade| trade_of(&ctx, trade)))
        .await
        .map(Json)
}

/// The tenant's trade whose number or draft number is `number`.
pub(super) async fn the_trade(ctx: &AppContext, tenant_id: Uuid, number: &str) -> ApiResult<Trade> {
    let found = trade::list(
        State(ctx.clone()),
        Input(listing(tenant_id, &numbered(number))?),
    )
    .await?
    .items;
    one(found, "trade", |trade| trade.date.to_string())
}

/// The trade numbered `number` or with it as its draft number.
fn numbered(number: &str) -> String {
    format!(
        "({} OR {})",
        is("number", number),
        is("draft_number", number)
    )
}

/// The trade with its lines, as a model reads it.
pub(super) async fn trade_of(ctx: &AppContext, trade: Trade) -> ApiResult<TradeSummary> {
    let lines = try_join_all(
        lines_of(ctx, &trade)
            .await?
            .into_iter()
            .map(|line| line_of(ctx, line, &trade.currency)),
    )
    .await?;
    Ok(TradeSummary {
        number: trade.number.map(String::from),
        draft_number: trade.draft_number.map(String::from),
        stage: trade.stage,
        status: trade.status,
        sent_by: trade.sent_by,
        reference: trade.reference,
        date: trade.date,
        due_date: trade.due_date,
        total: money(trade.total, &trade.currency),
        balance_due: money(trade.balance_due, &trade.currency),
        lines,
        attributes: trade.attributes,
    })
}

/// The trade's lines, by position.
async fn lines_of(ctx: &AppContext, trade: &Trade) -> ApiResult<Vec<TradeLine>> {
    let mut lines = trade_line::list(
        State(ctx.clone()),
        Input(listing(trade.tenant_id, &is("trade_id", trade.id))?),
    )
    .await?
    .items;
    lines.sort_by_key(|line| line.position);
    Ok(lines)
}

async fn line_of(
    ctx: &AppContext,
    line: TradeLine,
    currency: &Currency,
) -> ApiResult<TradeLineSummary> {
    let product = line
        .product_id
        .map(|id| product::get(State(ctx.clone()), Input(Key::from((line.tenant_id, id)))));
    let sku = OptionFuture::from(product)
        .await
        .transpose()?
        .map(|product| product.sku.to_string());
    Ok(TradeLineSummary {
        position: line.position,
        sku,
        description: line.description.to_string(),
        quantity: Decimal::from(line.quantity).normalize().to_string(),
        unit_price: line.unit_price.map(|price| money(price, currency)),
        total: money(line.total, currency),
    })
}

/// A new line's columns: the product its SKU names gives its id, and its name when no description is given.
async fn line_fields(
    ctx: &AppContext,
    tenant_id: Uuid,
    line: &NewLine,
    currency: &Currency,
) -> ApiResult<Map<String, Value>> {
    let product = OptionFuture::from(
        line.sku
            .as_ref()
            .map(|sku| the_product(ctx, tenant_id, sku)),
    )
    .await
    .transpose()?;
    let description = line
        .description
        .clone()
        .or_else(|| product.as_ref().map(|product| product.name.to_string()));
    let price = line
        .unit_price
        .map(|price| micros(price, currency))
        .transpose()?;
    let fields = [
        ("product_id", json!(product.map(|product| product.id))),
        ("description", json!(description)),
        ("quantity", json!(line.quantity)),
        ("unit_price", json!(price)),
    ];
    Ok(fields
        .map(|(field, value)| (field.to_string(), value))
        .into_iter()
        .collect())
}

/// The changed columns of a line.
fn set_fields(set: &LineChange, currency: &Currency) -> ApiResult<Map<String, Value>> {
    let price = set
        .unit_price
        .map(|price| micros(price, currency))
        .transpose()?;
    let fields = [
        ("description", json!(set.description)),
        ("quantity", json!(set.quantity)),
        ("unit_price", json!(price)),
    ];
    Ok(fields
        .into_iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(field, value)| (field.to_string(), value))
        .collect())
}

/// Adds the lines to the trade, one after another, from `first` on.
async fn add_lines(
    ctx: &AppContext,
    trade: &Trade,
    lines: Vec<Map<String, Value>>,
    first: i32,
) -> ApiResult<Vec<TradeLine>> {
    let rows = lines.into_iter().zip(first..).map(|(mut line, position)| {
        line.extend([
            ("tenant_id".to_string(), json!(trade.tenant_id)),
            ("trade_id".to_string(), json!(trade.id)),
            ("position".to_string(), json!(position)),
        ]);
        request::<TradeLine>(Value::Object(line))
    });
    stream::iter(rows)
        .and_then(|line| trade_line::create(State(ctx.clone()), Input(line)))
        .try_collect()
        .await
}

async fn the_product(ctx: &AppContext, tenant_id: Uuid, sku: &str) -> ApiResult<Product> {
    let found = product::list(
        State(ctx.clone()),
        Input(listing(tenant_id, &is("sku", sku))?),
    )
    .await?
    .items;
    one(found, "product", |product| product.name.to_string())
}

fn key(line: &TradeLine) -> Key {
    Key::from((line.tenant_id, line.id))
}
