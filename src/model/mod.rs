//! megh's model tools (docs/TPD-model-tools.md): `POST /tools/{name}`, each one request projected onto existing
//! operations and its answer projected from theirs. No tool takes or answers an id; the tenant is in the mount.

mod billing;
mod booking;
mod clients;
mod trades;

use axum::extract::State;
use chrono::NaiveDate;
use itertools::Itertools;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use uuid::Uuid;

use crate::auth::rest::{ApiError, ApiResult, AppContext, Input};
use crate::billing::value::{Currency, Micros};
use crate::booking::client::{self, Client};
use crate::tenant::model::{ClientField, ClientIdentity, client_identity};

/// The most rows a lookup or a search answers.
const FOUND: u16 = 20;

/// megh's model tools, each named as its function. An app nests them under `/tenants/{tenant_id}`.
pub fn router() -> OpenApiRouter<AppContext> {
    booking::routes()
        .merge(clients::routes())
        .merge(billing::routes())
        .merge(trades::routes())
}

/// A client named by its fields; the tenant's client identity says which fields name one.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct ClientKey {
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub email: Option<String>,
    /// Any of the client's phones.
    pub phone: Option<String>,
    pub birth_date: Option<NaiveDate>,
}

impl ClientKey {
    fn clause(&self, field: ClientField) -> Option<String> {
        match field {
            ClientField::FirstName => self
                .first_name
                .as_ref()
                .map(|value| is("first_name", value)),
            ClientField::LastName => self.last_name.as_ref().map(|value| is("last_name", value)),
            ClientField::Email => self.email.as_ref().map(|value| is("email", value)),
            ClientField::Phone => self.phone.as_ref().map(|value| {
                format!(
                    "({})",
                    ["mobile_phone", "work_phone", "home_phone"]
                        .map(|field| is(field, value))
                        .join(" OR ")
                )
            }),
            ClientField::BirthDate => self.birth_date.map(|value| is("birth_date", value)),
        }
    }

    /// The filter of the first field set the key gives in full.
    fn filter(&self, identity: &ClientIdentity) -> ApiResult<String> {
        let given = |set: &Vec<ClientField>| {
            set.iter()
                .map(|field| self.clause(*field))
                .collect::<Option<Vec<_>>>()
        };
        let sets = || {
            identity
                .0
                .iter()
                .map(|set| {
                    set.iter()
                        .map(|field| json!(field).as_str().unwrap_or_default().to_string())
                        .join(" and ")
                })
                .join(", or ")
        };
        identity
            .0
            .iter()
            .find_map(given)
            .map(|clauses| clauses.join(" AND "))
            .ok_or_else(|| ApiError::BadRequest(format!("name the client by {}", sets())))
    }
}

/// The tenant's clients the key names.
async fn clients(ctx: &AppContext, tenant_id: Uuid, key: &ClientKey) -> ApiResult<Vec<Client>> {
    let filter = key.filter(&client_identity(&ctx.pool, tenant_id).await?)?;
    Ok(
        client::list(State(ctx.clone()), Input(listing(tenant_id, &filter)?))
            .await?
            .items,
    )
}

/// Each word of `text` somewhere in one of `fields`, in any case: `(name = "*oil*" OR sku = "*oil*") AND …`.
pub(super) fn words(text: &Option<String>, fields: &[&str]) -> String {
    let word = |word: &str| {
        format!(
            "({})",
            fields
                .iter()
                .map(|field| is(field, format!("*{word}*")))
                .collect::<Vec<_>>()
                .join(" OR ")
        )
    };
    text.iter()
        .flat_map(|text| text.split_whitespace())
        .map(word)
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// The one client the key names.
async fn the_client(ctx: &AppContext, tenant_id: Uuid, key: &ClientKey) -> ApiResult<Client> {
    one(clients(ctx, tenant_id, key).await?, "client", |client| {
        format!("{} {}", client.first_name, client.last_name)
    })
}

/// `field = "value"`, in an AIP-160 filter.
fn is(field: &str, value: impl serde::Serialize) -> String {
    format!("{field} = {}", json!(value))
}

/// A list call: up to 20 of the tenant's rows that `filter` matches.
fn listing<T: DeserializeOwned>(tenant_id: Uuid, filter: &str) -> ApiResult<T> {
    request(json!({"tenant_id": tenant_id, "filter": filter, "page_size": FOUND}))
}

/// An operation's input, as its JSON.
fn request<T: DeserializeOwned>(value: Value) -> ApiResult<T> {
    serde_json::from_value(value).map_err(|error| ApiError::BadRequest(error.to_string()))
}

/// The one row found: none is a 404, several a 409 listing them, as `label` names each.
fn one<T>(found: Vec<T>, what: &str, label: impl Fn(&T) -> String) -> ApiResult<T> {
    match <[T; 1]>::try_from(found) {
        Ok([row]) => Ok(row),
        Err(found) if found.is_empty() => Err(ApiError::NotFound),
        Err(found) => Err(ApiError::Conflict(format!(
            "several {what}s match, name one by more fields: {}",
            found.iter().map(label).join("; ")
        ))),
    }
}

/// `"50.00 USD"`: the amount in the currency's own decimals, then its code.
fn money(micros: Micros, currency: &Currency) -> String {
    let money = crate::money::from_micros(micros.into(), currency.as_ref())
        .expect("a Currency is an ISO 4217 code");
    format!(
        "{:.*} {}",
        money.currency().exponent as usize,
        money.amount(),
        money.currency().iso_alpha_code
    )
}

/// `amount` of the currency in millionths, as megh stores it.
fn micros(amount: rust_decimal::Decimal, currency: &Currency) -> ApiResult<i64> {
    let currency = crate::money::iso::find(currency.as_ref())
        .ok_or_else(|| ApiError::BadRequest(format!("{} is not a currency", currency.as_ref())))?;
    crate::money::to_micros(&crate::money::Money::from_decimal(amount, currency))
        .map_err(|error| ApiError::BadRequest(format!("amount: {error}")))
}
