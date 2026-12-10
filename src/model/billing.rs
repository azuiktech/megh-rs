//! Invoice view: an invoice's state and amounts, as money.

use axum::Json;
use axum::extract::State;
use chrono::NaiveDate;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::auth::rest::{ApiResult, AppContext, Input, Key};
use crate::billing::invoice::{self, Invoice, InvoiceStatus};

/// An invoice as a model reads it; amounts such as `"120.00 USD"`.
#[derive(Debug, Serialize, ToSchema)]
pub struct InvoiceView {
    pub id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
    pub status: InvoiceStatus,
    pub date: NaiveDate,
    pub due_date: NaiveDate,
    pub total: String,
    pub amount_paid: String,
    pub balance_due: String,
}

impl From<Invoice> for InvoiceView {
    fn from(invoice: Invoice) -> Self {
        let money = |micros| super::money(micros, &invoice.currency);
        InvoiceView {
            id: invoice.id,
            number: invoice.number.clone().map(String::from),
            status: invoice.status.clone(),
            date: invoice.date,
            due_date: invoice.due_date,
            total: money(invoice.total),
            amount_paid: money(invoice.amount_paid),
            balance_due: money(invoice.balance_due),
        }
    }
}

pub fn routes() -> OpenApiRouter<AppContext> {
    OpenApiRouter::new().routes(routes!(get_invoice))
}

/// The invoice.
#[utoipa::path(
    get,
    path = "/tenants/{tenant_id}/invoices/{id}",
    tag = "invoices",
    params(("tenant_id" = Uuid, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = InvoiceView), (status = 404)),
)]
async fn get_invoice(State(ctx): State<AppContext>, Input(key): Input<Key>) -> ApiResult<Json<InvoiceView>> {
    invoice::get(State(ctx), Input(key)).await.map(InvoiceView::from).map(Json)
}
