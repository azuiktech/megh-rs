//! The moves of a trade. Sending is one transaction: the trade is locked, its lines are totalled, the number is taken
//! on the first send and the trade is saved as sent, so a failure leaves a draft and no number used. Answering a sent
//! trade (`:revise`, `:accept`, `:decline`) is the other side's move. The owner makes its own side's moves, and those
//! of a client party, through the app; another tenant makes its own.

use std::collections::HashMap;

use crate::{Array, Db, Tx};
use uuid::Uuid;

use super::history;
use super::ids::{self, Formats, Numbered, Parties};
use super::tax::Tax;
use super::totals::{self, Amounts, TotalsError};
use super::trade::{PartyKind, Side, Stage, Trade, TradeStatus, Verb};
use super::trade_line::TradeLine;
use super::value::{Micros, Percent};
use crate::Table;
use crate::auth::rest::{ApiError, ApiResult, Key};
use crate::booking::value::Name;

/// A draft with a line is sent by the side whose move it is: it takes its number on the first send, its totals are
/// fixed and the amount due is its total.
pub async fn send(pool: &Db, formats: &Formats, key: &Key) -> ApiResult<Trade> {
    let mut transaction = pool.begin().await?;
    let trade = locked(&mut transaction, key).await?;
    (trade.status == TradeStatus::Draft)
        .then_some(())
        .ok_or_else(|| conflict("only a draft is sent"))?;
    let side = trade.mover();
    may_act(&trade, side)?;
    let lines = lines_of(&mut transaction, key).await?;
    (!lines.is_empty())
        .then_some(())
        .ok_or_else(|| conflict("a trade needs a line"))?;
    let amounts = line_amounts(&mut transaction, &trade, &lines).await?;
    store_lines(&mut transaction, key.tenant_id, &lines, &amounts).await?;
    let number = match &trade.number {
        Some(number) => number.clone(),
        None => first_number(&mut transaction, formats, &trade).await?,
    };
    let sent = store_sent(
        &mut transaction,
        key,
        side,
        number.as_ref(),
        totals::trade(&amounts).map_err(bad_total)?,
    )
    .await?;
    history::lines_of(&mut transaction, key.tenant_id, key.id, false).await?;
    history::trade(&mut transaction, key.tenant_id, key.id).await?;
    transaction.commit().await?;
    Ok(sent)
}

/// The trade's number, from the app's `TradeIds` and the names of the parties.
async fn first_number(connection: &mut Tx, formats: &Formats, trade: &Trade) -> ApiResult<Name> {
    let parties = parties(connection, trade).await?;
    let sequence = ids::next(
        connection,
        trade.tenant_id,
        Numbered::Trade,
        formats.trade.scope(trade.date),
    )
    .await?;
    Ok(formats.trade.id(trade, &parties, sequence))
}

async fn parties(connection: &mut Tx, trade: &Trade) -> ApiResult<Parties> {
    let (other_id, other_kind) = trade.party(trade.owner_side().other());
    let query = "SELECT COALESCE((SELECT name FROM tenants WHERE id = $1), '') AS business, \
                 COALESCE(CASE WHEN $3 = 'client' THEN (SELECT name FROM clients WHERE tenant_id = $1 AND id = $2) \
                               ELSE (SELECT name FROM tenants WHERE id = $2) END, '') AS counterparty";
    Ok(Db::query_as(query)
        .bind(trade.tenant_id)
        .bind(other_id)
        .bind(other_kind)
        .fetch_one(connection)
        .await?)
}

/// The other side answers a sent trade: `:revise` gives it back to them as a draft, `:accept` moves it to its next
/// stage as a draft for the side that writes that stage, `:decline` ends it. Accepting a quote expires the other
/// trades of the buyer with the same reference that are still an RFQ or a quote.
pub async fn answer(pool: &Db, key: &Key, verb: Verb) -> ApiResult<Trade> {
    let mut transaction = pool.begin().await?;
    let trade = locked(&mut transaction, key).await?;
    let sender = match (trade.status, trade.sent_by) {
        (TradeStatus::Sent, Some(sender)) => sender,
        _ => return Err(conflict("only a sent trade is answered")),
    };
    may_act(&trade, sender.other())?;
    let (stage, status, sent_by) = match verb {
        Verb::Revise => (trade.stage, TradeStatus::Draft, sender),
        Verb::Decline => (trade.stage, TradeStatus::Declined, sender),
        Verb::Accept => {
            let (next, writer) = trade
                .stage
                .next()
                .ok_or_else(|| conflict("an invoice is paid, not accepted"))?;
            (next, TradeStatus::Draft, writer.other())
        }
        Verb::Send | Verb::Void => unreachable!("send and void are not answers"),
    };
    if verb == Verb::Accept && trade.stage == Stage::Quote && !trade.reference.is_empty() {
        expire_others(&mut transaction, &trade).await?;
    }
    let query = format!(
        "UPDATE {} SET stage = $3, status = $4, sent_by = $5, updated_at = now() WHERE tenant_id = $1 AND id = $2 RETURNING *",
        Trade::TABLE_NAME
    );
    let answered: Trade = Db::query_as(&query)
        .sqlite(query.replace("now()", crate::sqlite_now!()))
        .bind(key.tenant_id)
        .bind(key.id)
        .bind(stage)
        .bind(status)
        .bind(sent_by)
        .fetch_one(&mut transaction)
        .await?;
    history::trade(&mut transaction, key.tenant_id, key.id).await?;
    transaction.commit().await?;
    Ok(answered)
}

