//! The balance of a trade follows its payments, and a paid trade is a receipt. Recording, changing or deleting a payment is one transaction that
//! also refreshes the trade it pays: `amount_paid` is the sum of `amount` less `refunded` over its processing and
//! succeeded payments, and `balance_due` is the `total` less that; the stage is `receipt` while nothing is due and
//! `invoice` again when a refund leaves something due. A payment never pays more than is owed.
//! The trade row is locked first, so payments made at the same time are checked one after the other.
//! Stock follows too: while a trade has a succeeded payment not refunded in full, its product lines are out of the
//! tenant's stock (the tenant is the seller) or in it (the buyer). Selling more than is held is a 409.

use crate::{Db, Tx};
use uuid::Uuid;

use super::draft::refuse_changes;
use super::history;
use super::ids::{Formats, Numbered, issue};
use super::payment::Payment;
use super::trade::{Stage, Trade, TradeStatus};
use super::trade_line::TradeLine;
use crate::Table;
use crate::auth::crud;
use crate::auth::rest::{ApiError, ApiResult, Changes, Key};

/// A new payment for a sent trade (409 if it is not a sent trade, or if the payment is more than is owed): it takes its
/// number from the app's payment `Ids` (the scope is the payment's date), and the trade is refreshed.
pub async fn record(pool: &Db, formats: &Formats, payment: Payment) -> ApiResult<Payment> {
    (payment.number.is_none())
        .then_some(())
        .ok_or_else(|| bad("the number is made when the payment is recorded"))?;
    let mut transaction = pool.begin().await?;
    let status = lock_trade(&mut transaction, payment.tenant_id, payment.trade_id).await?;
    open(status.ok_or_else(|| bad("trade_id is not a trade of the tenant"))?)?;
    let before = settled(&mut transaction, payment.tenant_id, payment.trade_id).await?;
    let number = issue(
        &mut transaction,
        payment.tenant_id,
        Numbered::Payment,
        payment.date,
        formats.payment.as_ref(),
    )
    .await?;
    let numbered = Payment {
        number: Some(number),
        ..payment
    };
    let stored = crud::create(&mut transaction, numbered, None).await?;
    refresh(&mut transaction, stored.tenant_id, stored.trade_id).await?;
    restock(&mut transaction, stored.tenant_id, stored.trade_id, before).await?;
    transaction.commit().await?;
    Ok(stored)
}

/// A payment replaced; the trade is refreshed (409 if the payment is now more than is owed). Its number and its
/// trade stay.
pub async fn replace(pool: &Db, data: Payment) -> ApiResult<Payment> {
    let mut transaction = pool.begin().await?;
    let current = lock_payment(
        &mut transaction,
        &Key {
            tenant_id: data.tenant_id,
            id: data.id,
        },
    )
    .await?;
    let before = settled(&mut transaction, current.tenant_id, current.trade_id).await?;
    (data.number.is_none())
        .then_some(())
        .ok_or_else(|| bad("number cannot be changed"))?;
    (data.trade_id == current.trade_id)
        .then_some(())
        .ok_or_else(|| bad("a payment stays with its trade"))?;
    let saved = crud::replace(
        &mut transaction,
        Payment {
            number: current.number.clone(),
            ..data
        },
        None,
    )
    .await?;
    finish(transaction, saved, before).await
}

/// A payment patched (its amount, status or `refunded`, say); the trade is refreshed the same way.
pub async fn patch(pool: &Db, body: Changes) -> ApiResult<Payment> {
    let mut transaction = pool.begin().await?;
    let current = lock_payment(&mut transaction, &body.key).await?;
    let before = settled(&mut transaction, current.tenant_id, current.trade_id).await?;
    refuse_changes(&body, &["number", "trade_id"])?;
    let saved = crud::patch(&mut transaction, body, None).await?;
    finish(transaction, saved, before).await
}

