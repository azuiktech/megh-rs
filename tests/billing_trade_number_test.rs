//! S8 (docs/TPD-billing.md section 9): the prefix of a trade's number. It is the business's or the counterparty's name
//! shortened, or the app's own function makes the whole number; the ready-made format is written to a string and loaded
//! from it. A trade has one number through its life.

#[macro_use]
mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn;
use axum::{Extension, Router};
use chrono::NaiveDate;
use megh::auth::rest::AppContext;
use megh::billing::ids::{
    Formats, Middle, Numbering, NumberingError, Parties, Prefix, Short, TradeIds, TradeNumbering,
};
use megh::billing::trade::Trade;
use megh::booking::value::Name;
use megh::{Db, Grant, authorizer};
use serde_json::{Value, json};
use tower::util::MapRequestLayer;
use tower::{Layer, ServiceExt};
use uuid::Uuid;

const PREFIXES: [(Prefix, &str); 4] = [
    (Prefix::Business(Short::Initials), "{business:initials}"),
    (Prefix::Business(Short::FirstLetters), "{business:letters}"),
    (
        Prefix::Counterparty(Short::Initials),
        "{counterparty:initials}",
    ),
    (
        Prefix::Counterparty(Short::FirstLetters),
        "{counterparty:letters}",
    ),
];

fn trade_on(date: &str) -> Trade {
    let (mine, other) = (Uuid::now_v7(), Uuid::now_v7());
    serde_json::from_value(json!({"tenant_id": mine, "seller_kind": "tenant", "seller_id": mine, "buyer_kind": "tenant", "buyer_id": other,
        "status": "draft", "date": date, "due_date": "2027-12-01", "currency": "USD"})).unwrap()
}

fn number(ids: &impl TradeIds, business: &str, counterparty: &str) -> String {
    let parties = Parties {
        business: business.into(),
        counterparty: counterparty.into(),
    };
    ids.id(&trade_on("2026-10-22"), &parties, 1).to_string()
}

fn prefixed(prefix: Prefix, name: &str) -> String {
    number(
        &TradeNumbering::new(prefix, "-", Middle::None, 1).unwrap(),
        name,
        name,
    )
}

// --- The ready-made format ---

#[test]
fn the_prefix_is_a_party_name_shortened() {
    let made = PREFIXES.map(|(prefix, _)| {
        number(
            &TradeNumbering::new(prefix, "-", Middle::Year, 4).unwrap(),
            "Acme Clinic",
            "Blue Spa",
        )
    });
    assert_eq!(
        made,
        [
            "AC-2026-0001",
            "ACME-2026-0001",
            "BS-2026-0001",
            "BLUE-2026-0001"
        ]
    );
}

#[test]
fn a_name_is_shortened_to_at_most_four_capitals() {
    let (initials, letters) = (
        Prefix::Business(Short::Initials),
        Prefix::Business(Short::FirstLetters),
    );
    let cases = [
        ("acme clinic", "AC-1", "ACME-1"),
        ("Acme", "A-1", "ACME-1"),
        ("Al Care", "AC-1", "AL-1"),
        ("The Big Red Apple Company", "TBRA-1", "THE-1"),
        ("7 Eleven", "7E-1", "7-1"),
        ("  O'Brien & Sons ", "OS-1", "OBRI-1"),
    ];
    cases.into_iter().for_each(|(name, short, long)| {
        assert_eq!(
            (prefixed(initials, name), prefixed(letters, name)),
            (short.into(), long.into()),
            "{name}"
        )
    });
}

#[test]
fn a_name_with_no_letter_or_digit_gives_inv() {
    PREFIXES.into_iter().for_each(|(prefix, _)| {
        assert_eq!(
            (prefixed(prefix, ""), prefixed(prefix, " & ")),
            ("INV-1".into(), "INV-1".into())
        );
    });
}

