//! The tenant's roles and the permits of its members and clients over HTTP. A call gives only grants the caller's
//! own grants cover.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Extension, Json};
use serde::Deserialize;
use utoipa::{Modify, OpenApi};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;
use validator::Validate;

use super::{Permit, Role, TenantError, Tenants};
use crate::auth::Grant;
use crate::auth::openapi::Granted;
use crate::auth::rest::{ApiError, AppContext, Input};

#[derive(Deserialize, Validate)]
struct TenantKey {
    tenant_id: Uuid,
}

#[derive(Deserialize, Validate)]
struct RoleKey {
    tenant_id: Uuid,
    name: String,
}

/// The only custom method here; the path segment is `:permit`.
#[derive(Deserialize)]
enum Verb {
    #[serde(rename = ":permit")]
    Permit,
}

#[derive(Deserialize, Validate)]
struct Permitted {
    tenant_id: Uuid,
    id: Uuid,
    #[serde(rename = "verb")]
    _verb: Verb,
    #[serde(flatten)]
    permit: Permit,
}

#[derive(OpenApi)]
#[openapi(paths(permit_member, permit_client))]
struct Permits;

/// The tenant routes, to be nested under a prefix such as `/api/v1`, each documented with its grants. `:permit` is
/// an AIP-136 custom method: wrap the app in `megh::booking::rewrite_aip_136`.
pub fn router() -> OpenApiRouter<AppContext> {
    let mut router = OpenApiRouter::with_openapi(Permits::openapi())
        .routes(routes!(list))
        .routes(routes!(put, delete))
        .route(
            "/tenants/{tenant_id}/members/{id}/{verb}",
            post(permit_member),
        )
        .route(
            "/tenants/{tenant_id}/clients/{id}/{verb}",
            post(permit_client),
        );
    Granted.modify(router.get_openapi_mut());
    router
}

/// Why a call is refused: it gives grants the caller does not hold, or the call itself failed.
#[derive(Debug, thiserror::Error)]
enum Refusal {
    #[error("not permitted")]
    Forbidden,
    #[error(transparent)]
    Api(#[from] ApiError),
}

impl From<TenantError> for Refusal {
    fn from(error: TenantError) -> Self {
        match error {
            TenantError::Database(error) => Self::Api(ApiError::Database(error)),
            TenantError::Lifecycle(error) => Self::Api(ApiError::BadRequest(error.to_string())),
        }
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        match self {
            Self::Forbidden => (StatusCode::FORBIDDEN, self.to_string()).into_response(),
            Self::Api(error) => error.into_response(),
        }
    }
}

type Result<T> = std::result::Result<T, Refusal>;

fn covering(held: &[Grant], given: &[String]) -> Result<()> {
    let given: Vec<Grant> = given.iter().map(Grant::new).collect();
    Grant::covered(held, &given)
        .then_some(())
        .ok_or(Refusal::Forbidden)
}

#[utoipa::path(
    get,
    path = "/tenants/{tenant_id}/roles",
    tag = "roles",
    params(("tenant_id" = Uuid, Path)),
    responses((status = 200, body = Vec<Role>)),
)]
async fn list(
    State(ctx): State<AppContext>,
    Input(key): Input<TenantKey>,
) -> Result<Json<Vec<Role>>> {
    Ok(Json(Tenants::new(ctx.pool).roles(key.tenant_id).await?))
}

/// Make the role or replace its grants; each must be covered by the caller's grants.
#[utoipa::path(
    put,
    path = "/tenants/{tenant_id}/roles/{name}",
    tag = "roles",
    params(("tenant_id" = Uuid, Path), ("name" = String, Path)),
    request_body = Role,
    responses((status = 200, body = Role), (status = 403)),
)]
async fn put(
    State(ctx): State<AppContext>,
    Extension(held): Extension<Vec<Grant>>,
    Input(role): Input<Role>,
) -> Result<Json<Role>> {
    covering(&held, &role.grants)?;
    Ok(Json(Tenants::new(ctx.pool).put_role(role).await?))
}

#[utoipa::path(
    delete,
    path = "/tenants/{tenant_id}/roles/{name}",
    tag = "roles",
    params(("tenant_id" = Uuid, Path), ("name" = String, Path)),
    responses((status = 200)),
)]
async fn delete(State(ctx): State<AppContext>, Input(key): Input<RoleKey>) -> Result<()> {
    Ok(Tenants::new(ctx.pool)
        .delete_role(key.tenant_id, &key.name)
        .await?)
}

/// Give a member a role and grants of its own; the role's grants and its own must be covered by the caller's.
#[utoipa::path(
    post,
    path = "/tenants/{tenant_id}/members/{id}:permit",
    tag = "roles",
    params(("tenant_id" = Uuid, Path), ("id" = Uuid, Path)),
    request_body = Permit,
    responses((status = 200), (status = 403), (status = 404)),
)]
async fn permit_member(
    State(ctx): State<AppContext>,
    Extension(held): Extension<Vec<Grant>>,
    Input(permitted): Input<Permitted>,
) -> Result<()> {
    let tenants = Tenants::new(ctx.pool);
    covered_permit(&tenants, &held, &permitted).await?;
    let found = tenants
        .permit_member(permitted.tenant_id, permitted.id, &permitted.permit)
        .await?;
    Ok(found.then_some(()).ok_or(ApiError::NotFound)?)
}

/// Give a client a role and grants of its own; the role's grants and its own must be covered by the caller's.
#[utoipa::path(
    post,
    path = "/tenants/{tenant_id}/clients/{id}:permit",
    tag = "roles",
    params(("tenant_id" = Uuid, Path), ("id" = Uuid, Path)),
    request_body = Permit,
    responses((status = 200), (status = 403), (status = 404)),
)]
async fn permit_client(
    State(ctx): State<AppContext>,
    Extension(held): Extension<Vec<Grant>>,
    Input(permitted): Input<Permitted>,
) -> Result<()> {
    let tenants = Tenants::new(ctx.pool);
    covered_permit(&tenants, &held, &permitted).await?;
    let found = tenants
        .permit_client(permitted.tenant_id, permitted.id, &permitted.permit)
        .await?;
    Ok(found.then_some(()).ok_or(ApiError::NotFound)?)
}

async fn covered_permit(tenants: &Tenants, held: &[Grant], permitted: &Permitted) -> Result<()> {
    let permit = &permitted.permit;
    let given = tenants
        .grants(permitted.tenant_id, Some(&permit.role), &permit.grants)
        .await?;
    covering(held, &given)
}
