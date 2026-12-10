//! Booking tasks: an appointment booked or moved to the first open time in a window.

use axum::Json;
use axum::extract::State;
use chrono::{DateTime, FixedOffset, Utc};
use futures_util::future::OptionFuture;
use futures_util::stream::{self, TryStreamExt};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;
use validator::Validate;

use crate::auth::entity::now;
use crate::auth::rest::{ApiError, ApiResult, AppContext, Changes, Input, Key, PageRequest};
use crate::booking::appointment::{self, Appointment, Booking, Payment, Status};
use crate::booking::availability::{self, Availability, Client, Fields, Party, Placed};
use crate::booking::reservation::{self, Reserve};

/// `POST /tenants/{tenant_id}/tasks/book_appointment`: the first open time between `from` and `to`, held, then booked.
#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct BookAppointment {
    pub tenant_id: Uuid,
    pub client_id: Uuid,
    pub service_id: Uuid,
    pub from: DateTime<FixedOffset>,
    pub to: DateTime<FixedOffset>,
    /// One object per provider wanted, such as `{"id": …}` or `{"role": "hygienist"}`.
    #[serde(default)]
    #[schema(value_type = Vec<Object>)]
    pub providers: Vec<Fields>,
    pub payment: Payment,
}

/// `POST /tenants/{tenant_id}/tasks/reschedule_appointment`: the appointment moved to the first open time between `from` and `to`.
#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct RescheduleAppointment {
    pub tenant_id: Uuid,
    pub appointment_id: Uuid,
    pub from: DateTime<FixedOffset>,
    pub to: DateTime<FixedOffset>,
}

/// What a booking task answers.
#[derive(Debug, Serialize, ToSchema)]
pub struct Booked {
    pub appointment_id: Uuid,
    pub starts_at: DateTime<FixedOffset>,
    pub ends_at: DateTime<FixedOffset>,
    pub resource_id: Uuid,
    pub provider_ids: Vec<Uuid>,
}

impl From<Appointment> for Booked {
    fn from(appointment: Appointment) -> Self {
        Booked {
            appointment_id: appointment.id,
            starts_at: appointment.starts_at.fixed_offset(),
            ends_at: appointment.ends_at.fixed_offset(),
            resource_id: appointment.resource_id,
            provider_ids: appointment.provider_ids,
        }
    }
}

pub fn routes() -> OpenApiRouter<AppContext> {
    OpenApiRouter::new().routes(routes!(book_appointment)).routes(routes!(reschedule_appointment))
}

/// Book the first open time between `from` and `to`: search, hold, book. 409 when no time is open.
#[utoipa::path(
    post,
    path = "/tenants/{tenant_id}/tasks/book_appointment",
    tag = "appointments",
    params(("tenant_id" = Uuid, Path)),
    request_body = BookAppointment,
    responses((status = 200, body = Booked), (status = 400), (status = 409)),
)]
async fn book_appointment(State(ctx): State<AppContext>, Input(task): Input<BookAppointment>) -> ApiResult<Json<Booked>> {
    let party = Party { client: Client::Known { id: task.client_id }, service_id: task.service_id, providers: task.providers.clone(), resources: Vec::new() };
    let placed = first_open(&ctx, Window { tenant_id: task.tenant_id, from: task.from, to: task.to, party }).await?;
    let held = reservation::hold(State(ctx.clone()), Input(Reserve { tenant_id: task.tenant_id, parties: vec![placed.clone()] })).await?;
    let booking = Booking { appointment: appointment(&task, &placed), reservation_id: Some(held.id) };
    appointment::create(State(ctx), Input(booking)).await.map(Booked::from).map(Json)
}

