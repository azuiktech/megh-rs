//! Appointment tools: a service named by its name, a client by its fields, an appointment by its client and start.

use axum::Json;
use axum::extract::State;
use chrono::{DateTime, FixedOffset, Offset, Utc};
use futures_util::future::OptionFuture;
use futures_util::stream::{self, StreamExt, TryStreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;
use validator::Validate;

use super::{ClientKey, is, listing, one, request, the_client};
use crate::auth::rest::{ApiError, ApiResult, AppContext, Changes, Input, Key};
use crate::booking::appointment::{self, Action, Appointment, Status, Verb};
use crate::booking::availability::{self, Client, Party, Placed, Slot};
use crate::booking::reservation::{self, Reserve};
use crate::booking::service::{self, Service};
use crate::booking::value::Attributes;

/// The most open times `find_open_times` answers.
const OPEN_TIMES: usize = 10;

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct FindOpenTimes {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    /// The service's name, such as `Float`.
    pub service: String,
    pub from: DateTime<FixedOffset>,
    pub to: DateTime<FixedOffset>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct OpenTime {
    pub starts_at: DateTime<FixedOffset>,
    pub ends_at: DateTime<FixedOffset>,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct BookAppointment {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    pub client: ClientKey,
    pub service: String,
    pub from: DateTime<FixedOffset>,
    pub to: DateTime<FixedOffset>,
    /// Such as `card` or `cash`.
    pub payment_method: String,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct RescheduleAppointment {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    pub client: ClientKey,
    /// When the appointment starts now.
    pub starts_at: DateTime<FixedOffset>,
    pub from: DateTime<FixedOffset>,
    pub to: DateTime<FixedOffset>,
}

#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NewStatus {
    Confirmed,
    Completed,
    Cancelled,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct UpdateAppointment {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    pub client: ClientKey,
    pub starts_at: DateTime<FixedOffset>,
    pub status: NewStatus,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct SearchAppointments {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    pub client: ClientKey,
    pub from: Option<DateTime<FixedOffset>>,
    pub to: Option<DateTime<FixedOffset>>,
}

/// An appointment as a model reads it.
#[derive(Debug, Serialize, ToSchema)]
pub struct Booked {
    pub starts_at: DateTime<FixedOffset>,
    pub ends_at: DateTime<FixedOffset>,
    pub status: Status,
    #[schema(value_type = Object)]
    pub attributes: Attributes,
}

pub fn routes() -> OpenApiRouter<AppContext> {
    OpenApiRouter::new()
        .routes(routes!(find_open_times))
        .routes(routes!(book_appointment))
        .routes(routes!(reschedule_appointment))
        .routes(routes!(update_appointment))
        .routes(routes!(search_appointments))
}

/// Up to 10 open times of the service between `from` and `to`.
#[utoipa::path(post, path = "/tools/find_open_times", tag = "appointments",
    request_body = FindOpenTimes, responses((status = 200, body = Vec<OpenTime>), (status = 404)))]
async fn find_open_times(
    State(ctx): State<AppContext>,
    Input(find): Input<FindOpenTimes>,
) -> ApiResult<Json<Vec<OpenTime>>> {
    let service = the_service(&ctx, find.tenant_id, &find.service).await?;
    let party = Party {
        client: Client::Unknown {
            tag: "client".into(),
        },
        service_id: service.id,
        providers: Vec::new(),
        resources: Vec::new(),
    };
    let open = open_times(
        &ctx,
        search(find.tenant_id, party, find.from, find.to),
        OPEN_TIMES,
    )
    .await?;
    let offset = find.from.offset();
    Ok(Json(
        open.iter()
            .map(|placed| OpenTime {
                starts_at: placed.starts_at.with_timezone(offset),
                ends_at: placed.ends_at.with_timezone(offset),
            })
            .collect(),
    ))
}

/// Book the client at the service's first open time between `from` and `to`.
#[utoipa::path(post, path = "/tools/book_appointment", tag = "appointments",
    request_body = BookAppointment, responses((status = 200, body = Booked), (status = 400), (status = 404), (status = 409)))]
async fn book_appointment(
    State(ctx): State<AppContext>,
    Input(book): Input<BookAppointment>,
) -> ApiResult<Json<Booked>> {
    let client = the_client(&ctx, book.tenant_id, &book.client).await?;
    let service = the_service(&ctx, book.tenant_id, &book.service).await?;
    let placed = first_open(
        &ctx,
        book.tenant_id,
        client.id,
        service.id,
        (book.from, book.to),
    )
    .await?;
    let held = reservation::hold(
        State(ctx.clone()),
        Input(Reserve {
            tenant_id: book.tenant_id,
            parties: vec![placed.clone()],
        }),
    )
    .await?;
    let mut booking = moved(&placed);
    booking.extend(
        [
            ("tenant_id", json!(book.tenant_id)),
            ("client_id", json!(client.id)),
            ("service_id", json!(service.id)),
            ("status", json!("booked")),
            (
                "payment",
                json!({"payer_id": client.id, "method": book.payment_method}),
            ),
            ("reservation_id", json!(held.id)),
        ]
        .map(|(field, value)| (field.to_string(), value)),
    );
    appointment::create(State(ctx), Input(request(Value::Object(booking))?))
        .await
        .map(|booked| shown(booked, book.from.offset()))
}

/// Move the client's appointment that starts at `starts_at` to the first open time between `from` and `to`.
#[utoipa::path(post, path = "/tools/reschedule_appointment", tag = "appointments",
    request_body = RescheduleAppointment, responses((status = 200, body = Booked), (status = 400), (status = 404), (status = 409)))]
