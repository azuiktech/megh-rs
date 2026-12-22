//! A trade that is not a draft is not changed; the other side revises it, or a mistake is corrected by voiding it and
//! raising another. A draft whose move is another tenant's is not changed by the owner either.
//! The tables are those named by the entities' `#[table]`.

use crate::{Db, Tx};
use uuid::Uuid;

use crate::Table;
use crate::auth::rest::{ApiError, ApiResult, Changes};

/// A document with drafts.
pub trait Document: Table {
    /// SQL that is true when the owner may not write the draft, on the document's columns named `{prefix}column`.
    fn held(prefix: &str) -> String;
}

/// A line of a document: the document it belongs to and the column that names it.
pub trait Line: Table {
    type Parent: Document;
    const PARENT_ID: &'static str;
}

fn draft(status: Option<String>) -> ApiResult<()> {
    match status.as_deref() {
        None => Err(ApiError::NotFound),
        Some("draft") => Ok(()),
        Some("held") => Err(ApiError::Conflict(
            "the draft is the other tenant's to write".into(),
        )),
        Some(other) => Err(ApiError::Conflict(format!(
            "the document is {other}, not a draft"
        ))),
    }
}

/// How the document is locked until the transaction ends, so that a verb such as `:open` waits for the change.
pub enum Lock {
    /// For a change to the document itself.
    Update,
    /// For a change to one of its lines.
    Share,
}

impl Lock {
    fn sql(&self) -> &'static str {
        match self {
            Lock::Update => "FOR UPDATE",
            Lock::Share => "FOR SHARE",
        }
    }
}

/// `Ok` when the document is a draft, locked as `lock` says; not found when it is missing, a conflict when it is
/// anything else.
pub async fn ensure_draft<T: Document>(
    connection: &mut Tx,
    tenant_id: Uuid,
    id: Uuid,
    lock: Lock,
) -> ApiResult<()> {
    let query = format!(
        "SELECT CASE WHEN status = 'draft' AND {} THEN 'held' ELSE status END FROM {} WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL {}",
        T::held(""),
        T::TABLE_NAME,
        lock.sql()
    );
    draft(
        Db::query_scalar(&query)
            .sqlite(query.replace(lock.sql(), ""))
            .bind(tenant_id)
            .bind(id)
            .fetch_optional(connection)
            .await?,
    )
}

/// The same for the document of a line, shared.
pub async fn ensure_line_draft<L: Line>(
    connection: &mut Tx,
    tenant_id: Uuid,
    line_id: Uuid,
) -> ApiResult<()> {
    let query = format!(
        "SELECT CASE WHEN d.status = 'draft' AND {held} THEN 'held' ELSE d.status END FROM {line} l JOIN {document} d ON d.tenant_id = l.tenant_id AND d.id = l.{parent} \
         WHERE l.tenant_id = $1 AND l.id = $2 AND l.deleted_at IS NULL AND d.deleted_at IS NULL FOR SHARE OF d",
        line = L::TABLE_NAME,
        document = <L::Parent as Table>::TABLE_NAME,
        parent = L::PARENT_ID,
        held = L::Parent::held("d."),
    );
    draft(
        Db::query_scalar(&query)
            .sqlite(query.replace(" FOR SHARE OF d", ""))
            .bind(tenant_id)
            .bind(line_id)
            .fetch_optional(connection)
            .await?,
    )
}

/// A bad request when a patch sets any of `fields`, which only a verb of the document may change.
pub fn refuse_changes(changes: &Changes, fields: &[&str]) -> ApiResult<()> {
    match fields
        .iter()
        .find(|field| changes.changes.contains_key(**field))
    {
        Some(field) => Err(ApiError::BadRequest(format!("{field} cannot be patched"))),
        None => Ok(()),
    }
}