#[test]
fn the_default_is_the_business_initials_the_year_and_four_digits() {
    assert_eq!(
        number(&TradeNumbering::default(), "Acme Clinic", "Blue Spa"),
        "AC-2026-0001"
    );
    assert_eq!(
        TradeNumbering::default().to_string(),
        "{business:initials}-{year}-{count:4}"
    );
}

#[test]
fn the_count_starts_again_with_the_date_part() {
    let on = NaiveDate::from_ymd_opt(2026, 10, 22).unwrap();
    let scopes = [Middle::None, Middle::Year, Middle::YearMonth, Middle::Date].map(|middle| {
        TradeNumbering::new(Prefix::Business(Short::Initials), "-", middle, 4)
            .unwrap()
            .scope(on)
    });
    assert_eq!(scopes, ["", "2026", "202610", "20261022"]);
}

// --- The string ---

#[test]
fn a_format_is_written_to_a_string_and_loaded_back() {
    let middles = [
        (Middle::None, ""),
        (Middle::Year, "{year}"),
        (Middle::YearMonth, "{yearmonth}"),
        (Middle::Date, "{date}"),
    ];
    PREFIXES.into_iter().for_each(|(prefix, prefix_text)| {
        middles.iter().for_each(|(middle, date)| {
            ["-", "/", "", " no. "].into_iter().for_each(|separator| {
                let format = TradeNumbering::new(prefix, separator, *middle, 4).unwrap();
                let again = if date.is_empty() { "" } else { separator };
                let text = format!("{prefix_text}{separator}{date}{again}{{count:4}}");
                assert_eq!(format.to_string(), text);
                assert_eq!(text.parse::<TradeNumbering>().unwrap(), format, "{text}");
            });
        });
    });
}

#[test]
fn any_other_string_is_refused() {
    let bad = [
        "",
        "INV-{count:4}",
        "{stage}-{count:4}",
        "{business}-{count:4}",
        "{business:initials}",
        "{business:initials}-{year}",
        "{business:initials}-{month}-{count:4}",
        "{business:initials}-{count:x}",
        "{business:initials}-{count}",
        "{business:initials}-{count:4}!",
        "{business:initials}-{year}/{count:4}",
        "{business:initials}-{year}{count:4}",
        "{business:initials}{year}-{count:4}",
    ];
    bad.into_iter().for_each(|text| {
        assert!(
            matches!(text.parse::<TradeNumbering>(), Err(NumberingError::Format)),
            "{text}"
        )
    });
}

#[test]
fn new_and_parse_refuse_the_same_formats() {
    let initials = Prefix::Business(Short::Initials);
    assert!(matches!(
        TradeNumbering::new(initials, "{", Middle::Year, 4),
        Err(NumberingError::Format)
    ));
    assert!(matches!(
        TradeNumbering::new(initials, "}", Middle::None, 4),
        Err(NumberingError::Format)
    ));
    assert!(matches!(
        TradeNumbering::new(initials, "-", Middle::None, 300),
        Err(NumberingError::TooLong)
    ));
    assert!(matches!(
        "{business:initials}-{count:300}".parse::<TradeNumbering>(),
        Err(NumberingError::TooLong)
    ));
    let most = format!("{{business:initials}}-{{count:{}}}", usize::MAX);
    assert!(matches!(
        most.parse::<TradeNumbering>(),
        Err(NumberingError::TooLong)
    ));
}

// --- Over HTTP ---

fn own(trade: &Trade, parties: &Parties, count: i64) -> Name {
    Name::try_new(format!(
        "{}/{}/{}/{count}",
        parties.business,
        parties.counterparty,
        trade.date.format("%m-%y")
    ))
    .unwrap()
}

fn payments() -> Numbering {
    Numbering::new("PAY", "-", Middle::None, 4).unwrap()
}