async fn reschedule_appointment(
    State(ctx): State<AppContext>,
    Input(reschedule): Input<RescheduleAppointment>,
) -> ApiResult<Json<Booked>> {
    let current = the_appointment(
        &ctx,
        reschedule.tenant_id,
        &reschedule.client,
        reschedule.starts_at,
    )
    .await?;
    let placed = first_open(
        &ctx,
        reschedule.tenant_id,
        current.client_id,
        current.service_id,
        (reschedule.from, reschedule.to),
    )
    .await?;
    let changes = Changes {
        key: Key::from((reschedule.tenant_id, current.id)),
        changes: moved(&placed),
    };
    appointment::patch(State(ctx), Input(changes))
        .await
        .map(|moved| shown(moved, reschedule.from.offset()))
}

/// Confirm, complete or cancel the client's appointment that starts at `starts_at`.
#[utoipa::path(post, path = "/tools/update_appointment", tag = "appointments",
    request_body = UpdateAppointment, responses((status = 200, body = Booked), (status = 400), (status = 404), (status = 409)))]
async fn update_appointment(
    State(ctx): State<AppContext>,
    Input(update): Input<UpdateAppointment>,
) -> ApiResult<Json<Booked>> {
    let current = the_appointment(&ctx, update.tenant_id, &update.client, update.starts_at).await?;
    let key = || Key::from((update.tenant_id, current.id));
    let act = |verb| {
        appointment::act(
            State(ctx.clone()),
            Input(Action {
                key: key(),
                verb,
                payment: None,
            }),
        )
    };
    let changed = match update.status {
        NewStatus::Confirmed => act(Verb::Confirm).await,
        NewStatus::Completed => act(Verb::Complete).await,
        NewStatus::Cancelled => appointment::delete(State(ctx.clone()), Input(key())).await,
    }?;
    Ok(shown(changed, update.starts_at.offset()))
}

/// The client's appointments, in time order; between `from` and `to` when given.
#[utoipa::path(post, path = "/tools/search_appointments", tag = "appointments",
    request_body = SearchAppointments, responses((status = 200, body = Vec<Booked>), (status = 400), (status = 404), (status = 409)))]
async fn search_appointments(
    State(ctx): State<AppContext>,
    Input(search): Input<SearchAppointments>,
) -> ApiResult<Json<Vec<Booked>>> {
    let client = the_client(&ctx, search.tenant_id, &search.client).await?;
    let window = [
        search
            .from
            .map(|from| format!("starts_at >= {}", json!(from))),
        search.to.map(|to| format!("starts_at < {}", json!(to))),
    ];
    let filter = [Some(is("client_id", client.id))]
        .into_iter()
        .chain(window)
        .flatten()
        .collect::<Vec<_>>()
        .join(" AND ");
    let mut found = appointment::list(
        State(ctx.clone()),
        Input(listing(search.tenant_id, &filter)?),
    )
    .await?
    .items;
    found.sort_by_key(|appointment| appointment.starts_at);
    let offset = search.from.map_or(Utc.fix(), |from| *from.offset());
    Ok(Json(
        found
            .into_iter()
            .map(|appointment| shown(appointment, &offset).0)
            .collect(),
    ))
}

