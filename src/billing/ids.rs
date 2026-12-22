//! The ids of trades and payments (`AC-2026-0001`, `PAY-0001`). The app supplies them, `TradeIds` for trades and `Ids`
//! for payments and drafts; an id is stored as a `Name` like any other. `TradeNumbering` and `Numbering` are the
//! ready-made formats: prefix, separator, an optional date part and a zero-padded sequence. A counter row per tenant,
//! kind of document and scope numbers them; no format is stored.

use std::sync::Arc;

use crate::{Db, Tx};
use chrono::NaiveDate;
use parse_display::{Display, FromStr};
use uuid::Uuid;

use super::trade::Trade;
use crate::booking::value::Name;

/// The longest a `Name` can be.
const NAME_LENGTH: usize = 255;

/// The longest a shortened name can be.
const SHORT_LENGTH: usize = 4;

/// The documents that have an id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum Numbered {
    Trade,
    Payment,
    Draft,
}

/// How an id is made from the app's function.
pub trait Ids {
    /// Which run of numbers a date belongs to: "" for one endless run, "2026" for a yearly one, "20261022" for a daily one.
    /// A new scope starts again at 1.
    fn scope(&self, on: NaiveDate) -> String;

    /// The id of the `sequence`-th document of that scope.
    fn id(&self, on: NaiveDate, sequence: i64) -> Name;
}

/// The part of an id between the prefix and the sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display, FromStr)]
pub enum Middle {
    #[display("")]
    None,
    /// `2026`
    #[display("{{year}}")]
    Year,
    /// `202610`
    #[display("{{yearmonth}}")]
    YearMonth,
    /// `20261022`
    #[display("{{date}}")]
    Date,
}

#[derive(Debug, thiserror::Error)]
pub enum NumberingError {
    #[error("the prefix and separators leave no room for the sequence in 255 characters")]
    TooLong,
    #[error(
        "a format is written `{{business:initials}}-{{year}}-{{count:4}}`, with one separator without braces"
    )]
    Format,
}

/// Prefix, separator, optional date part, separator, sequence: `Numbering::new("INV", "-", Middle::Date, 4)` makes
/// `INV-20261022-0001`; with `Middle::None` it makes `INV-0001`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Numbering {
    prefix: String,
    separator: String,
    middle: Middle,
    padding: usize,
}

impl Numbering {
    pub fn new(
        prefix: &str,
        separator: &str,
        middle: Middle,
        padding: usize,
    ) -> Result<Self, NumberingError> {
        let numbering = Self {
            prefix: prefix.into(),
            separator: separator.into(),
            middle,
            padding,
        };
        (numbering.longest() <= NAME_LENGTH)
            .then_some(numbering)
            .ok_or(NumberingError::TooLong)
    }

    /// The most characters an id can have: a sequence of any `i64` is at most 19 digits.
    fn longest(&self) -> usize {
        let date = match self.middle {
            Middle::None => 0,
            Middle::Year => 4 + self.separator.chars().count(),
            Middle::YearMonth => 6 + self.separator.chars().count(),
            Middle::Date => 8 + self.separator.chars().count(),
        };
        (self.prefix.chars().count() + self.separator.chars().count() + date)
            .saturating_add(self.padding.max(19))
    }
}

impl Ids for Numbering {
    fn scope(&self, on: NaiveDate) -> String {
        match self.middle {
            Middle::None => String::new(),
            Middle::Year => on.format("%Y").to_string(),
            Middle::YearMonth => on.format("%Y%m").to_string(),
            Middle::Date => on.format("%Y%m%d").to_string(),
        }
    }

    fn id(&self, on: NaiveDate, sequence: i64) -> Name {
        let (prefix, separator, padding) = (&self.prefix, &self.separator, self.padding);
        let middle = match self.middle {
            Middle::None => String::new(),
            _ => format!("{}{separator}", Ids::scope(self, on)),
        };
        Name::try_new(format!("{prefix}{separator}{middle}{sequence:0padding$}"))
            .expect("`new` leaves room for any sequence")
    }
}

/// A name as a prefix, in capitals, at most 4 characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display, FromStr)]
pub enum Short {
    /// Acme Clinic: `AC`
    #[display("initials")]
    Initials,
    /// Acme Clinic: `ACME`
    #[display("letters")]
    FirstLetters,
}