fn app(pool: &Db, tenants: &[Uuid], formats: Formats) -> Router {
    let reads = tenants
        .iter()
        .map(|tenant| format!("tenants:read:{tenant}"));
    let grants: Vec<Grant> = reads
        .chain([
            "trades:*".into(),
            "tradeLines:*".into(),
            "payments:*".into(),
        ])
        .map(Grant::new)
        .collect();
    let (api, _) = megh::billing::router().split_for_parts();
    Router::new()
        .nest("/api/v1", api.layer(from_fn(authorizer)))
        .layer(Extension(grants))
        .layer(Extension(formats))
        .with_state(AppContext { pool: pool.clone() })
}

async fn tenant(pool: &Db, name: Option<&str>) -> Uuid {
    Db::query_scalar("INSERT INTO tenants (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn client(pool: &Db, tenant: Uuid, name: &str) -> Uuid {
    Db::query_scalar("INSERT INTO clients (tenant_id, id, first_name, last_name, name) VALUES ($1, $2, 'Ada', 'Lovelace', $3) RETURNING id")
        .bind(tenant).bind(Uuid::now_v7()).bind(name).fetch_one(pool).await.unwrap()
}

async fn post(app: &Router, uri: String, body: Value) -> Value {
    let request = Request::builder()
        .method("POST")
        .uri(&uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = MapRequestLayer::new(megh::booking::rewrite_aip_136)
        .layer(app.clone())
        .oneshot(request)
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(
        status,
        StatusCode::OK,
        "{uri}: {}",
        String::from_utf8_lossy(&bytes)
    );
    serde_json::from_slice(&bytes).unwrap()
}

async fn verb(app: &Router, tenant: Uuid, trade: &Value, verb: &str) -> Value {
    post(
        app,
        format!(
            "/api/v1/tenants/{tenant}/trades/{}:{verb}",
            trade["id"].as_str().unwrap()
        ),
        json!({}),
    )
    .await
}

/// A draft of the tenant with one line, the tenant selling to `buyer`, or buying from it.
async fn draft(
    app: &Router,
    tenant: Uuid,
    (stage, side): (&str, &str),
    (kind, other): (&str, Uuid),
) -> Value {
    let (seller, buyer) = if side == "seller" {
        (("tenant", tenant), (kind, other))
    } else {
        ((kind, other), ("tenant", tenant))
    };
    let body = json!({"stage": stage, "seller_kind": seller.0, "seller_id": seller.1, "buyer_kind": buyer.0, "buyer_id": buyer.1,
        "status": "draft", "date": "2026-10-22", "due_date": "2027-12-01", "currency": "USD"});
    let trade = post(app, format!("/api/v1/tenants/{tenant}/trades"), body).await;
    let line = json!({"trade_id": trade["id"], "position": 1, "description": "Tooth cleaning", "quantity": "1", "unit_price": 10000000});
    post(app, format!("/api/v1/tenants/{tenant}/tradeLines"), line).await;
    trade
}

async fn invoiced(app: &Router, tenant: Uuid, other: (&str, Uuid)) -> Value {
    let trade = draft(app, tenant, ("invoice", "seller"), other).await;
    verb(app, tenant, &trade, "send").await["number"].clone()
}

dual!(two_businesses_send_one_customer_different_numbers);
async fn two_businesses_send_one_customer_different_numbers(pool: Db) {
    let (acme, blue, customer) = (
        tenant(&pool, Some("Acme Clinic")).await,
        tenant(&pool, Some("Blue Spa")).await,
        tenant(&pool, Some("Ada")).await,
    );
    let app = app(&pool, &[acme, blue], Formats::default());
    let numbers = [
        invoiced(&app, acme, ("tenant", customer)).await,
        invoiced(&app, blue, ("tenant", customer)).await,
        invoiced(&app, acme, ("tenant", customer)).await,
    ];
    assert_eq!(numbers, ["AC-2026-0001", "BS-2026-0001", "AC-2026-0002"]);
}

dual!(the_counterparty_is_the_other_party_client_or_tenant_seller_or_buyer);
async fn the_counterparty_is_the_other_party_client_or_tenant_seller_or_buyer(pool: Db) {
    let (mine, other) = (
        tenant(&pool, Some("Acme Clinic")).await,
        tenant(&pool, Some("Blue Spa")).await,
    );
    let supplier = client(&pool, mine, "Copper Works").await;
    let formats = Formats::new(
        "{counterparty:letters}-{count:4}"
            .parse::<TradeNumbering>()
            .unwrap(),
        payments(),
    );
    let app = app(&pool, &[mine], formats);
    assert_eq!(
        invoiced(&app, mine, ("client", supplier)).await,
        "COPP-0001"
    );
    assert_eq!(
        invoiced(&app, mine, ("tenant", other)).await,
        "BLUE-0002",
        "one count for the tenant"
    );
    let order = draft(&app, mine, ("order", "buyer"), ("client", supplier)).await;
    assert_eq!(
        verb(&app, mine, &order, "send").await["number"],
        "COPP-0003",
        "the tenant buys"
    );
}

dual!(the_apps_own_function_makes_the_whole_number);
async fn the_apps_own_function_makes_the_whole_number(pool: Db) {
    let mine = tenant(&pool, Some("Acme Clinic")).await;
    let ada = client(&pool, mine, "Ada").await;
    let app = app(&pool, &[mine], Formats::new(own, payments()));
    assert_eq!(
        [
            invoiced(&app, mine, ("client", ada)).await,
            invoiced(&app, mine, ("client", ada)).await
        ],
        ["Acme Clinic/Ada/10-26/1", "Acme Clinic/Ada/10-26/2"]
    );
}

dual!(a_tenant_without_a_name_sends_inv);
async fn a_tenant_without_a_name_sends_inv(pool: Db) {
    let mine = tenant(&pool, None).await;
    let ada = client(&pool, mine, "Ada").await;
    assert_eq!(
        invoiced(
            &app(&pool, &[mine], Formats::default()),
            mine,
            ("client", ada)
        )
        .await,
        "INV-2026-0001"
    );
}

dual!(a_trade_keeps_its_number_from_the_quote_to_the_receipt);
async fn a_trade_keeps_its_number_from_the_quote_to_the_receipt(pool: Db) {
    let mine = tenant(&pool, Some("Acme Clinic")).await;
    let ada = client(&pool, mine, "Ada").await;
    let app = app(&pool, &[mine], Formats::default());
    let quote = draft(&app, mine, ("quote", "seller"), ("client", ada)).await;
    assert_eq!(
        verb(&app, mine, &quote, "send").await["number"],
        "AC-2026-0001"
    );

    Db::query("UPDATE tenants SET name = 'Zen Dental' WHERE id = $1")
        .bind(mine)
        .execute(&pool)
        .await
        .unwrap();
    let mut seen = Vec::new();
    for step in ["accept", "send", "accept", "send"] {
        let trade = verb(&app, mine, &quote, step).await;
        seen.push((trade["stage"].clone(), trade["number"].clone()));
    }
    let kept = json!("AC-2026-0001");
    assert_eq!(
        seen,
        ["order", "order", "invoice", "invoice"].map(|stage| (json!(stage), kept.clone()))
    );

    let payment = json!({"trade_id": quote["id"], "amount": 10000000, "currency": "USD", "method": "cash", "status": "succeeded", "date": "2026-10-23"});
    assert_eq!(
        post(&app, format!("/api/v1/tenants/{mine}/payments"), payment).await["number"],
        "PAY-0001",
        "payments are numbered as before"
    );
    let (stage, number): (String, String) =
        Db::query_as("SELECT stage, number FROM billing_trades WHERE tenant_id = $1")
            .bind(mine)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        (stage.as_str(), number.as_str()),
        ("receipt", "AC-2026-0001")
    );
    assert_eq!(
        invoiced(&app, mine, ("client", ada)).await,
        "ZD-2026-0002",
        "the next trade takes the new name and the next count"
    );
}