/// A sent trade nothing was paid on becomes void; it keeps its number.
pub async fn void(pool: &Db, key: &Key) -> ApiResult<Trade> {
    let mut transaction = pool.begin().await?;
    let trade = locked(&mut transaction, key).await?;
    (trade.status == TradeStatus::Sent && i64::from(trade.amount_paid) == 0)
        .then_some(())
        .ok_or_else(|| conflict("only a sent trade nothing was paid on is voided"))?;
    let query = format!(
        "UPDATE {} SET status = 'void', updated_at = now() WHERE tenant_id = $1 AND id = $2 RETURNING *",
        Trade::TABLE_NAME
    );
    let voided: Trade = Db::query_as(&query)
        .sqlite(query.replace("now()", crate::sqlite_now!()))
        .bind(key.tenant_id)
        .bind(key.id)
        .fetch_one(&mut transaction)
        .await?;
    history::trade(&mut transaction, key.tenant_id, key.id).await?;
    transaction.commit().await?;
    Ok(voided)
}

/// The owner moves for its own side and for a client; another tenant moves for itself.
fn may_act(trade: &Trade, side: Side) -> ApiResult<()> {
    let (_, kind) = trade.party(side);
    (side == trade.owner_side() || kind == PartyKind::Client)
        .then_some(())
        .ok_or_else(|| conflict("this move is the other tenant's"))
}

/// The buyer's other trades with the same reference that are still an RFQ or a quote, open or not, are expired.
async fn expire_others(connection: &mut Tx, trade: &Trade) -> ApiResult<()> {
    let find = format!(
        "SELECT * FROM {} WHERE tenant_id = $1 AND id <> $2 AND reference = $3 AND buyer_id = $4 AND buyer_kind = $5 \
         AND stage IN ('rfq', 'quote') AND status IN ('draft', 'sent') AND deleted_at IS NULL ORDER BY id FOR UPDATE",
        Trade::TABLE_NAME
    );
    let others: Vec<Trade> = Db::query_as(&find)
        .sqlite(find.replace(" FOR UPDATE", ""))
        .bind(trade.tenant_id)
        .bind(trade.id)
        .bind(&trade.reference)
        .bind(trade.buyer_id)
        .bind(trade.buyer_kind)
        .fetch_all(&mut *connection)
        .await?;
    let expire = format!(
        "UPDATE {} SET status = 'expired', updated_at = now() WHERE tenant_id = $1 AND id = $2",
        Trade::TABLE_NAME
    );
    for other in others {
        Db::query(&expire)
            .sqlite(expire.replace("now()", crate::sqlite_now!()))
            .bind(other.tenant_id)
            .bind(other.id)
            .execute(&mut *connection)
            .await?;
        history::trade(connection, other.tenant_id, other.id).await?;
    }
    Ok(())
}

fn conflict(message: &str) -> ApiError {
    ApiError::Conflict(message.into())
}

async fn locked(connection: &mut Tx, key: &Key) -> ApiResult<Trade> {
    let query = format!(
        "SELECT * FROM {} WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE",
        Trade::TABLE_NAME
    );
    Db::query_as(&query)
        .sqlite(query.replace(" FOR UPDATE", ""))
        .bind(key.tenant_id)
        .bind(key.id)
        .fetch_optional(connection)
        .await?
        .ok_or(ApiError::NotFound)
}

async fn lines_of(connection: &mut Tx, key: &Key) -> ApiResult<Vec<TradeLine>> {
    let query = format!(
        "SELECT * FROM {} WHERE tenant_id = $1 AND trade_id = $2 AND deleted_at IS NULL ORDER BY position, id",
        TradeLine::TABLE_NAME
    );
    Ok(Db::query_as(&query)
        .bind(key.tenant_id)
        .bind(key.id)
        .fetch_all(connection)
        .await?)
}

