//! Tenant entity.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::Json;
use uuid::Uuid;

use crate::Db;

use crate::booking::value::{Address, Contact};

/// Tenant stored in table `tenants`: the partition every other row belongs to.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, sqlx::FromRow)]
pub struct Tenant {
    pub id: Uuid,
    pub name: Option<String>,
    pub description: Option<String>,
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub contact: Contact,
    #[serde(default)]
    #[sqlx(json(nullable))]
    pub address: Option<Address>,
    pub timezone: String,
    pub sub_status: String,
    pub trial_ends_at: Option<DateTime<Utc>>,
    pub plan_id: Option<Uuid>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: Option<DateTime<Utc>>,
}

/// A client field the model tools name a client by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientField {
    FirstName,
    LastName,
    Email,
    Phone,
    BirthDate,
}

/// Which fields name one client, kept per tenant: field sets tried in order, every field of a set matched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientIdentity(pub Vec<Vec<ClientField>>);

impl Default for ClientIdentity {
    fn default() -> Self {
        Self(vec![
            vec![ClientField::FirstName, ClientField::Phone],
            vec![ClientField::FirstName, ClientField::Email],
        ])
    }
}

pub async fn set_client_identity(
    db: &Db,
    tenant_id: Uuid,
    identity: &ClientIdentity,
) -> Result<(), sqlx::Error> {
    Db::query("UPDATE tenants SET client_identity = $1 WHERE id = $2")
        .bind(Json(identity.clone()))
        .bind(tenant_id)
        .execute(db)
        .await
        .map(drop)
}

/// The tenant's client identity; the default when it has none.
pub async fn client_identity(db: &Db, tenant_id: Uuid) -> Result<ClientIdentity, sqlx::Error> {
    let stored: Option<Json<ClientIdentity>> =
        Db::query_scalar("SELECT client_identity FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_one(db)
            .await?;
    Ok(stored.map(|Json(identity)| identity).unwrap_or_default())
}
