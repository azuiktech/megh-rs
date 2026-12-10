//! Appointment views: get, cancel and list, with only what a model needs and plain list parameters.

use aip_160::{Comparator, Expression, Filter, Restriction, Value};
use axum::Json;
use axum::extract::State;
use chrono::{DateTime, FixedOffset, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;
use validator::Validate;

use crate::auth::rest::{ApiResult, AppContext, Input, Key, ListRequest, PageRequest};
use crate::booking::appointment::{self, Appointment, Status};

/// An appointment as a model reads it.
#[derive(Debug, Serialize, ToSchema)]
pub struct AppointmentView {
    pub id: Uuid,
    pub client_id: Uuid,
    pub service_id: Uuid,
    pub resource_id: Uuid,
    pub provider_ids: Vec<Uuid>,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub status: Status,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

impl From<Appointment> for AppointmentView {
    fn from(appointment: Appointment) -> Self {
        let Appointment { id, client_id, service_id, resource_id, provider_ids, starts_at, ends_at, status, note, .. } = appointment;
        AppointmentView { id, client_id, service_id, resource_id, provider_ids, starts_at, ends_at, status, note }
    }
}

/// The appointments of a client, or starting between `from` and `to`, a page at a time.
#[derive(Debug, Deserialize, Validate, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListAppointments {
    #[param(ignore)]
    pub tenant_id: Uuid,
    pub client_id: Option<Uuid>,
    pub from: Option<DateTime<FixedOffset>>,
    pub to: Option<DateTime<FixedOffset>>,
    pub page_token: Option<String>,
}

/// A page of appointments.
#[derive(Debug, Serialize, ToSchema)]
pub struct Appointments {
    pub appointments: Vec<AppointmentView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page_token: Option<String>,
}

pub fn routes() -> OpenApiRouter<AppContext> {
    OpenApiRouter::new().routes(routes!(get_appointment, cancel_appointment)).routes(routes!(list_appointments))
}

/// The appointment.
#[utoipa::path(
    get,
    path = "/tenants/{tenant_id}/appointments/{id}",
    tag = "appointments",
    params(("tenant_id" = Uuid, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = AppointmentView), (status = 404)),
)]
async fn get_appointment(State(ctx): State<AppContext>, Input(key): Input<Key>) -> ApiResult<Json<AppointmentView>> {
    appointment::get(State(ctx), Input(key)).await.map(AppointmentView::from).map(Json)
}

/// Cancel the appointment; its places are given back.
#[utoipa::path(
    delete,
    path = "/tenants/{tenant_id}/appointments/{id}",
    tag = "appointments",
    params(("tenant_id" = Uuid, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = AppointmentView), (status = 404), (status = 409)),
)]
async fn cancel_appointment(State(ctx): State<AppContext>, Input(key): Input<Key>) -> ApiResult<Json<AppointmentView>> {
    appointment::delete(State(ctx), Input(key)).await.map(AppointmentView::from).map(Json)
}

/// The appointments of `client_id`, or starting from `from` and before `to`; every parameter is optional.
#[utoipa::path(
    get,
    path = "/tenants/{tenant_id}/appointments",
    tag = "appointments",
    params(("tenant_id" = Uuid, Path), ListAppointments),
    responses((status = 200, body = Appointments)),
)]
async fn list_appointments(State(ctx): State<AppContext>, Input(list): Input<ListAppointments>) -> ApiResult<Json<Appointments>> {
    let page = PageRequest { page_size: None, page_token: list.page_token.clone() };
    let request = ListRequest { tenant_id: list.tenant_id, filter: filter(restrictions(&list)), page };
    let page = appointment::list(State(ctx), Input(request)).await?;
    Ok(Json(Appointments { appointments: page.items.into_iter().map(AppointmentView::from).collect(), next_page_token: page.next_page_token }))
}

fn restrictions(list: &ListAppointments) -> Vec<Expression> {
    [
        list.client_id.map(|id| restriction("client_id", Comparator::Equal, id.to_string())),
        list.from.map(|from| restriction("starts_at", Comparator::GreaterThanOrEqual, from.to_rfc3339())),
        list.to.map(|to| restriction("starts_at", Comparator::LessThan, to.to_rfc3339())),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// `field comparator "value"`.
pub(crate) fn restriction(field: &str, comparator: Comparator, value: String) -> Expression {
    Expression::Restriction(Restriction { field: field.into(), comparator, value: Value::String(value) })
}

/// The expressions joined by `AND`; none when there are none.
pub(crate) fn filter(expressions: Vec<Expression>) -> Option<Filter> {
    expressions.into_iter().reduce(|left, right| Expression::And(Box::new(left), Box::new(right))).map(|expression| Filter { expression })
}