impl Short {
    /// `INV` for a name with no letter or digit.
    fn of(self, name: &str) -> String {
        let mut words = name
            .split_whitespace()
            .map(|word| {
                word.chars()
                    .filter(|c| c.is_alphanumeric())
                    .collect::<String>()
            })
            .filter(|word| !word.is_empty());
        let letters = match self {
            Short::Initials => words.filter_map(|word| word.chars().next()).collect(),
            Short::FirstLetters => words.next().unwrap_or_default(),
        };
        let short: String = letters.to_uppercase().chars().take(SHORT_LENGTH).collect();
        Some(short)
            .filter(|short| !short.is_empty())
            .unwrap_or_else(|| "INV".into())
    }
}

/// Whose name the prefix of a trade's number is made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display, FromStr)]
pub enum Prefix {
    #[display("{{business:{0}}}")]
    Business(Short),
    #[display("{{counterparty:{0}}}")]
    Counterparty(Short),
}

/// The names of a trade's two parties: the tenant that owns it, and the other one.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Parties {
    pub business: String,
    pub counterparty: String,
}

/// How a trade's number is made, at its first send. A function `fn(&Trade, &Parties, i64) -> Name` is one, with one
/// endless run.
pub trait TradeIds {
    /// Which run of numbers a date belongs to, as `Ids::scope`.
    fn scope(&self, on: NaiveDate) -> String;

    /// The number of the `sequence`-th trade of that scope.
    fn id(&self, trade: &Trade, parties: &Parties, sequence: i64) -> Name;
}

impl<F: Fn(&Trade, &Parties, i64) -> Name> TradeIds for F {
    fn scope(&self, _: NaiveDate) -> String {
        String::new()
    }

    fn id(&self, trade: &Trade, parties: &Parties, sequence: i64) -> Name {
        self(trade, parties, sequence)
    }
}

/// One fixed prefix, whoever the parties are.
impl TradeIds for Numbering {
    fn scope(&self, on: NaiveDate) -> String {
        Ids::scope(self, on)
    }

    fn id(&self, trade: &Trade, _: &Parties, sequence: i64) -> Name {
        Ids::id(self, trade.date, sequence)
    }
}

/// `Numbering` with a party's name as its prefix, written to a string and loaded from it:
/// `"{business:initials}-{year}-{count:4}"`, the default, makes `AC-2026-0001` for Acme Clinic.
#[derive(Debug, Clone, PartialEq, Eq, Display)]
#[display("{0}")]
pub struct TradeNumbering(Written);

impl TradeNumbering {
    pub fn new(
        prefix: Prefix,
        separator: &str,
        middle: Middle,
        padding: usize,
    ) -> Result<Self, NumberingError> {
        let again = match middle {
            Middle::None => "",
            _ => separator,
        };
        let format = Self(Written {
            prefix,
            separator: separator.into(),
            middle,
            again: again.into(),
            padding,
        });
        (!separator.contains(['{', '}']))
            .then_some(())
            .ok_or(NumberingError::Format)?;
        (format.numbering("M".repeat(SHORT_LENGTH)).longest() <= NAME_LENGTH)
            .then_some(format)
            .ok_or(NumberingError::TooLong)
    }

    fn numbering(&self, prefix: String) -> Numbering {
        let Written {
            separator,
            middle,
            padding,
            ..
        } = &self.0;
        Numbering {
            prefix,
            separator: separator.clone(),
            middle: *middle,
            padding: *padding,
        }
    }
}

impl Default for TradeNumbering {
    fn default() -> Self {
        Self(Written {
            prefix: Prefix::Business(Short::Initials),
            separator: "-".into(),
            middle: Middle::Year,
            again: "-".into(),
            padding: 4,
        })
    }
}

impl std::str::FromStr for TradeNumbering {
    type Err = NumberingError;

    fn from_str(text: &str) -> Result<Self, NumberingError> {
        let written: Written = text.parse().map_err(|_| NumberingError::Format)?;
        let format = Self::new(
            written.prefix,
            &written.separator,
            written.middle,
            written.padding,
        )?;
        (format.0 == written)
            .then_some(format)
            .ok_or(NumberingError::Format)
    }
}

