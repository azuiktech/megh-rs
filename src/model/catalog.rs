//! Service and client views: the services offered, and a client found by email or phone.

use aip_160::{Comparator, Expression};
use axum::Json;
use axum::extract::State;
use futures_util::future::OptionFuture;
use futures_util::stream::{self, TryStreamExt};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;
use validator::Validate;

use super::appointment::{filter, restriction};
use crate::auth::rest::{ApiResult, AppContext, Input, ListRequest, MAX_PAGE_SIZE, PageRequest};
use crate::booking::client::{self, Client};
use crate::booking::service::{self, Service};

/// A service as a model reads it.
#[derive(Debug, Serialize, ToSchema)]
pub struct ServiceView {
    pub id: Uuid,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Such as `"50.00 USD"`.
    pub price: String,
}

impl From<Service> for ServiceView {
    fn from(service: Service) -> Self {
        let price = super::money(service.price, &service.currency);
        ServiceView { id: service.id, name: service.name.into(), description: service.description, price }
    }
}

/// A client found by an email or a phone; any of them, when both are given.
#[derive(Debug, Deserialize, Validate, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FindClient {
    #[param(ignore)]
    pub tenant_id: Uuid,
    pub email: Option<String>,
    pub phone: Option<String>,
}

/// A client as a model reads it.
#[derive(Debug, Serialize, ToSchema)]
pub struct ClientView {
    pub id: Uuid,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// The mobile phone, else the work phone, else the home phone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
}

impl From<Client> for ClientView {
    fn from(client: Client) -> Self {
        let contact = client.contact;
        let phone = contact.mobile_phone.or(contact.work_phone).or(contact.home_phone).map(String::from);
        ClientView { id: client.id, name: client.name.into(), email: contact.email.map(String::from), phone }
    }
}

/// The tenant of the path.
#[derive(Debug, Deserialize, Validate)]
pub struct Tenant {
    pub tenant_id: Uuid,
}

pub fn routes() -> OpenApiRouter<AppContext> {
    OpenApiRouter::new().routes(routes!(list_services)).routes(routes!(find_client))
}

/// Every service offered.
#[utoipa::path(
    get,
    path = "/tenants/{tenant_id}/services",
    tag = "services",
    params(("tenant_id" = Uuid, Path)),
    responses((status = 200, body = Vec<ServiceView>)),
)]
async fn list_services(State(ctx): State<AppContext>, Input(tenant): Input<Tenant>) -> ApiResult<Json<Vec<ServiceView>>> {
    let pages = stream::try_unfold(Some(None), move |token: Option<Option<String>>| {
        let page = token.map(|page_token| service::list(State(ctx.clone()), Input(every(tenant.tenant_id, page_token))));
        async move { OptionFuture::from(page).await.transpose().map(|page| page.map(|page| (page.items, page.next_page_token.map(Some)))) }
    });
    let services: Vec<Service> = pages.try_concat().await?;
    Ok(Json(services.into_iter().map(ServiceView::from).collect()))
}

/// The page `page_token` of every row, the largest page there is.
fn every(tenant_id: Uuid, page_token: Option<String>) -> ListRequest {
    ListRequest { tenant_id, filter: None, page: PageRequest { page_size: Some(MAX_PAGE_SIZE), page_token } }
}

/// The clients with this email or phone.
#[utoipa::path(
    get,
    path = "/tenants/{tenant_id}/clients",
    tag = "clients",
    params(("tenant_id" = Uuid, Path), FindClient),
    responses((status = 200, body = Vec<ClientView>)),
)]
async fn find_client(State(ctx): State<AppContext>, Input(find): Input<FindClient>) -> ApiResult<Json<Vec<ClientView>>> {
    let page = PageRequest { page_size: None, page_token: None };
    let request = ListRequest { tenant_id: find.tenant_id, filter: filter(any(&find).into_iter().collect()), page };
    let page = client::list(State(ctx), Input(request)).await?;
    Ok(Json(page.items.into_iter().map(ClientView::from).collect()))
}

/// `email = …` or any phone `= …`, of those given.
fn any(find: &FindClient) -> Option<Expression> {
    let email = find.email.clone().map(|email| restriction("email", Comparator::Equal, email));
    let phones = find.phone.iter().flat_map(|phone| ["mobile_phone", "work_phone", "home_phone"].map(|field| restriction(field, Comparator::Equal, phone.clone())));
    email.into_iter().chain(phones).reduce(|left, right| Expression::Or(Box::new(left), Box::new(right)))
}