/// What each line comes to, with the percents of its taxes, which must be live taxes of the tenant.
async fn line_amounts(
    connection: &mut Tx,
    trade: &Trade,
    lines: &[TradeLine],
) -> ApiResult<Vec<Amounts>> {
    let ids: Vec<Uuid> = lines
        .iter()
        .flat_map(|line| line.tax_ids.iter().copied())
        .collect();
    let query = format!(
        "SELECT id, rate FROM {} WHERE tenant_id = $1 AND id = ANY($2) AND deleted_at IS NULL",
        Tax::TABLE_NAME
    );
    let sqlite = format!(
        "SELECT id, rate FROM {} WHERE tenant_id = $1 AND hex(id) IN (SELECT upper(replace(value, '-', '')) FROM json_each($2)) AND deleted_at IS NULL",
        Tax::TABLE_NAME
    );
    let rates: HashMap<Uuid, Percent> = Db::query_as(&query)
        .sqlite(sqlite)
        .bind(trade.tenant_id)
        .bind(Array(ids))
        .fetch_all(connection)
        .await?
        .into_iter()
        .collect();
    lines
        .iter()
        .map(|line| amounts_of(trade, line, &rates))
        .collect()
}

fn amounts_of(
    trade: &Trade,
    line: &TradeLine,
    rates: &HashMap<Uuid, Percent>,
) -> ApiResult<Amounts> {
    let taxes: Option<Vec<Percent>> = line
        .tax_ids
        .iter()
        .map(|id| rates.get(id).copied())
        .collect();
    let taxes = taxes.ok_or_else(|| {
        ApiError::BadRequest("a line names a tax that is not a tax of the tenant".into())
    })?;
    let price = match (line.unit_price, trade.stage) {
        (Some(price), _) => price,
        (None, Stage::Rfq) => Micros::from(0),
        (None, _) => {
            return Err(ApiError::BadRequest(
                "a line has no unit_price; only an RFQ is sent without prices".into(),
            ));
        }
    };
    totals::line(&trade.currency, line.quantity, price, line.discount, &taxes).map_err(bad_total)
}

fn bad_total(error: TotalsError) -> ApiError {
    ApiError::BadRequest(error.to_string())
}

async fn store_lines(
    connection: &mut Tx,
    tenant_id: Uuid,
    lines: &[TradeLine],
    amounts: &[Amounts],
) -> ApiResult<()> {
    let query = format!(
        "UPDATE {} AS l SET sub_total = v.sub_total, total = v.total, updated_at = now() \
         FROM UNNEST($2::uuid[], $3::bigint[], $4::bigint[]) AS v(id, sub_total, total) WHERE l.tenant_id = $1 AND l.id = v.id",
        TradeLine::TABLE_NAME
    );
    let ids: Vec<Uuid> = lines.iter().map(|line| line.id).collect();
    let subs: Vec<i64> = amounts
        .iter()
        .map(|amount| i64::from(amount.sub_total))
        .collect();
    let totals: Vec<i64> = amounts
        .iter()
        .map(|amount| i64::from(amount.total))
        .collect();
    let sqlite = format!(
        "UPDATE {} AS l SET sub_total = v.sub_total, total = v.total, updated_at = {} \
         FROM (SELECT i.value AS id, s.value AS sub_total, t.value AS total \
               FROM json_each($2) i JOIN json_each($3) s ON s.key = i.key JOIN json_each($4) t ON t.key = i.key) AS v \
         WHERE l.tenant_id = $1 AND hex(l.id) = upper(replace(v.id, '-', ''))",
        TradeLine::TABLE_NAME,
        crate::sqlite_now!(),
    );
    Db::query(&query)
        .sqlite(sqlite)
        .bind(tenant_id)
        .bind(Array(ids))
        .bind(Array(subs))
        .bind(Array(totals))
        .execute(connection)
        .await?;
    Ok(())
}

async fn store_sent(
    connection: &mut Tx,
    key: &Key,
    side: Side,
    number: &str,
    sum: Amounts,
) -> ApiResult<Trade> {
    let query = format!(
        "UPDATE {} SET status = 'sent', sent_by = $3, number = $4, sub_total = $5, tax_total = $6, total = $7, amount_paid = 0, balance_due = $7, \
         updated_at = now() WHERE tenant_id = $1 AND id = $2 RETURNING *",
        Trade::TABLE_NAME
    );
    let stored = Db::query_as(&query)
        .sqlite(query.replace("now()", crate::sqlite_now!()))
        .bind(key.tenant_id)
        .bind(key.id)
        .bind(side)
        .bind(number)
        .bind(i64::from(sum.sub_total))
        .bind(i64::from(sum.tax_total))
        .bind(i64::from(sum.total))
        .fetch_one(connection)
        .await?;
    Ok(stored)
}
