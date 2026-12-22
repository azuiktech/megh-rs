//! Client tools: clients found by the words of their names, email or phone; a client named by its fields, as the tenant's client identity says.

use axum::Json;
use axum::extract::State;
use itertools::Itertools;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;
use validator::Validate;

use super::{ClientKey, clients, listing, one, request, words};
use crate::auth::rest::{ApiError, ApiResult, AppContext, Changes, Input, Key};
use crate::booking::client::{self, Client};
use crate::booking::value::Attributes;

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct FindClient {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    /// Words each found, in any case, in the first or last name, the email or a phone, such as `"ada lovelace"`.
    pub text: Option<String>,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct SaveClient {
    #[schema(ignore)]
    pub tenant_id: Uuid,
    pub client: ClientKey,
    /// The fields to set.
    pub changes: ClientKey,
}

/// A client as a model reads it.
#[derive(Debug, Serialize, ToSchema)]
pub struct ClientSummary {
    pub first_name: String,
    pub last_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    #[schema(value_type = Object)]
    pub attributes: Attributes,
}

impl From<Client> for ClientSummary {
    fn from(client: Client) -> Self {
        let contact = client.contact;
        ClientSummary {
            first_name: client.first_name.to_string(),
            last_name: client.last_name.to_string(),
            email: contact.email.map(|email| email.to_string()),
            phone: contact
                .mobile_phone
                .or(contact.work_phone)
                .or(contact.home_phone)
                .map(|phone| phone.to_string()),
            attributes: client.attributes,
        }
    }
}

pub fn routes() -> OpenApiRouter<AppContext> {
    OpenApiRouter::new()
        .routes(routes!(find_client))
        .routes(routes!(save_client))
}

/// Up to 20 clients with every word of the text.
#[utoipa::path(post, path = "/tools/find_client", tag = "clients",
    request_body = FindClient, responses((status = 200, body = Vec<ClientSummary>), (status = 400)))]
async fn find_client(
    State(ctx): State<AppContext>,
    Input(find): Input<FindClient>,
) -> ApiResult<Json<Vec<ClientSummary>>> {
    let filter = words(
        &find.text,
        &[
            "first_name",
            "last_name",
            "email",
            "mobile_phone",
            "work_phone",
            "home_phone",
        ],
    );
    let found = client::list(State(ctx.clone()), Input(listing(find.tenant_id, &filter)?))
        .await?
        .items;
    Ok(Json(found.into_iter().map(ClientSummary::from).collect()))
}

/// Set the fields of the one client named, or add the client when none is; several named change nothing.
#[utoipa::path(post, path = "/tools/save_client", tag = "clients",
    request_body = SaveClient, responses((status = 200, body = ClientSummary), (status = 400), (status = 409)))]
async fn save_client(
    State(ctx): State<AppContext>,
    Input(save): Input<SaveClient>,
) -> ApiResult<Json<ClientSummary>> {
    let found = clients(&ctx, save.tenant_id, &save.client).await?;
    let saved = match one(found, "client", |client| {
        format!("{} {}", client.first_name, client.last_name)
    }) {
        Ok(client) => change(&ctx, client, &save.changes).await,
        Err(ApiError::NotFound) => add(&ctx, save.tenant_id, &save.client, &save.changes).await,
        Err(error) => Err(error),
    }?;
    Ok(Json(ClientSummary::from(saved)))
}

async fn change(ctx: &AppContext, client: Client, changes: &ClientKey) -> ApiResult<Client> {
    let mut fields = columns(changes);
    let first = changes
        .first_name
        .clone()
        .unwrap_or_else(|| client.first_name.to_string());
    let last = changes
        .last_name
        .clone()
        .unwrap_or_else(|| client.last_name.to_string());
    fields.insert("name".into(), json!(format!("{first} {last}")));
    client::patch(
        State(ctx.clone()),
        Input(Changes {
            key: Key::from((client.tenant_id, client.id)),
            changes: fields,
        }),
    )
    .await
}

async fn add(
    ctx: &AppContext,
    tenant_id: Uuid,
    key: &ClientKey,
    changes: &ClientKey,
) -> ApiResult<Client> {
    let mut fields = columns(key);
    fields.extend(columns(changes));
    let name = [
        changes.first_name.as_ref().or(key.first_name.as_ref()),
        changes.last_name.as_ref().or(key.last_name.as_ref()),
    ]
    .into_iter()
    .flatten()
    .join(" ");
    fields.extend([
        ("tenant_id".to_string(), json!(tenant_id)),
        ("name".to_string(), json!(name)),
    ]);
    client::create(State(ctx.clone()), Input(request(Value::Object(fields))?)).await
}

/// The client's columns the key gives; its phone is the mobile phone.
fn columns(key: &ClientKey) -> Map<String, Value> {
    let fields = [
        ("first_name", json!(key.first_name)),
        ("last_name", json!(key.last_name)),
        ("email", json!(key.email)),
        ("mobile_phone", json!(key.phone)),
        ("birth_date", json!(key.birth_date)),
    ];
    fields
        .into_iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(field, value)| (field.to_string(), value))
        .collect()
}