/// Move the appointment to the first open time between `from` and `to`: get, search, move. 409 when no time is open.
#[utoipa::path(
    post,
    path = "/tenants/{tenant_id}/tasks/reschedule_appointment",
    tag = "appointments",
    params(("tenant_id" = Uuid, Path)),
    request_body = RescheduleAppointment,
    responses((status = 200, body = Booked), (status = 400), (status = 404), (status = 409)),
)]
async fn reschedule_appointment(State(ctx): State<AppContext>, Input(task): Input<RescheduleAppointment>) -> ApiResult<Json<Booked>> {
    let current = appointment::get(State(ctx.clone()), Input(Key::from((task.tenant_id, task.appointment_id)))).await?;
    let party = Party { client: Client::Known { id: current.client_id }, service_id: current.service_id, providers: Vec::new(), resources: Vec::new() };
    let placed = first_open(&ctx, Window { tenant_id: task.tenant_id, from: task.from, to: task.to, party }).await?;
    let changes = serde_json::to_value(Move::from(&placed)).map_err(|error| ApiError::BadRequest(error.to_string()))?;
    let changes = Changes { key: Key::from((task.tenant_id, task.appointment_id)), changes: changes.as_object().cloned().unwrap_or_default() };
    appointment::patch(State(ctx), Input(changes)).await.map(Booked::from).map(Json)
}

/// The fields of an appointment a move changes.
#[derive(Serialize)]
struct Move {
    starts_at: DateTime<FixedOffset>,
    ends_at: DateTime<FixedOffset>,
    resource_id: Uuid,
    provider_ids: Vec<Uuid>,
}

impl From<&Placed> for Move {
    fn from(placed: &Placed) -> Self {
        Move { starts_at: placed.starts_at, ends_at: placed.ends_at, resource_id: room(placed), provider_ids: providers(placed) }
    }
}

fn room(placed: &Placed) -> Uuid {
    placed.resources.first().map(|resource| resource.id).unwrap_or_default()
}

fn providers(placed: &Placed) -> Vec<Uuid> {
    placed.providers.iter().map(|provider| provider.id).collect()
}

/// One party's search between `from` and `to`.
#[derive(Clone)]
struct Window {
    tenant_id: Uuid,
    from: DateTime<FixedOffset>,
    to: DateTime<FixedOffset>,
    party: Party,
}

impl Window {
    /// The search from the page `page_token` on, one slot a page.
    fn search(&self, page_token: Option<String>) -> Availability {
        Availability {
            tenant_id: self.tenant_id,
            from: self.from,
            to: self.to,
            parties: vec![self.party.clone()],
            service_gap: Default::default(),
            client_gap: Default::default(),
            page: PageRequest { page_size: Some(1), page_token },
        }
    }
}

/// The party placed at the first open time in `window`, following the search's pages; a conflict when there is none.
async fn first_open(ctx: &AppContext, window: Window) -> ApiResult<Placed> {
    let pages = stream::try_unfold(Some(None), move |token: Option<Option<String>>| {
        let request = token.map(|token| window.search(token));
        let ctx = ctx.clone();
        async move { OptionFuture::from(request.map(|request| page(ctx, request))).await.transpose() }
    });
    let slots = pages.map_ok(|items| stream::iter(items.into_iter().map(Ok::<_, ApiError>))).try_flatten();
    let slot = Box::pin(slots).try_next().await?;
    slot.and_then(|slot| slot.parties.into_iter().next()).ok_or_else(|| ApiError::Conflict("no open time between from and to".into()))
}

/// One page of open slots, and the token of the next page if there is one.
async fn page(ctx: AppContext, request: Availability) -> ApiResult<(Vec<availability::Slot>, Option<Option<String>>)> {
    let found = availability::search(State(ctx), Input(request)).await?;
    Ok((found.items, found.next_page_token.map(Some)))
}

/// The appointment `task` books at the time `placed` gives.
fn appointment(task: &BookAppointment, placed: &Placed) -> Appointment {
    Appointment {
        tenant_id: task.tenant_id,
        id: Uuid::now_v7(),
        client_id: task.client_id,
        service_id: task.service_id,
        resource_id: room(placed),
        provider_ids: providers(placed),
        starts_at: placed.starts_at.with_timezone(&Utc),
        ends_at: placed.ends_at.with_timezone(&Utc),
        status: Status::Booked,
        note: String::new(),
        payment: task.payment.clone(),
        products: Vec::new(),
        booked_at: now(),
        attributes: Default::default(),
        created_at: now(),
        updated_at: None,
        deleted_at: None,
    }
}
