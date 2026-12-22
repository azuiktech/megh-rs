//! S3 (docs/TPD-billing.md): `:open` (another name for `:send`) and `:void` a trade over HTTP. `:open` needs a line, takes the number from
//! the app's `Ids`, fixes the totals of the lines and the trade, keeps `bill_to`, and the trade is then locked;
//! `:void` is for a sent trade nothing was paid on.

#[macro_use]
mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn;
use axum::{Extension, Router};
use megh::Db;
use megh::auth::rest::AppContext;
use megh::billing::ids::{Formats, Middle, Numbering};
use megh::{Grant, authorizer};
use serde_json::{Value, json};
use tower::util::MapRequestLayer;
use tower::{Layer, ServiceExt};
use uuid::Uuid;

async fn tenant(pool: &Db, name: &str) -> Uuid {
    Db::query_scalar("INSERT INTO tenants (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

fn formats() -> Formats {
    Formats::new(
        Numbering::new("INV", "-", Middle::Year, 4).unwrap(),
        Numbering::new("PAY", "-", Middle::None, 4).unwrap(),
    )
}

fn app_with(pool: Db, grants: &[String], formats: Option<Formats>) -> Router {
    let (api, _) = megh::billing::router().split_for_parts();
    let router = Router::new()
        .nest("/api/v1", api.layer(from_fn(authorizer)))
        .layer(Extension(grants.iter().map(Grant::new).collect::<Vec<_>>()));
    let router = match formats {
        Some(formats) => router.layer(Extension(formats)),
        None => router,
    };
    router.with_state(AppContext { pool })
}

fn app(pool: Db, tenant: Uuid) -> Router {
    app_with(pool, &grants(tenant), Some(formats()))
}

fn grants(tenant: Uuid) -> Vec<String> {
    vec![
        format!("tenants:read:{tenant}"),
        "trades:*".into(),
        "tradeLines:*".into(),
        "taxes:*".into(),
    ]
}

async fn call(app: &Router, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder().method(method).uri(uri);
    let request = match body {
        Value::Null => request.body(Body::empty()),
        body => request
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
    };
    let service = MapRequestLayer::new(megh::booking::rewrite_aip_136).layer(app.clone());
    let response = service.oneshot(request.unwrap()).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn path(tenant: Uuid, collection: &str) -> String {
    format!("/api/v1/tenants/{tenant}/{collection}")
}

async fn draft(app: &Router, tenant: Uuid, customer: Uuid, date: &str) -> Uuid {
    let body = json!({"seller_kind": "tenant", "seller_id": tenant, "buyer_kind": "tenant", "buyer_id": customer, "status": "draft", "date": date, "due_date": "2027-12-01", "currency": "USD"});
    let (status, created) = call(app, "POST", &path(tenant, "trades"), body).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    created["id"].as_str().unwrap().parse().unwrap()
}

async fn add_line(app: &Router, tenant: Uuid, trade: Uuid, extra: Value) -> Value {
    let mut body = json!({"trade_id": trade, "position": 1, "description": "Tooth cleaning", "quantity": "1", "unit_price": 10000000});
    body.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let (status, created) = call(app, "POST", &path(tenant, "tradeLines"), body).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    created
}

async fn stored_line(app: &Router, tenant: Uuid, row: &Value) -> Value {
    call(
        app,
        "GET",
        &format!(
            "{}/{}",
            path(tenant, "tradeLines"),
            row["id"].as_str().unwrap()
        ),
        Value::Null,
    )
    .await
    .1
}

async fn with_one_line(app: &Router, tenant: Uuid, customer: Uuid, date: &str) -> Uuid {
    let trade = draft(app, tenant, customer, date).await;
    add_line(app, tenant, trade, json!({})).await;
    trade
}

async fn verb(app: &Router, tenant: Uuid, trade: Uuid, verb: &str) -> (StatusCode, Value) {
    call(
        app,
        "POST",
        &format!("/api/v1/tenants/{tenant}/trades/{trade}:{verb}"),
        json!({}),
    )
    .await
}

dual!(opening_numbers_the_trade_and_fixes_the_totals);
async fn opening_numbers_the_trade_and_fixes_the_totals(pool: Db) {
    let (mine, customer) = (tenant(&pool, "Clinic").await, tenant(&pool, "Ada").await);
    let app = app(pool.clone(), mine);
    let (_, tax) = call(
        &app,
        "POST",
        &path(mine, "taxes"),
        json!({"name": "Sales tax", "rate": "7.5"}),
    )
    .await;
    let address = json!({"line_1": "1 Main St", "line_2": null, "city": "Austin", "region": "TX", "postal_code": "78701", "country": "US"});
    let (_, created) = call(&app, "POST", &path(mine, "trades"), json!({"seller_kind": "tenant", "seller_id": mine, "buyer_kind": "tenant", "buyer_id": customer, "status": "draft", "date": "2026-10-22", "due_date": "2026-11-21", "currency": "USD", "bill_to": address, "comments": "thanks"})).await;
    let trade: Uuid = created["id"].as_str().unwrap().parse().unwrap();
    let first = add_line(
        &app,
        mine,
        trade,
        json!({"quantity": "3", "unit_price": 9990000, "discount": "10", "tax_ids": [tax["id"]]}),
    )
    .await;
    let second = add_line(
        &app,
        mine,
        trade,
        json!({"position": 2, "description": "Whitening", "unit_price": 80000000}),
    )
    .await;

    let (status, opened) = verb(&app, mine, trade, "open").await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    assert_eq!(
        (opened["status"].clone(), opened["sent_by"].clone()),
        (json!("sent"), json!("seller"))
    );
    assert_eq!(
        opened["number"], "INV-2026-0001",
        "the scope is the year of the trade date"
    );
    assert_eq!(
        (
            opened["sub_total"].clone(),
            opened["tax_total"].clone(),
            opened["total"].clone()
        ),
        (json!(106970000), json!(2020000), json!(108990000))
    );
    assert_eq!(
        (opened["amount_paid"].clone(), opened["balance_due"].clone()),
        (json!(0), json!(108990000))
    );
    assert_eq!(
        (
            opened["bill_to"].clone(),
            opened["comments"].clone(),
            opened["buyer_id"].clone()
        ),
        (address, json!("thanks"), json!(customer)),
        "what the draft had is kept"
    );

    let (one, two) = (
        stored_line(&app, mine, &first).await,
        stored_line(&app, mine, &second).await,
    );
    assert_eq!(
        (one["sub_total"].clone(), one["total"].clone()),
        (json!(26970000), json!(28990000)),
        "the lines keep their totals"
    );
    assert_eq!(
        (two["sub_total"].clone(), two["total"].clone()),
        (json!(80000000), json!(80000000))
    );

    let stored = call(
        &app,
        "GET",
        &format!("{}/{trade}", path(mine, "trades")),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(stored["number"], "INV-2026-0001");
}

dual!(numbers_follow_the_tenants_ids_and_the_trade_date);
async fn numbers_follow_the_tenants_ids_and_the_trade_date(pool: Db) {
    let (mine, other, customer) = (
        tenant(&pool, "Clinic").await,
        tenant(&pool, "Other").await,
        tenant(&pool, "Ada").await,
    );
    let app = app_with(
        pool.clone(),
        &[grants(mine), grants(other)].concat(),
        Some(formats()),
    );
    let number = |opened: (StatusCode, Value)| opened.1["number"].as_str().unwrap().to_string();

    let first = with_one_line(&app, mine, customer, "2026-10-22").await;
    let second = with_one_line(&app, mine, customer, "2026-12-31").await;
    let next_year = with_one_line(&app, mine, customer, "2027-01-03").await;
    let theirs = with_one_line(&app, other, customer, "2026-10-22").await;
    let numbers = [
        number(verb(&app, mine, first, "open").await),
        number(verb(&app, mine, second, "open").await),
        number(verb(&app, mine, next_year, "open").await),
        number(verb(&app, other, theirs, "open").await),
    ];
    assert_eq!(
        numbers,
        [
            "INV-2026-0001",
            "INV-2026-0002",
            "INV-2027-0001",
            "INV-2026-0001"
        ]
    );
}

dual!(a_trade_that_cannot_be_opened_stays_a_draft_and_keeps_its_number_free);
async fn a_trade_that_cannot_be_opened_stays_a_draft_and_keeps_its_number_free(pool: Db) {
    let (mine, other, customer) = (
        tenant(&pool, "Clinic").await,
        tenant(&pool, "Other").await,
        tenant(&pool, "Ada").await,
    );
    let app = app_with(
        pool.clone(),
        &[grants(mine), grants(other)].concat(),
        Some(formats()),
    );

    let empty = draft(&app, mine, customer, "2026-10-22").await;
    assert_eq!(
        verb(&app, mine, empty, "open").await.0,
        StatusCode::CONFLICT,
        "no line"
    );
    let unknown_tax = draft(&app, mine, customer, "2026-10-22").await;
    add_line(
        &app,
        mine,
        unknown_tax,
        json!({"tax_ids": [Uuid::now_v7()]}),
    )
    .await;
    assert_eq!(
        verb(&app, mine, unknown_tax, "open").await.0,
        StatusCode::BAD_REQUEST,
        "a tax that does not exist"
    );
    let (_, theirs) = call(
        &app,
        "POST",
        &path(other, "taxes"),
        json!({"name": "Theirs", "rate": "5"}),
    )
    .await;
    let foreign_tax = draft(&app, mine, customer, "2026-10-22").await;
    add_line(&app, mine, foreign_tax, json!({"tax_ids": [theirs["id"]]})).await;
    assert_eq!(
        verb(&app, mine, foreign_tax, "open").await.0,
        StatusCode::BAD_REQUEST,
        "another tenant's tax"
    );
    let (_, gone) = call(
        &app,
        "POST",
        &path(mine, "taxes"),
        json!({"name": "Gone", "rate": "5"}),
    )
    .await;
    assert_eq!(
        call(
            &app,
            "DELETE",
            &format!("{}/{}", path(mine, "taxes"), gone["id"].as_str().unwrap()),
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    let deleted_tax = draft(&app, mine, customer, "2026-10-22").await;
    add_line(&app, mine, deleted_tax, json!({"tax_ids": [gone["id"]]})).await;
    assert_eq!(
        verb(&app, mine, deleted_tax, "open").await.0,
        StatusCode::BAD_REQUEST,
        "a deleted tax"
    );
    for trade in [empty, unknown_tax, foreign_tax, deleted_tax] {
        let stored = call(
            &app,
            "GET",
            &format!("{}/{trade}", path(mine, "trades")),
            Value::Null,
        )
        .await
        .1;
        assert_eq!(
            (stored["status"].clone(), stored["number"].clone()),
            (json!("draft"), Value::Null),
            "still a draft"
        );
    }

    let good = with_one_line(&app, mine, customer, "2026-10-22").await;
    assert_eq!(
        verb(&app, mine, good, "open").await.1["number"],
        "INV-2026-0001",
        "no number was used up by the ones that failed"
    );
    assert_eq!(
        verb(&app, mine, good, "open").await.0,
        StatusCode::CONFLICT,
        "already open"
    );
    assert_eq!(
        verb(&app, mine, Uuid::now_v7(), "open").await.0,
        StatusCode::NOT_FOUND
    );
    let theirs_trade = with_one_line(&app, other, customer, "2026-10-22").await;
    assert_eq!(
        verb(&app, mine, theirs_trade, "open").await.0,
        StatusCode::NOT_FOUND,
        "another tenant's trade"
    );
    assert_eq!(
        call(
            &app,
            "POST",
            &format!("/api/v1/tenants/{mine}/trades/{good}:close"),
            json!({})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST,
        "an unknown verb"
    );
}

dual!(an_open_trade_is_locked);
async fn an_open_trade_is_locked(pool: Db) {
    let (mine, customer) = (tenant(&pool, "Clinic").await, tenant(&pool, "Ada").await);
    let app = app(pool.clone(), mine);
    let trade = with_one_line(&app, mine, customer, "2026-10-22").await;
    verb(&app, mine, trade, "open").await;
    let item = format!("{}/{trade}", path(mine, "trades"));
    assert_eq!(
        call(&app, "PATCH", &item, json!({"comments": "late"}))
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&app, "DELETE", &item, Value::Null).await.0,
        StatusCode::CONFLICT
    );
    let line = json!({"trade_id": trade, "position": 2, "description": "More", "quantity": "1", "unit_price": 1});
    assert_eq!(
        call(&app, "POST", &path(mine, "tradeLines"), line).await.0,
        StatusCode::CONFLICT
    );
}

dual!(voiding_an_open_trade_nothing_was_paid_on);
async fn voiding_an_open_trade_nothing_was_paid_on(pool: Db) {
    let (mine, other, customer) = (
        tenant(&pool, "Clinic").await,
        tenant(&pool, "Other").await,
        tenant(&pool, "Ada").await,
    );
    let app = app_with(
        pool.clone(),
        &[grants(mine), grants(other)].concat(),
        Some(formats()),
    );

    let unpaid = with_one_line(&app, mine, customer, "2026-10-22").await;
    assert_eq!(
        verb(&app, mine, unpaid, "void").await.0,
        StatusCode::CONFLICT,
        "a draft is deleted, not voided"
    );
    let number = verb(&app, mine, unpaid, "open").await.1["number"].clone();
    let (status, voided) = verb(&app, mine, unpaid, "void").await;
    assert_eq!(
        (status, voided["status"].clone(), voided["number"].clone()),
        (StatusCode::OK, json!("void"), number),
        "{voided}"
    );
    assert_eq!(
        verb(&app, mine, unpaid, "void").await.0,
        StatusCode::CONFLICT,
        "void twice"
    );
    assert_eq!(
        verb(&app, mine, unpaid, "open").await.0,
        StatusCode::CONFLICT,
        "a void trade is not opened"
    );

    let paid = with_one_line(&app, mine, customer, "2026-10-22").await;
    verb(&app, mine, paid, "open").await;
    Db::query("UPDATE billing_trades SET amount_paid = 1000000, balance_due = balance_due - 1000000 WHERE id = $1").bind(paid).execute(&pool).await.unwrap();
    assert_eq!(
        verb(&app, mine, paid, "void").await.0,
        StatusCode::CONFLICT,
        "something was paid"
    );
    assert_eq!(
        verb(&app, mine, Uuid::now_v7(), "void").await.0,
        StatusCode::NOT_FOUND
    );
    let theirs = with_one_line(&app, other, customer, "2026-10-22").await;
    verb(&app, other, theirs, "open").await;
    assert_eq!(
        verb(&app, mine, theirs, "void").await.0,
        StatusCode::NOT_FOUND,
        "another tenant's trade"
    );
}

dual!(trades_opened_at_the_same_time_get_different_numbers);
async fn trades_opened_at_the_same_time_get_different_numbers(pool: Db) {
    let (mine, customer) = (tenant(&pool, "Clinic").await, tenant(&pool, "Ada").await);
    let app = app(pool.clone(), mine);
    let mut trades = vec![];
    for _ in 0..10 {
        trades.push(with_one_line(&app, mine, customer, "2026-10-22").await);
    }
    let tasks: Vec<_> = trades
        .into_iter()
        .map(|trade| {
            let app = app.clone();
            tokio::spawn(async move { verb(&app, mine, trade, "open").await })
        })
        .collect();
    let mut numbers = vec![];
    for task in tasks {
        let (status, opened) = task.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{opened}");
        numbers.push(opened["number"].as_str().unwrap().to_string());
    }
    numbers.sort();
    let expected: Vec<String> = (1..=10).map(|n| format!("INV-2026-{n:04}")).collect();
    assert_eq!(numbers, expected, "every number once, none skipped");
}

dual!(the_app_must_give_the_router_its_ids);
async fn the_app_must_give_the_router_its_ids(pool: Db) {
    let (mine, customer) = (tenant(&pool, "Clinic").await, tenant(&pool, "Ada").await);
    let without = app_with(pool.clone(), &grants(mine), None);
    let trade = with_one_line(&without, mine, customer, "2026-10-22").await;
    assert_eq!(
        verb(&without, mine, trade, "open").await.0,
        StatusCode::INTERNAL_SERVER_ERROR,
        "no Formats extension"
    );
    let stored = call(
        &without,
        "GET",
        &format!("{}/{trade}", path(mine, "trades")),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(stored["status"], "draft", "nothing changed");
}

dual!(the_verbs_are_guarded_and_documented);
async fn the_verbs_are_guarded_and_documented(pool: Db) {
    let (mine, customer) = (tenant(&pool, "Clinic").await, tenant(&pool, "Ada").await);
    let full = app(pool.clone(), mine);
    let trade = with_one_line(&full, mine, customer, "2026-10-22").await;
    let read_only = app_with(
        pool.clone(),
        &[format!("tenants:read:{mine}"), "trades:read".into()],
        Some(formats()),
    );
    assert_eq!(
        verb(&read_only, mine, trade, "open").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(verb(&full, mine, trade, "open").await.0, StatusCode::OK);

    let (_, api) = megh::billing::router().split_for_parts();
    let item = api
        .paths
        .paths
        .get("/tenants/{tenant_id}/trades/{id}:{verb}")
        .expect("the verbs are documented");
    assert!(item.post.as_ref().is_some_and(|operation| {
        operation
            .security
            .as_ref()
            .is_some_and(|security| !security.is_empty())
    }));
}
