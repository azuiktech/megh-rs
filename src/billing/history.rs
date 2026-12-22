//! The history of a trade: every state a trade and each of its lines has been in, one row each, with the same columns
//! as the trade or line and a `history_id` of its own. The row is written in the transaction of the change, after it,
//! so the newest row of a trade is the trade as it is now and `updated_at` says from when each row held. The history is
//! a ledger: rows are only added, by the changes themselves, and its routes only read it. Its `history_id` is a UUID v7,
//! so the history pages in the order it was written.

use axum::extract::State;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;
use validator::Validate;

use super::trade::Trade;
use super::trade_line::TradeLine;
use crate::auth::crud;
use crate::auth::rest::{ApiResult, AppContext, Input, Key, ListRequest, Page};
use crate::{Db, Table, Tx};

/// A trade as it was: its columns as they stood, from its `updated_at` (or `created_at`) until the next row.
#[crate::entity(table = "billing_trade_history", keys = ["tenant_id", "history_id"])]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Validate, sqlx::FromRow, ToSchema)]
pub struct TradeHistory {
    pub history_id: Uuid,
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub trade: Trade,
}

/// A line as it was, the same way.
#[crate::entity(table = "billing_trade_line_history", keys = ["tenant_id", "history_id"])]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Validate, sqlx::FromRow, ToSchema)]
pub struct TradeLineHistory {
    pub history_id: Uuid,
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub line: TradeLine,
}

/// Adds the trade as it now is, deleted or not, to its history.
pub(super) async fn trade(connection: &mut Tx, tenant_id: Uuid, id: Uuid) -> ApiResult<()> {
    copy::<Trade>(connection, TradeHistory::TABLE_NAME, "id", tenant_id, id).await
}

/// Adds the line as it now is, deleted or not, to its history.
pub(super) async fn line(connection: &mut Tx, tenant_id: Uuid, id: Uuid) -> ApiResult<()> {
    copy::<TradeLine>(
        connection,
        TradeLineHistory::TABLE_NAME,
        "id",
        tenant_id,
        id,
    )
    .await
}

/// Adds each line of the trade as it now is to its history: the live lines, or, after the trade is deleted, the
/// lines deleted with it.
pub(super) async fn lines_of(
    connection: &mut Tx,
    tenant_id: Uuid,
    trade_id: Uuid,
    deleted_with: bool,
) -> ApiResult<()> {
    let which = if deleted_with {
        format!(
            "deleted_at = (SELECT deleted_at FROM {} WHERE tenant_id = $1 AND id = $2)",
            Trade::TABLE_NAME
        )
    } else {
        "deleted_at IS NULL".to_string()
    };
    let query = format!(
        "SELECT id FROM {} WHERE tenant_id = $1 AND trade_id = $2 AND {which} ORDER BY position, id",
        TradeLine::TABLE_NAME
    );
    let ids: Vec<Uuid> = Db::query_scalar(&query)
        .bind(tenant_id)
        .bind(trade_id)
        .fetch_all(&mut *connection)
        .await?;
    for id in ids {
        line(connection, tenant_id, id).await?;
    }
    Ok(())
}

/// Copies the row of `T` keyed by `(tenant_id, key = id)` into `history` with a new `history_id`.
async fn copy<T: Table>(
    connection: &mut Tx,
    history: &str,
    key: &str,
    tenant_id: Uuid,
    id: Uuid,
) -> ApiResult<()> {
    let columns = T::COLUMNS
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let query = format!(
        "INSERT INTO {history} (history_id, {columns}) SELECT $1, {columns} FROM {} WHERE tenant_id = $2 AND \"{key}\" = $3",
        T::TABLE_NAME
    );
    Db::query(&query)
        .bind(Uuid::now_v7())
        .bind(tenant_id)
        .bind(id)
        .execute(connection)
        .await?;
    Ok(())
}

pub fn routes() -> OpenApiRouter<AppContext> {
    OpenApiRouter::new()
        .routes(routes!(list_trades))
        .routes(routes!(get_trade))
        .routes(routes!(list_lines))
        .routes(routes!(get_line))
}

/// Every state of the tenant's trades, oldest first. A trade's whole history is `id = "…"`; its quotes,
/// `id = "…" AND stage = "quote"`; what was sent, `status = "sent"`; since a time, `updated_at > "2026-12-06T10:00:00Z"`.
#[utoipa::path(
    get,
    path = "/tenants/{tenant_id}/tradeHistory",
    tag = "tradeHistory",
    params(
        ("tenant_id" = Uuid, Path),
        ("filter" = Option<String>, Query, description = "AIP-160 filter (https://google.aip.dev/160) on any field of the trade or `history_id`. Example: `id = \"…\" AND stage = \"quote\"`."),
        ("page_size" = Option<u16>, Query),
        ("page_token" = Option<String>, Query),
    ),
    responses((status = 200, body = inline(Page<TradeHistory>))),
)]
async fn list_trades(
    State(ctx): State<AppContext>,
    Input(request): Input<ListRequest>,
) -> ApiResult<Page<TradeHistory>> {
    crud::list(&ctx.pool, &request).await
}

#[utoipa::path(
    get,
    path = "/tenants/{tenant_id}/tradeHistory/{id}",
    tag = "tradeHistory",
    params(("tenant_id" = Uuid, Path), ("id" = Uuid, Path, description = "The `history_id`.")),
    responses((status = 200, body = inline(TradeHistory)), (status = 404)),
)]
async fn get_trade(
    State(ctx): State<AppContext>,
    Input(key): Input<Key>,
) -> ApiResult<TradeHistory> {
    crud::get(&ctx.pool, &key).await
}

/// Every state of the tenant's trade lines, oldest first. A trade's lines: `trade_id = "…"`; one line: `id = "…"`.
#[utoipa::path(
    get,
    path = "/tenants/{tenant_id}/tradeLineHistory",
    tag = "tradeLineHistory",
    params(
        ("tenant_id" = Uuid, Path),
        ("filter" = Option<String>, Query, description = "AIP-160 filter (https://google.aip.dev/160) on any field of the line or `history_id`. Example: `trade_id = \"…\"`."),
        ("page_size" = Option<u16>, Query),
        ("page_token" = Option<String>, Query),
    ),
    responses((status = 200, body = inline(Page<TradeLineHistory>))),
)]
async fn list_lines(
    State(ctx): State<AppContext>,
    Input(request): Input<ListRequest>,
) -> ApiResult<Page<TradeLineHistory>> {
    crud::list(&ctx.pool, &request).await
}

#[utoipa::path(
    get,
    path = "/tenants/{tenant_id}/tradeLineHistory/{id}",
    tag = "tradeLineHistory",
    params(("tenant_id" = Uuid, Path), ("id" = Uuid, Path, description = "The `history_id`.")),
    responses((status = 200, body = inline(TradeLineHistory)), (status = 404)),
)]
async fn get_line(
    State(ctx): State<AppContext>,
    Input(key): Input<Key>,
) -> ApiResult<TradeLineHistory> {
    crud::get(&ctx.pool, &key).await
}