impl TradeIds for TradeNumbering {
    fn scope(&self, on: NaiveDate) -> String {
        Ids::scope(&self.numbering(String::new()), on)
    }

    fn id(&self, trade: &Trade, parties: &Parties, sequence: i64) -> Name {
        let prefix = match self.0.prefix {
            Prefix::Business(short) => short.of(&parties.business),
            Prefix::Counterparty(short) => short.of(&parties.counterparty),
        };
        Ids::id(&self.numbering(prefix), trade.date, sequence)
    }
}

/// The parts of the string, as they are written; `again` is the separator after the date part, empty without one.
#[derive(Debug, Clone, PartialEq, Eq, Display, FromStr)]
#[display("{prefix}{separator}{middle}{again}{{count:{padding}}}")]
struct Written {
    #[from_str(regex = r"\{[a-z]+:[a-z]+\}")]
    prefix: Prefix,
    #[from_str(regex = r"[^{}]*")]
    separator: String,
    #[from_str(regex = r"(?:\{[a-z]+\})?")]
    middle: Middle,
    #[from_str(regex = r"[^{}]*")]
    again: String,
    #[from_str(regex = r"[0-9]+")]
    padding: usize,
}

/// The next id of the tenant's documents of that kind.
pub async fn issue<I: Ids + ?Sized>(
    connection: &mut Tx,
    tenant_id: Uuid,
    document: Numbered,
    on: NaiveDate,
    ids: &I,
) -> Result<Name, sqlx::Error> {
    Ok(ids.id(
        on,
        next(connection, tenant_id, document, ids.scope(on)).await?,
    ))
}

/// The next of the tenant's documents of that kind and scope: the counter is taken atomically (`next = next + 1`,
/// created at 1), in the caller's transaction, so a rolled back document gives its number back.
pub(super) async fn next(
    connection: &mut Tx,
    tenant_id: Uuid,
    document: Numbered,
    scope: String,
) -> Result<i64, sqlx::Error> {
    Db::query_scalar(
        "INSERT INTO billing_counters (tenant_id, document, scope, next) VALUES ($1, $2, $3, 2) \
         ON CONFLICT (tenant_id, document, scope) DO UPDATE SET next = billing_counters.next + 1, updated_at = now() \
         RETURNING next - 1",
    ).sqlite("INSERT INTO billing_counters (tenant_id, document, scope, next) VALUES ($1, $2, $3, 2) \
         ON CONFLICT (tenant_id, document, scope) DO UPDATE SET next = billing_counters.next + 1, updated_at = strftime('%Y-%m-%dT%H:%M:%f+00:00') \
         RETURNING next - 1",)
    .bind(tenant_id)
    .bind(document)
    .bind(scope)
    .fetch_one(connection)
    .await
}

/// The ids of a tenant's trades and payments, given to the billing router by the app as an axum `Extension`:
/// `.layer(Extension(Formats::new(trade_ids, payment_ids)))`.
#[derive(Clone)]
pub struct Formats {
    pub trade: Arc<dyn TradeIds + Send + Sync>,
    pub payment: Arc<dyn Ids + Send + Sync>,
    pub draft: Arc<dyn Ids + Send + Sync>,
}

impl Formats {
    /// Drafts are numbered `D-2026-0001`; `with_drafts` replaces that.
    pub fn new(
        trade: impl TradeIds + Send + Sync + 'static,
        payment: impl Ids + Send + Sync + 'static,
    ) -> Self {
        Self {
            trade: Arc::new(trade),
            payment: Arc::new(payment),
            draft: Arc::new(drafts()),
        }
    }

    pub fn with_drafts(self, draft: impl Ids + Send + Sync + 'static) -> Self {
        Self {
            draft: Arc::new(draft),
            ..self
        }
    }
}

/// `AC-2026-0001` for a trade of Acme Clinic, `PAY-0001` for a payment.
impl Default for Formats {
    fn default() -> Self {
        Self::new(
            TradeNumbering::default(),
            Numbering {
                prefix: "PAY".into(),
                separator: "-".into(),
                middle: Middle::None,
                padding: 4,
            },
        )
    }
}

/// `D-2026-0001`: a draft's number, before it is sent.
pub fn drafts() -> Numbering {
    Numbering {
        prefix: "D".into(),
        separator: "-".into(),
        middle: Middle::Year,
        padding: 4,
    }
}