/// The tenant's service named `name`.
async fn the_service(ctx: &AppContext, tenant_id: Uuid, name: &str) -> ApiResult<Service> {
    let found = service::list(
        State(ctx.clone()),
        Input(listing(tenant_id, &is("name", name))?),
    )
    .await?
    .items;
    one(found, "service", |service| service.name.to_string())
}

/// The client's appointment, not cancelled, that starts at `starts_at`.
async fn the_appointment(
    ctx: &AppContext,
    tenant_id: Uuid,
    client: &ClientKey,
    starts_at: DateTime<FixedOffset>,
) -> ApiResult<Appointment> {
    let client = the_client(ctx, tenant_id, client).await?;
    let filter = format!(
        "{} AND {} AND status != \"cancelled\"",
        is("client_id", client.id),
        is("starts_at", starts_at)
    );
    let found = appointment::list(State(ctx.clone()), Input(listing(tenant_id, &filter)?))
        .await?
        .items;
    one(found, "appointment", |appointment| {
        appointment.starts_at.to_string()
    })
}

/// A `slots:search` of one party between `from` and `to`.
fn search(
    tenant_id: Uuid,
    party: Party,
    from: DateTime<FixedOffset>,
    to: DateTime<FixedOffset>,
) -> Value {
    json!({"tenant_id": tenant_id, "from": from, "to": to, "parties": [party], "page_size": OPEN_TIMES})
}

/// The client placed at the service's first open time in the window; a conflict when there is none.
async fn first_open(
    ctx: &AppContext,
    tenant_id: Uuid,
    client_id: Uuid,
    service_id: Uuid,
    (from, to): (DateTime<FixedOffset>, DateTime<FixedOffset>),
) -> ApiResult<Placed> {
    let party = Party {
        client: Client::Known { id: client_id },
        service_id,
        providers: Vec::new(),
        resources: Vec::new(),
    };
    let open = open_times(ctx, search(tenant_id, party, from, to), 1).await?;
    open.into_iter().next().ok_or_else(|| {
        ApiError::Conflict(format!(
            "no open time between {from} and {to}; find_open_times finds one"
        ))
    })
}

/// Up to `wanted` open times, following the search's pages.
async fn open_times(ctx: &AppContext, search: Value, wanted: usize) -> ApiResult<Vec<Placed>> {
    let pages = stream::try_unfold(Some(None), move |token: Option<Option<String>>| {
        let next = token.map(|token| page(ctx.clone(), search.clone(), token));
        async move { OptionFuture::from(next).await.transpose() }
    });
    let slots = pages
        .map_ok(|slots| stream::iter(slots.into_iter().map(Ok::<_, ApiError>)))
        .try_flatten();
    slots
        .take(wanted)
        .map_ok(|slot| slot.parties.into_iter().next())
        .try_filter_map(|placed| async move { Ok(placed) })
        .try_collect()
        .await
}

/// One page of open times, and the token of the next if there is one.
async fn page(
    ctx: AppContext,
    mut search: Value,
    token: Option<String>,
) -> ApiResult<(Vec<Slot>, Option<Option<String>>)> {
    search["page_token"] = json!(token);
    let found = availability::search(State(ctx), Input(request(search)?)).await?;
    Ok((found.items, found.next_page_token.map(Some)))
}

/// The fields of an appointment the open time sets.
fn moved(placed: &Placed) -> Map<String, Value> {
    let room = placed.resources.first().map(|resource| resource.id);
    let providers: Vec<Uuid> = placed
        .providers
        .iter()
        .map(|provider| provider.id)
        .collect();
    [
        ("starts_at", json!(placed.starts_at)),
        ("ends_at", json!(placed.ends_at)),
        ("resource_id", json!(room)),
        ("provider_ids", json!(providers)),
    ]
    .map(|(field, value)| (field.to_string(), value))
    .into_iter()
    .collect()
}

/// The appointment, its times in `offset`.
fn shown(appointment: Appointment, offset: &FixedOffset) -> Json<Booked> {
    Json(Booked {
        starts_at: appointment.starts_at.with_timezone(offset),
        ends_at: appointment.ends_at.with_timezone(offset),
        status: appointment.status,
        attributes: appointment.attributes,
    })
}