/// A payment deleted; the trade is refreshed.
pub async fn remove(pool: &Db, key: &Key) -> ApiResult<Payment> {
    let mut transaction = pool.begin().await?;
    let current = lock_payment(&mut transaction, key).await?;
    let before = settled(&mut transaction, current.tenant_id, current.trade_id).await?;
    let query = format!(
        "UPDATE {} SET deleted_at = now(), updated_at = now() WHERE tenant_id = $1 AND id = $2 RETURNING *",
        Payment::TABLE_NAME
    );
    let deleted: Payment = Db::query_as(&query)
        .sqlite(query.replace("now()", crate::sqlite_now!()))
        .bind(key.tenant_id)
        .bind(key.id)
        .fetch_one(&mut transaction)
        .await?;
    refresh(&mut transaction, deleted.tenant_id, deleted.trade_id).await?;
    restock(
        &mut transaction,
        deleted.tenant_id,
        deleted.trade_id,
        before,
    )
    .await?;
    transaction.commit().await?;
    Ok(deleted)
}

fn bad(message: &str) -> ApiError {
    ApiError::BadRequest(message.into())
}

fn open((status, stage): (TradeStatus, Stage)) -> ApiResult<()> {
    (status == TradeStatus::Sent && matches!(stage, Stage::Invoice | Stage::Receipt))
        .then_some(())
        .ok_or_else(|| ApiError::Conflict("only a sent trade is paid".into()))
}

/// Locks the trade row and tells its status and stage; `None` when the tenant has no such trade.
async fn lock_trade(
    connection: &mut Tx,
    tenant_id: Uuid,
    trade_id: Uuid,
) -> ApiResult<Option<(TradeStatus, Stage)>> {
    let query = format!(
        "SELECT status, stage FROM {} WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE",
        Trade::TABLE_NAME
    );
    Ok(Db::query_as(&query)
        .sqlite(query.replace(" FOR UPDATE", ""))
        .bind(tenant_id)
        .bind(trade_id)
        .fetch_optional(connection)
        .await?)
}

/// The payment, after its open trade is locked (always in this order, so changes at once cannot deadlock).
async fn lock_payment(connection: &mut Tx, key: &Key) -> ApiResult<Payment> {
    let find = format!(
        "SELECT trade_id FROM {} WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL",
        Payment::TABLE_NAME
    );
    let trade_id: Uuid = Db::query_scalar(&find)
        .bind(key.tenant_id)
        .bind(key.id)
        .fetch_optional(&mut *connection)
        .await?
        .ok_or(ApiError::NotFound)?;
    open(
        lock_trade(connection, key.tenant_id, trade_id)
            .await?
            .ok_or(ApiError::NotFound)?,
    )?;
    let read = format!(
        "SELECT * FROM {} WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE",
        Payment::TABLE_NAME
    );
    Db::query_as(&read)
        .sqlite(read.replace(" FOR UPDATE", ""))
        .bind(key.tenant_id)
        .bind(key.id)
        .fetch_optional(connection)
        .await?
        .ok_or(ApiError::NotFound)
}

/// What follows a payment saved: the trade refreshed and the stock moved, then the transaction committed.
async fn finish(mut transaction: Tx, saved: Payment, before: bool) -> ApiResult<Payment> {
    refresh(&mut transaction, saved.tenant_id, saved.trade_id).await?;
    restock(&mut transaction, saved.tenant_id, saved.trade_id, before).await?;
    transaction.commit().await?;
    Ok(saved)
}

/// The trade's `amount_paid`, `balance_due` and stage from its payments, in the caller's transaction; a conflict when
/// the payments come to more than the trade's total.
async fn refresh(connection: &mut Tx, tenant_id: Uuid, trade_id: Uuid) -> ApiResult<Trade> {
    let query = format!(
        "UPDATE {trades} i SET amount_paid = p.paid, balance_due = i.total - p.paid, \
         stage = CASE WHEN i.total - p.paid = 0 AND p.paid > 0 THEN 'receipt' ELSE 'invoice' END, updated_at = now() \
         FROM (SELECT COALESCE(SUM(amount - refunded), 0)::bigint AS paid FROM {payments} \
               WHERE tenant_id = $1 AND trade_id = $2 AND deleted_at IS NULL AND status IN ('processing', 'succeeded')) p \
         WHERE i.tenant_id = $1 AND i.id = $2 RETURNING i.*",
        trades = Trade::TABLE_NAME,
        payments = Payment::TABLE_NAME,
    );
    let sqlite = format!(
        "UPDATE {trades} AS i SET amount_paid = p.paid, balance_due = i.total - p.paid, \
         stage = CASE WHEN i.total - p.paid = 0 AND p.paid > 0 THEN 'receipt' ELSE 'invoice' END, updated_at = {now} \
         FROM (SELECT CAST(COALESCE(SUM(amount - refunded), 0) AS BIGINT) AS paid FROM {payments} \
               WHERE tenant_id = $1 AND trade_id = $2 AND deleted_at IS NULL AND status IN ('processing', 'succeeded')) p \
         WHERE i.tenant_id = $1 AND i.id = $2 RETURNING *",
        trades = Trade::TABLE_NAME,
        payments = Payment::TABLE_NAME,
        now = crate::sqlite_now!(),
    );
    let trade: Trade = Db::query_as(&query)
        .sqlite(sqlite)
        .bind(tenant_id)
        .bind(trade_id)
        .fetch_one(&mut *connection)
        .await?;
    history::trade(connection, tenant_id, trade_id).await?;
    (i64::from(trade.balance_due) >= 0)
        .then_some(trade)
        .ok_or_else(|| ApiError::Conflict("the payments would come to more than is owed".into()))
}

