//! Product and payment tools: a product named by its SKU or name, a trade by its number or draft number.

use axum::extract::State;
use axum::{Extension, Json};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;
use validator::Validate;

use super::trades::{TradeSummary, the_trade, trade_of};
use super::{is, listing, micros, money, request};
use crate::auth::entity::now;
use crate::auth::rest::{ApiError, ApiResult, AppContext, Input, Key};
use crate::billing::ids::Formats;
use crate::billing::trade;
use crate::billing::payment;
use crate::billing::value::PaymentMethod;
use crate::booking::product::{self, Product};
use crate::booking::stock;

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct SearchProducts {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    pub sku: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ProductSummary {
    pub sku: String,
    pub name: String,
    pub price: String,
    pub on_hand: String,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct RecordPayment {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    /// The trade's number or draft number, such as `INV-2026-0001`.
    pub trade: String,
    /// In the trade's currency, such as `"50.00"`.
    #[schema(value_type = String)]
    pub amount: Decimal,
    pub method: PaymentMethod,
}

pub fn routes() -> OpenApiRouter<AppContext> {
    OpenApiRouter::new()
        .routes(routes!(search_products))
        .routes(routes!(record_payment))
}

/// Up to 20 products with the SKU or name given, and how many the tenant holds.
#[utoipa::path(post, path = "/tenants/{tenant_id}/tools/search_products", tag = "products", params(("tenant_id" = Uuid, Path)),
    request_body = SearchProducts, responses((status = 200, body = Vec<ProductSummary>)))]
async fn search_products(State(ctx): State<AppContext>, Input(search): Input<SearchProducts>) -> ApiResult<Json<Vec<ProductSummary>>> {
    let filter = [search.sku.map(|sku| is("sku", sku)), search.name.map(|name| is("name", name))].into_iter().flatten().collect::<Vec<_>>().join(" AND ");
    let found = product::list(State(ctx.clone()), Input(listing(search.tenant_id, &filter)?)).await?.items;
    futures_util::future::try_join_all(found.into_iter().map(|product| product_summary(&ctx, product))).await.map(Json)
}

/// Record a payment today on the trade named; answers the trade with what is still due.
#[utoipa::path(post, path = "/tenants/{tenant_id}/tools/record_payment", tag = "trades", params(("tenant_id" = Uuid, Path)),
    request_body = RecordPayment, responses((status = 200, body = TradeSummary), (status = 400), (status = 404), (status = 409)))]
async fn record_payment(State(ctx): State<AppContext>, Extension(formats): Extension<Formats>, Input(pay): Input<RecordPayment>) -> ApiResult<Json<TradeSummary>> {
    let trade = the_trade(&ctx, pay.tenant_id, &pay.trade).await?;
    let amount = micros(pay.amount, &trade.currency)?;
    let payment = json!({"tenant_id": pay.tenant_id, "trade_id": trade.id, "date": now().date_naive(), "amount": amount, "method": pay.method, "status": "succeeded"});
    payment::create(State(ctx.clone()), Extension(formats), Input(request(payment)?)).await?;
    let paid = trade::get(State(ctx.clone()), Input(Key::from((pay.tenant_id, trade.id)))).await?;
    trade_of(&ctx, paid).await.map(Json)
}

/// The product, with the tenant's stock of it; none held is `"0"`.
async fn product_summary(ctx: &AppContext, product: Product) -> ApiResult<ProductSummary> {
    let held = stock::of_product(State(ctx.clone()), Input(request(json!({"tenant_id": product.tenant_id, "id": product.id, "verb": ":stock"}))?)).await;
    let on_hand = match held {
        Ok(stock) => Ok(Decimal::from(stock.on_hand).normalize().to_string()),
        Err(ApiError::NotFound) => Ok("0".to_string()),
        Err(error) => Err(error),
    }?;
    Ok(ProductSummary { sku: product.sku.to_string(), name: product.name.to_string(), price: money(product.price, &product.currency), on_hand })
}
