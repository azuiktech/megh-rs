//! Catalog and payment tools: a product named by its SKU or name, a service by its name, a trade by its number or draft number.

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
use crate::booking::service::{self, Service};
use crate::booking::stock;
use crate::booking::value::Attributes;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Product,
    Service,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct SearchCatalog {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    pub kind: Option<Kind>,
    /// A product's SKU; a service has none.
    pub sku: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CatalogEntry {
    pub kind: Kind,
    pub name: String,
    pub price: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_hand: Option<String>,
    /// A service's steps together, such as `"45m"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<String>,
    pub description: String,
    #[schema(value_type = Object)]
    pub attributes: Attributes,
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
        .routes(routes!(search_catalog))
        .routes(routes!(record_payment))
}

/// Up to 20 products and 20 services with the kind, SKU or name given; a product with how many the tenant holds.
#[utoipa::path(post, path = "/tenants/{tenant_id}/tools/search_catalog", tag = "products", params(("tenant_id" = Uuid, Path)),
    request_body = SearchCatalog, responses((status = 200, body = Vec<CatalogEntry>)))]
async fn search_catalog(State(ctx): State<AppContext>, Input(search): Input<SearchCatalog>) -> ApiResult<Json<Vec<CatalogEntry>>> {
    let (products, services) = futures_util::try_join!(products_of(&ctx, &search), services_of(&ctx, &search))?;
    Ok(Json(products.into_iter().chain(services).collect()))
}

async fn products_of(ctx: &AppContext, search: &SearchCatalog) -> ApiResult<Vec<CatalogEntry>> {
    let (Some(Kind::Product) | None) = search.kind else { return Ok(vec![]) };
    let named = [search.sku.clone().map(|sku| is("sku", sku)), search.name.clone().map(|name| is("name", name))];
    let filter = named.into_iter().flatten().collect::<Vec<_>>().join(" AND ");
    let found = product::list(State(ctx.clone()), Input(listing(search.tenant_id, &filter)?)).await?.items;
    futures_util::future::try_join_all(found.into_iter().map(|product| product_entry(ctx, product))).await
}

async fn services_of(ctx: &AppContext, search: &SearchCatalog) -> ApiResult<Vec<CatalogEntry>> {
    let (Some(Kind::Service) | None, None) = (search.kind, &search.sku) else { return Ok(vec![]) };
    let filter = search.name.clone().map(|name| is("name", name)).unwrap_or_default();
    let found = service::list(State(ctx.clone()), Input(listing(search.tenant_id, &filter)?)).await?.items;
    Ok(found.into_iter().map(service_entry).collect())
}

fn service_entry(service: Service) -> CatalogEntry {
    let length: std::time::Duration = service.steps.iter().map(|step| std::time::Duration::from(step.duration)).sum();
    CatalogEntry {
        kind: Kind::Service,
        name: service.name.to_string(),
        price: money(service.price, &service.currency),
        sku: None,
        on_hand: None,
        duration: Some(format!("{}m", length.as_secs() / 60)),
        description: service.description,
        attributes: service.attributes,
    }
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
async fn product_entry(ctx: &AppContext, product: Product) -> ApiResult<CatalogEntry> {
    let held = stock::of_product(State(ctx.clone()), Input(request(json!({"tenant_id": product.tenant_id, "id": product.id, "verb": ":stock"}))?)).await;
    let on_hand = match held {
        Ok(stock) => Ok(Decimal::from(stock.on_hand).normalize().to_string()),
        Err(ApiError::NotFound) => Ok("0".to_string()),
        Err(error) => Err(error),
    }?;
    Ok(CatalogEntry {
        kind: Kind::Product,
        name: product.name.to_string(),
        price: money(product.price, &product.currency),
        sku: Some(product.sku.to_string()),
        on_hand: Some(on_hand),
        duration: None,
        description: product.description,
        attributes: product.attributes,
    })
}