/// Whether the trade has a succeeded payment not refunded in full, so its products have moved.
async fn settled(connection: &mut Tx, tenant_id: Uuid, trade_id: Uuid) -> ApiResult<bool> {
    let query = format!(
        "SELECT EXISTS (SELECT 1 FROM {} WHERE tenant_id = $1 AND trade_id = $2 AND deleted_at IS NULL \
         AND status = 'succeeded' AND refunded < amount)",
        Payment::TABLE_NAME
    );
    Ok(Db::query_scalar(&query)
        .bind(tenant_id)
        .bind(trade_id)
        .fetch_one(connection)
        .await?)
}

/// Moves the trade's product lines in or out of the tenant's stock when the payments settle or unsettle it:
/// the seller's stock gives them, the buyer's takes them in, and undoing does the opposite.
async fn restock(
    connection: &mut Tx,
    tenant_id: Uuid,
    trade_id: Uuid,
    before: bool,
) -> ApiResult<()> {
    let after = settled(connection, tenant_id, trade_id).await?;
    let direction: i32 = match (before, after) {
        (false, true) => 1,
        (true, false) => -1,
        _ => return Ok(()),
    };
    let query = format!(
        "WITH sold AS (SELECT CASE WHEN buyer_kind = 'tenant' AND buyer_id = tenant_id THEN $3 ELSE -$3 END AS sign FROM {trades} WHERE tenant_id = $1 AND id = $2), \
              used AS (SELECT product_id, SUM(quantity) AS quantity FROM {lines} \
                       WHERE tenant_id = $1 AND trade_id = $2 AND product_id IS NOT NULL AND deleted_at IS NULL GROUP BY product_id) \
         INSERT INTO stocks (tenant_id, id, product_id, on_hand) SELECT $1, uuidv7(), product_id, quantity * sign FROM used, sold \
         ON CONFLICT (tenant_id, product_id) DO UPDATE SET on_hand = stocks.on_hand + EXCLUDED.on_hand, updated_at = now() \
         RETURNING on_hand < 0",
        trades = Trade::TABLE_NAME,
        lines = TradeLine::TABLE_NAME,
    );
    let sqlite = format!(
        "WITH sold AS (SELECT CASE WHEN buyer_kind = 'tenant' AND buyer_id = tenant_id THEN $3 ELSE -$3 END AS sign FROM {trades} WHERE tenant_id = $1 AND id = $2), \
              used AS (SELECT product_id, SUM(quantity) AS quantity FROM {lines} \
                       WHERE tenant_id = $1 AND trade_id = $2 AND product_id IS NOT NULL AND deleted_at IS NULL GROUP BY product_id) \
         INSERT INTO stocks (tenant_id, product_id, on_hand) SELECT $1, product_id, quantity * sign FROM used, sold WHERE true \
         ON CONFLICT (tenant_id, product_id) DO UPDATE SET on_hand = stocks.on_hand + EXCLUDED.on_hand, updated_at = {now} \
         RETURNING CAST(on_hand AS REAL) < 0",
        trades = Trade::TABLE_NAME,
        lines = TradeLine::TABLE_NAME,
        now = crate::sqlite_now!(),
    );
    let short: Vec<bool> = Db::query_scalar(&query)
        .sqlite(sqlite)
        .bind(tenant_id)
        .bind(trade_id)
        .bind(direction)
        .fetch_all(connection)
        .await?;
    (!short.contains(&true))
        .then_some(())
        .ok_or_else(|| ApiError::Conflict("not enough of a product on hand".into()))
}
