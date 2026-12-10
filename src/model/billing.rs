//! Product and invoice tools: a product named by its SKU or name, an invoice by its number or draft number.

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

use super::{is, listing, money, one, request};
use crate::auth::entity::now;
use crate::auth::rest::{ApiError, ApiResult, AppContext, Input, Key};
use crate::billing::ids::Formats;
use crate::billing::invoice::{self, Action, Invoice, InvoiceStatus, Verb};
use crate::billing::payment;
use crate::billing::value::PaymentMethod;
use crate::booking::product::{self, Product};
use crate::booking::stock;
use crate::money::{Money, iso, to_micros};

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
pub struct SearchInvoices {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    pub status: Option<InvoiceStatus>,
}

/// An invoice as a model reads it; `number` once it is sent.
#[derive(Debug, Serialize, ToSchema)]
pub struct InvoiceSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft_number: Option<String>,
    pub status: InvoiceStatus,
    pub date: chrono::NaiveDate,
    pub due_date: chrono::NaiveDate,
    pub total: String,
    pub balance_due: String,
}

impl From<Invoice> for InvoiceSummary {
    fn from(invoice: Invoice) -> Self {
        InvoiceSummary {
            number: invoice.number.map(String::from),
            draft_number: invoice.draft_number.map(String::from),
            status: invoice.status,
            date: invoice.date,
            due_date: invoice.due_date,
            total: money(invoice.total, &invoice.currency),
            balance_due: money(invoice.balance_due, &invoice.currency),
        }
    }
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct RecordPayment {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    /// Its number or draft number, such as `INV-2026-0001`.
    pub invoice: String,
    /// In the invoice's currency, such as `"50.00"`.
    #[schema(value_type = String)]
    pub amount: Decimal,
    pub method: PaymentMethod,
}

#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum InvoiceAction {
    Send,
    Accept,
    Decline,
    Void,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct UpdateInvoice {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    pub invoice: String,
    pub action: InvoiceAction,
}

pub fn routes() -> OpenApiRouter<AppContext> {
    OpenApiRouter::new()
        .routes(routes!(search_products))
        .routes(routes!(search_invoices))
        .routes(routes!(record_payment))
        .routes(routes!(update_invoice))
}

/// Up to 20 products with the SKU or name given, and how many the tenant holds.
#[utoipa::path(post, path = "/tenants/{tenant_id}/tools/search_products", tag = "products", params(("tenant_id" = Uuid, Path)),
    request_body = SearchProducts, responses((status = 200, body = Vec<ProductSummary>)))]
async fn search_products(State(ctx): State<AppContext>, Input(search): Input<SearchProducts>) -> ApiResult<Json<Vec<ProductSummary>>> {
    let filter = [search.sku.map(|sku| is("sku", sku)), search.name.map(|name| is("name", name))].into_iter().flatten().collect::<Vec<_>>().join(" AND ");
    let found = product::list(State(ctx.clone()), Input(listing(search.tenant_id, &filter)?)).await?.items;
    futures_util::future::try_join_all(found.into_iter().map(|product| product_summary(&ctx, product))).await.map(Json)
}

/// Up to 20 invoices, newest first; in `status` when given.
#[utoipa::path(post, path = "/tenants/{tenant_id}/tools/search_invoices", tag = "invoices", params(("tenant_id" = Uuid, Path)),
    request_body = SearchInvoices, responses((status = 200, body = Vec<InvoiceSummary>)))]
async fn search_invoices(State(ctx): State<AppContext>, Input(search): Input<SearchInvoices>) -> ApiResult<Json<Vec<InvoiceSummary>>> {
    let filter = search.status.map(|status| is("status", status)).unwrap_or_default();
    let mut found = invoice::list(State(ctx), Input(listing(search.tenant_id, &filter)?)).await?.items;
    found.sort_by_key(|invoice| std::cmp::Reverse(invoice.id));
    Ok(Json(found.into_iter().map(InvoiceSummary::from).collect()))
}

/// Record a payment today on the invoice named; answers the invoice with what is still due.
#[utoipa::path(post, path = "/tenants/{tenant_id}/tools/record_payment", tag = "invoices", params(("tenant_id" = Uuid, Path)),
    request_body = RecordPayment, responses((status = 200, body = InvoiceSummary), (status = 400), (status = 404), (status = 409)))]
async fn record_payment(State(ctx): State<AppContext>, Extension(formats): Extension<Formats>, Input(pay): Input<RecordPayment>) -> ApiResult<Json<InvoiceSummary>> {
    let invoice = the_invoice(&ctx, pay.tenant_id, &pay.invoice).await?;
    let currency = iso::find(invoice.currency.as_ref()).ok_or(ApiError::BadRequest("the invoice's currency is unknown".into()))?;
    let amount = to_micros(&Money::from_decimal(pay.amount, currency)).map_err(|error| ApiError::BadRequest(format!("amount: {error}")))?;
    let payment = json!({"tenant_id": pay.tenant_id, "invoice_id": invoice.id, "date": now().date_naive(), "amount": amount, "method": pay.method, "status": "succeeded"});
    payment::create(State(ctx.clone()), Extension(formats), Input(request(payment)?)).await?;
    invoice::get(State(ctx), Input(Key::from((pay.tenant_id, invoice.id)))).await.map(InvoiceSummary::from).map(Json)
}

/// Send, accept, decline or void the invoice named.
#[utoipa::path(post, path = "/tenants/{tenant_id}/tools/update_invoice", tag = "invoices", params(("tenant_id" = Uuid, Path)),
    request_body = UpdateInvoice, responses((status = 200, body = InvoiceSummary), (status = 404), (status = 409)))]
async fn update_invoice(State(ctx): State<AppContext>, Extension(formats): Extension<Formats>, Input(update): Input<UpdateInvoice>) -> ApiResult<Json<InvoiceSummary>> {
    let invoice = the_invoice(&ctx, update.tenant_id, &update.invoice).await?;
    let verb = match update.action {
        InvoiceAction::Send => Verb::Send,
        InvoiceAction::Accept => Verb::Accept,
        InvoiceAction::Decline => Verb::Decline,
        InvoiceAction::Void => Verb::Void,
    };
    let action = Action { key: Key::from((update.tenant_id, invoice.id)), verb };
    invoice::act(State(ctx), Extension(formats), Input(action)).await.map(InvoiceSummary::from).map(Json)
}

/// The tenant's invoice whose number or draft number is `number`.
async fn the_invoice(ctx: &AppContext, tenant_id: Uuid, number: &str) -> ApiResult<Invoice> {
    let filter = format!("{} OR {}", is("number", number), is("draft_number", number));
    let found = invoice::list(State(ctx.clone()), Input(listing(tenant_id, &filter)?)).await?.items;
    one(found, "invoice", |invoice| invoice.date.to_string())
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
