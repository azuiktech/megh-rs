//! The subscription lifecycle over the billing tables, ported from megh-go's `Subscriptions`.

use crate::Db;
use chrono::{Months, Utc};
use serde_json::Value;
use uuid::Uuid;

use super::{
    AddOn, BillingInterval, Plan, PlanPrice, Subscription, SubscriptionItem, SubscriptionStatus,
};
use crate::JsonText;
use crate::auth::crud;
use crate::auth::rest::ApiError;
use crate::tenant::lifecycle::notify;
use crate::tenant::{Change, Lifecycle, LifecycleError};

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BillingError {
    #[error("not found")]
    NotFound,
    #[error("seats must be at least 1")]
    InvalidSeats,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error("the app's lifecycle function failed: {0}")]
    Lifecycle(LifecycleError),
}

impl From<ApiError> for BillingError {
    fn from(error: ApiError) -> Self {
        match error {
            ApiError::NotFound => Self::NotFound,
            ApiError::Database(error) => Self::Database(error),
            ApiError::BadRequest(message) | ApiError::Conflict(message) => {
                Self::Database(sqlx::Error::Protocol(message))
            }
        }
    }
}

/// When a cancellation takes effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelWhen {
    Now,
    AtPeriodEnd,
}

/// Plans, prices, add-ons and each tenant's subscription; holds the injected pool.
#[derive(Clone)]
pub struct Subscriptions {
    pool: Db,
    lifecycle: Option<Lifecycle>,
}

impl Subscriptions {
    pub fn new(pool: Db) -> Self {
        Self {
            pool,
            lifecycle: None,
        }
    }

    /// Runs `lifecycle` after each subscription change these commit.
    pub fn with_lifecycle(self, lifecycle: Option<Lifecycle>) -> Self {
        Self { lifecycle, ..self }
    }

    pub async fn create_plan(&self, plan: &Plan) -> Result<Plan, BillingError> {
        Ok(crud::create(&self.pool, plan.clone(), None).await?)
    }

    /// The active plans.
    pub async fn list_plans(&self) -> Result<Vec<Plan>, BillingError> {
        Ok(
            Db::query_as("SELECT * FROM plans WHERE active = true ORDER BY sku")
                .fetch_all(&self.pool)
                .await?,
        )
    }

