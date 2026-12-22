//! Catalog and payment tools: products and services found by the words of their name, SKU or description; a trade named by its number or draft number.

use axum::extract::State;
use axum::{Extension, Json};
use paginator_utils::{Cursor, CursorDirection, CursorValue};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;
use validator::Validate;

use super::trades::{TradeSummary, the_trade, trade_of};
use super::{FOUND, micros, money, request, words};
use crate::auth::entity::now;
use crate::auth::rest::{ApiError, ApiResult, AppContext, Input, Key, Page};
use crate::billing::ids::Formats;
use crate::billing::payment;
use crate::billing::trade;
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
    /// Words each found, in any case, in the name, the SKU (products) or the description, such as `"lavender oil"`.
    pub text: Option<String>,
    /// The last answer's `next_page_token`, to read on.
    pub page_token: Option<String>,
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

/// A row of the catalogue, before its stock is read.
enum Found {
    Product(Product),
    Service(Service),
}

impl Found {
    /// The token of the page after this row: its kind and its id.
    fn token(&self) -> ApiResult<String> {
        let (kind, id) = match self {
            Found::Product(product) => (Kind::Product, product.id),
            Found::Service(service) => (Kind::Service, service.id),
        };
        let field = json!(kind).as_str().unwrap_or_default().to_string();
        Cursor::new(
            field,
            CursorValue::Uuid(id.to_string()),
            CursorDirection::After,
        )
        .encode()
        .map_err(ApiError::BadRequest)
    }

    async fn entry(self, ctx: &AppContext) -> ApiResult<CatalogEntry> {
        match self {
            Found::Product(product) => product_entry(ctx, product).await,
            Found::Service(service) => Ok(service_entry(service)),
        }
    }
}

/// Up to 20 products, then services, of the kind given, with every word of the text; a product with how many the tenant holds. `next_page_token` reads on.
#[utoipa::path(post, path = "/tools/search_catalog", tag = "products",
    request_body = SearchCatalog, responses((status = 200, body = inline(Page<CatalogEntry>)), (status = 400)))]
async fn search_catalog(
    State(ctx): State<AppContext>,
    Input(search): Input<SearchCatalog>,
) -> ApiResult<Json<Page<CatalogEntry>>> {
    let reached = search.page_token.as_deref().map(kind_of).transpose()?;
    let (products, services) = futures_util::try_join!(
        products_of(&ctx, &search, reached),
        services_of(&ctx, &search, reached)
    )?;
    let has_more = products.next_page_token.is_some()
        || services.next_page_token.is_some()
        || products.items.len() + services.items.len() > usize::from(FOUND);
    let found: Vec<Found> = products
        .items
        .into_iter()
        .map(Found::Product)
        .chain(services.items.into_iter().map(Found::Service))
        .take(FOUND.into())
        .collect();
    let next_page_token = found
        .last()
        .filter(|_| has_more)
        .map(Found::token)
        .transpose()?;
    let items =
        futures_util::future::try_join_all(found.into_iter().map(|row| row.entry(&ctx))).await?;
    Ok(Json(Page {
        items,
        next_page_token,
    }))
}

/// The kind of the row a page token follows.
fn kind_of(token: &str) -> ApiResult<Kind> {
    let invalid = || ApiError::BadRequest("invalid page_token".into());
    let cursor = Cursor::decode(token).map_err(|_| invalid())?;
    serde_json::from_value(json!(cursor.field)).map_err(|_| invalid())
}

/// The products after the page token, none once the services are reached.
async fn products_of(
    ctx: &AppContext,
    search: &SearchCatalog,
    reached: Option<Kind>,
) -> ApiResult<Page<Product>> {
    let (Some(Kind::Product) | None, Some(Kind::Product) | None) = (search.kind, reached) else {
        return Ok(Page {
            items: vec![],
            next_page_token: None,
        });
    };
    let filter = words(&search.text, &["name", "sku", "description"]);
    product::list(
        State(ctx.clone()),
        Input(request(page_after(search, &filter, &search.page_token))?),
    )
    .await
}

/// The services after the page token, from the first while the products are read.
async fn services_of(
    ctx: &AppContext,
    search: &SearchCatalog,
    reached: Option<Kind>,
) -> ApiResult<Page<Service>> {
    let (Some(Kind::Service) | None) = search.kind else {
        return Ok(Page {
            items: vec![],
            next_page_token: None,
        });
    };
    let token = search
        .page_token
        .clone()
        .filter(|_| reached == Some(Kind::Service));
    let filter = words(&search.text, &["name", "description"]);
    service::list(
        State(ctx.clone()),
        Input(request(page_after(search, &filter, &token))?),
    )
    .await
}

/// A list call of one page, after `token`.
fn page_after(search: &SearchCatalog, filter: &str, token: &Option<String>) -> serde_json::Value {
    json!({"tenant_id": search.tenant_id, "filter": filter, "page_size": FOUND, "page_token": token})
}

fn service_entry(service: Service) -> CatalogEntry {
    let length: std::time::Duration = service
        .steps
        .iter()
        .map(|step| std::time::Duration::from(step.duration))
        .sum();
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
#[utoipa::path(post, path = "/tools/record_payment", tag = "trades",
    request_body = RecordPayment, responses((status = 200, body = TradeSummary), (status = 400), (status = 404), (status = 409)))]
async fn record_payment(
    State(ctx): State<AppContext>,
    Extension(formats): Extension<Formats>,
    Input(pay): Input<RecordPayment>,
) -> ApiResult<Json<TradeSummary>> {
    let trade = the_trade(&ctx, pay.tenant_id, &pay.trade).await?;
    let amount = micros(pay.amount, &trade.currency)?;
    let payment = json!({"tenant_id": pay.tenant_id, "trade_id": trade.id, "date": now().date_naive(), "amount": amount, "method": pay.method, "status": "succeeded"});
    payment::create(
        State(ctx.clone()),
        Extension(formats),
        Input(request(payment)?),
    )
    .await?;
    let paid = trade::get(
        State(ctx.clone()),
        Input(Key::from((pay.tenant_id, trade.id))),
    )
    .await?;
    trade_of(&ctx, paid).await.map(Json)
}

/// The product, with the tenant's stock of it; none held is `"0"`.
async fn product_entry(ctx: &AppContext, product: Product) -> ApiResult<CatalogEntry> {
    let held = stock::of_product(
        State(ctx.clone()),
        Input(request(
            json!({"tenant_id": product.tenant_id, "id": product.id, "verb": ":stock"}),
        )?),
    )
    .await;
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
