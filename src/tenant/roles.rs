//! Tenant roles: each a set of grants the tenant gives; a member or client holds its role's grants and its own.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use super::{TenantError, Tenants};
use crate::Db;

/// A role of a tenant and the grants it gives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Validate, ToSchema)]
#[schema(example = json!({"grants": ["tenants:read", "invoices:*"]}))]
pub struct Role {
    pub tenant_id: Uuid,
    pub name: String,
    pub grants: Vec<String>,
}

/// The role a member or client is given and the grants of its own.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[schema(example = json!({"role": "staff", "grants": ["invoices:read:123"]}))]
pub struct Permit {
    pub role: String,
    pub grants: Vec<String>,
}

/// The grants in `text`, a JSON array; `null` is none.
pub(crate) fn parsed(text: &str) -> Result<Vec<String>, sqlx::Error> {
    serde_json::from_str::<Option<Vec<String>>>(text)
        .map(Option::unwrap_or_default)
        .map_err(|error| sqlx::Error::ColumnDecode {
            index: "grants".into(),
            source: Box::new(error),
        })
}

fn text(grants: &[String]) -> String {
    serde_json::json!(grants).to_string()
}

impl Tenants {
    /// The tenant's roles, by name.
    pub async fn roles(&self, tenant_id: Uuid) -> Result<Vec<Role>, TenantError> {
        let rows: Vec<(String, String)> = Db::query_as(
            "SELECT name, grants FROM tenant_roles WHERE tenant_id = $1 ORDER BY name",
        )
        .bind(tenant_id)
        .fetch_all(&self.pool)
        .await?;
        let role = |(name, grants): (String, String)| {
            Ok(Role {
                tenant_id,
                name,
                grants: parsed(&grants)?,
            })
        };
        rows.into_iter().map(role).collect()
    }

    /// Makes the role or replaces its grants.
    pub async fn put_role(&self, role: Role) -> Result<Role, TenantError> {
        Db::query("INSERT INTO tenant_roles (tenant_id, name, grants) VALUES ($1, $2, $3) ON CONFLICT (tenant_id, name) DO UPDATE SET grants = excluded.grants")
            .bind(role.tenant_id)
            .bind(&role.name)
            .bind(text(&role.grants))
            .execute(&self.pool)
            .await?;
        Ok(role)
    }

    pub async fn delete_role(&self, tenant_id: Uuid, name: &str) -> Result<(), TenantError> {
        Db::query("DELETE FROM tenant_roles WHERE tenant_id = $1 AND name = $2")
            .bind(tenant_id)
            .bind(name)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// A party's grants: its role's in the tenant, then its own. No role, or a role the tenant has not defined,
    /// matches nothing.
    pub async fn grants(
        &self,
        tenant_id: Uuid,
        role: Option<&str>,
        own: &[String],
    ) -> Result<Vec<String>, TenantError> {
        let given: Option<String> =
            Db::query_scalar("SELECT grants FROM tenant_roles WHERE tenant_id = $1 AND name = $2")
                .bind(tenant_id)
                .bind(role)
                .fetch_optional(&self.pool)
                .await?;
        let given = given
            .as_deref()
            .map(parsed)
            .transpose()?
            .unwrap_or_default();
        Ok(given.into_iter().chain(own.iter().cloned()).collect())
    }

    /// Gives the tenant's member `id` the permit; false when the tenant has no such member.
    pub async fn permit_member(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        permit: &Permit,
    ) -> Result<bool, TenantError> {
        self.permit(
            "UPDATE tenant_members SET role = $3, grants = $4 WHERE tenant_id = $1 AND id = $2",
            tenant_id,
            id,
            permit,
        )
        .await
    }

    /// Gives the tenant's live client `id` the permit; false when the tenant has no such client.
    pub async fn permit_client(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        permit: &Permit,
    ) -> Result<bool, TenantError> {
        self.permit("UPDATE clients SET role = $3, grants = $4 WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL", tenant_id, id, permit).await
    }

    async fn permit(
        &self,
        sql: &'static str,
        tenant_id: Uuid,
        id: Uuid,
        permit: &Permit,
    ) -> Result<bool, TenantError> {
        let changed = Db::query(sql)
            .bind(tenant_id)
            .bind(id)
            .bind(&permit.role)
            .bind(text(&permit.grants))
            .execute(&self.pool)
            .await?;
        Ok(changed.rows_affected() == 1)
    }
}