    pub async fn plan(&self, id: Uuid) -> Result<Plan, BillingError> {
        found(
            Db::query_as("SELECT * FROM plans WHERE id = $1")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    pub async fn plan_by_sku(&self, sku: &str) -> Result<Plan, BillingError> {
        found(
            Db::query_as("SELECT * FROM plans WHERE sku = $1")
                .bind(sku)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    pub async fn add_price(&self, price: &PlanPrice) -> Result<PlanPrice, BillingError> {
        Ok(crud::create(&self.pool, price.clone(), None).await?)
    }

    pub async fn create_add_on(&self, add_on: &AddOn) -> Result<AddOn, BillingError> {
        Ok(crud::create(&self.pool, add_on.clone(), None).await?)
    }

    pub async fn attach_plan_add_on(
        &self,
        plan_id: Uuid,
        add_on_id: Uuid,
    ) -> Result<(), BillingError> {
        Db::query(
            "INSERT INTO plan_add_ons (plan_id, add_on_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(plan_id)
        .bind(add_on_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn subscription(&self, tenant_id: Uuid) -> Result<Subscription, BillingError> {
        found(self.find_subscription(tenant_id).await?)
    }

    /// Replaces the tenant's subscription, keeping its id. Fewer than one seat is `InvalidSeats`; seats are at least the
    /// price's included seats.
    pub async fn subscribe(
        &self,
        tenant_id: Uuid,
        price_id: Uuid,
        seats: i64,
        metadata: Value,
    ) -> Result<Subscription, BillingError> {
        (seats >= 1)
            .then_some(())
            .ok_or(BillingError::InvalidSeats)?;
        let price: PlanPrice = found(
            Db::query_as("SELECT * FROM plan_prices WHERE id = $1")
                .bind(price_id)
                .fetch_optional(&self.pool)
                .await?,
        )?;
        let fresh = new_subscription(tenant_id, &price, seats, metadata);
        let subscription = match self.find_subscription(tenant_id).await? {
            Some(existing) => Subscription {
                id: existing.id,
                created_at: existing.created_at,
                ..fresh
            },
            None => fresh,
        };
        self.notified(
            crud::upsert(&self.pool, subscription).await?,
            Change::Subscribed,
        )
        .await
    }

    pub async fn change_seats(
        &self,
        tenant_id: Uuid,
        seats: i64,
    ) -> Result<Subscription, BillingError> {
        (seats >= 1)
            .then_some(())
            .ok_or(BillingError::InvalidSeats)?;
        let changed = found(
            Db::query_as("UPDATE subscriptions SET seats = $2, updated_at = NOW() WHERE tenant_id = $1 RETURNING *").sqlite("UPDATE subscriptions SET seats = $2, updated_at = strftime('%Y-%m-%dT%H:%M:%f+00:00') WHERE tenant_id = $1 RETURNING *")
                .bind(tenant_id)
                .bind(seats)
                .fetch_optional(&self.pool)
                .await?,
        )?;
        self.notified(changed, Change::SubscriptionChanged).await
    }

    pub async fn cancel(
        &self,
        tenant_id: Uuid,
        when: CancelWhen,
    ) -> Result<Subscription, BillingError> {
        let (status, at_period_end) = match when {
            CancelWhen::Now => (Some(SubscriptionStatus::Canceled), false),
            CancelWhen::AtPeriodEnd => (None, true),
        };
        let cancelled = found(
            Db::query_as("UPDATE subscriptions SET status = COALESCE($2, status), cancel_at_period_end = $3, updated_at = NOW() WHERE tenant_id = $1 RETURNING *").sqlite("UPDATE subscriptions SET status = COALESCE($2, status), cancel_at_period_end = $3, updated_at = strftime('%Y-%m-%dT%H:%M:%f+00:00') WHERE tenant_id = $1 RETURNING *")
                .bind(tenant_id)
                .bind(status)
                .bind(at_period_end)
                .fetch_optional(&self.pool)
                .await?,
        )?;
        self.notified(cancelled, Change::SubscriptionCancelled)
            .await
    }

    /// Attaches the add-on, or updates its quantity and metadata when already attached. A quantity below 1 is 1.
    pub async fn attach_add_on(
        &self,
        tenant_id: Uuid,
        add_on_id: Uuid,
        quantity: i64,
        metadata: Value,
    ) -> Result<Subscription, BillingError> {
        let subscription = self.subscription(tenant_id).await?;
        let quantity = quantity.max(1);
        let text = (!metadata.is_null()).then(|| metadata.to_string());
        let updated = Db::query("UPDATE subscription_items SET quantity = $3, metadata = $4 WHERE subscription_id = $1 AND add_on_id = $2")
            .bind(subscription.id)
            .bind(add_on_id)
            .bind(quantity)
            .bind(text)
            .execute(&self.pool)
            .await?;
        if updated.rows_affected() == 0 {
            let item = SubscriptionItem {
                id: Uuid::now_v7(),
                subscription_id: subscription.id,
                add_on_id,
                quantity: Some(quantity),
                metadata: JsonText(metadata),
            };
            crud::create(&self.pool, item, None).await?;
        }
        self.notified(subscription, Change::SubscriptionChanged)
            .await
    }

    pub async fn detach_add_on(
        &self,
        tenant_id: Uuid,
        add_on_id: Uuid,
    ) -> Result<Subscription, BillingError> {
        let subscription = self.subscription(tenant_id).await?;
        let deleted = Db::query(
            "DELETE FROM subscription_items WHERE subscription_id = $1 AND add_on_id = $2",
        )
        .bind(subscription.id)
        .bind(add_on_id)
        .execute(&self.pool)
        .await?;
        let detached = (deleted.rows_affected() > 0)
            .then_some(subscription)
            .ok_or(BillingError::NotFound)?;
        self.notified(detached, Change::SubscriptionChanged).await
    }

    /// `subscription`, once the app's lifecycle function has run on its change `as_change`.
    async fn notified(
        &self,
        subscription: Subscription,
        as_change: fn(Subscription) -> Change,
    ) -> Result<Subscription, BillingError> {
        notify(self.lifecycle, &self.pool, as_change(subscription.clone()))
            .await
            .map_err(BillingError::Lifecycle)?;
        Ok(subscription)
    }

    async fn find_subscription(
        &self,
        tenant_id: Uuid,
    ) -> Result<Option<Subscription>, sqlx::Error> {
        Db::query_as("SELECT * FROM subscriptions WHERE tenant_id = $1")
            .bind(tenant_id)
            .fetch_optional(&self.pool)
            .await
    }
}

fn found<T>(row: Option<T>) -> Result<T, BillingError> {
    row.ok_or(BillingError::NotFound)
}

fn new_subscription(
    tenant_id: Uuid,
    price: &PlanPrice,
    seats: i64,
    metadata: Value,
) -> Subscription {
    let now = Utc::now();
    let trial = price.trial();
    let months = match price.interval {
        BillingInterval::Monthly => 1,
        BillingInterval::Yearly => 12,
    };
    Subscription {
        id: Uuid::now_v7(),
        tenant_id: tenant_id,
        plan_id: price.plan_id,
        price_id: price.id,
        status: trial.map_or(SubscriptionStatus::Active, |_| SubscriptionStatus::Trialing),
        seats: Some(seats.max(price.included_seats.unwrap_or(1))),
        current_period_start: Some(now),
        current_period_end: now.checked_add_months(Months::new(months)),
        trial_ends_at: trial.map(|trial| now + trial),
        cancel_at_period_end: Some(false),
        external_id: None,
        metadata: JsonText(metadata),
        created_at: Some(now),
        updated_at: Some(now),
    }
}
