//! Tenants and everything inside them. The data types stay plain values; this holds the injected pool.

use crate::Db;
use uuid::Uuid;

use super::lifecycle::notify;
use super::{Change, Lifecycle, LifecycleError, Member, Tenant};

/// Failure of a tenant operation.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TenantError {
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error("the app's lifecycle function failed: {0}")]
    Lifecycle(LifecycleError),
}

/// The tenant aggregate: tenants with their members, grants, invitations and auto-join domains.
#[derive(Clone)]
pub struct Tenants {
    pub(super) pool: Db,
    lifecycle: Option<Lifecycle>,
}

impl Tenants {
    pub fn new(pool: Db) -> Self {
        Self {
            pool,
            lifecycle: None,
        }
    }

    /// Runs `lifecycle` after each change these tenants commit.
    pub fn with_lifecycle(self, lifecycle: Option<Lifecycle>) -> Self {
        Self { lifecycle, ..self }
    }

    /// All memberships of a user, earliest first; none for a deleted user.
    pub async fn memberships(&self, user_id: Uuid) -> Result<Vec<Member>, TenantError> {
        Ok(Db::query_as::<Member>("SELECT * FROM tenant_members WHERE user_id = $1 AND NOT EXISTS (SELECT 1 FROM users WHERE id = $1 AND deleted_at IS NOT NULL) ORDER BY joined_at ASC")
            .bind(user_id)
            .fetch_all(&self.pool)
            .await?)
    }

    /// A new tenant with `owner` as its first member (no role, grants `["*"]`), in one transaction; then the lifecycle
    /// function runs on the tenant created and on the member added.
    pub async fn create(&self, name: &str, owner: Uuid) -> Result<Tenant, TenantError> {
        let mut transaction = self.pool.begin().await?;
        let tenant: Tenant = Db::query_as(
            "INSERT INTO tenants (id, name, created_by) VALUES ($1, $2, $3) RETURNING *",
        )
        .bind(Uuid::now_v7())
        .bind(name)
        .bind(owner)
        .fetch_one(&mut transaction)
        .await?;
        let member: Member = Db::query_as("INSERT INTO tenant_members (id, tenant_id, user_id, grants) VALUES ($1, $2, $3, '[\"*\"]') RETURNING *")
            .bind(Uuid::now_v7())
            .bind(tenant.id)
            .bind(owner)
            .fetch_one(&mut transaction)
            .await?;
        transaction.commit().await?;
        notify(
            self.lifecycle,
            &self.pool,
            Change::TenantCreated(tenant.clone()),
        )
        .await
        .map_err(TenantError::Lifecycle)?;
        notify(self.lifecycle, &self.pool, Change::MemberAdded(member))
            .await
            .map_err(TenantError::Lifecycle)?;
        Ok(tenant)
    }
}
