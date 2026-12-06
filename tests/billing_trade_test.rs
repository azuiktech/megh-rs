//! docs/TPD-billing.md section 8: one trade from the RFQ to the receipt. Its stage moves forward while its id and
//! number stay; each send is answered by the other side with `:revise`, `:accept` or `:decline`; the owner moves for
//! itself and for a client party, not for another tenant; accepting a quote expires the buyer's other quotes with the
//! same reference; a paid invoice is a receipt; every change is in the audit log against the trade's id.

#[macro_use]
mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn;
use axum::{Extension, Router};
use megh::auth::rest::AppContext;
use megh::billing::ids::{Formats, Middle, Numbering};
use megh::{authorizer, Grant};
use serde_json::{json, Value};
use megh::Db;
use tower::util::MapRequestLayer;
use tower::{Layer, ServiceExt};
use uuid::Uuid;

async fn tenant(pool: &Db, name: &str) -> Uuid {
    Db::query_scalar("INSERT INTO tenants (name) VALUES ($1) RETURNING id").bind(name).fetch_one(pool).await.unwrap()
}

async fn client(pool: &Db, tenant: Uuid, name: &str) -> Uuid {
    Db::query_scalar("INSERT INTO clients (tenant_id, id, first_name, last_name, name, role) VALUES ($1, $2, $3, 'X', $3, 'supplier') RETURNING id")
        .bind(tenant)
        .bind(Uuid::now_v7())
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

fn app(pool: Db, tenant: Uuid) -> Router {
    let formats = Formats::new(Numbering::new("T", "-", Middle::None, 4).unwrap(), Numbering::new("PAY", "-", Middle::None, 4).unwrap());
    let (api, _) = megh::billing::router().split_for_parts();
    let grants = [format!("tenants:read:{tenant}"), "invoices:*".into(), "invoiceLines:*".into(), "payments:*".into()];
    Router::new()
        .nest("/api/v1", api.layer(from_fn(authorizer)))
        .layer(Extension(grants.iter().map(Grant::new).collect::<Vec<_>>()))
        .layer(Extension(formats))
        .with_state(AppContext { pool })
}

async fn call(app: &Router, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder().method(method).uri(uri);
    let request = match body {
        Value::Null => request.body(Body::empty()),
        body => request.header("content-type", "application/json").body(Body::from(body.to_string())),
    };
    let service = MapRequestLayer::new(megh::booking::rewrite_aip_136).layer(app.clone());
    let response = service.oneshot(request.unwrap()).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// A draft RFQ of the tenant `mine` to `seller`, with one unpriced line; its id.
async fn rfq(app: &Router, mine: Uuid, seller_kind: &str, seller: Uuid, reference: &str) -> Uuid {
    let body = json!({"stage": "rfq", "buyer_kind": "tenant", "buyer_id": mine, "seller_kind": seller_kind, "seller_id": seller,
        "status": "draft", "date": "2026-12-06", "due_date": "2026-12-20", "currency": "USD", "reference": reference});
    let (status, created) = call(app, "POST", &format!("/api/v1/tenants/{mine}/invoices"), body).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id: Uuid = created["id"].as_str().unwrap().parse().unwrap();
    let line = json!({"invoice_id": id, "position": 1, "description": "Hair colour", "quantity": "10"});
    let (status, added) = call(app, "POST", &format!("/api/v1/tenants/{mine}/invoiceLines"), line).await;
    assert_eq!(status, StatusCode::OK, "{added}");
    id
}

async fn verb(app: &Router, mine: Uuid, id: Uuid, verb: &str) -> (StatusCode, Value) {
    call(app, "POST", &format!("/api/v1/tenants/{mine}/invoices/{id}:{verb}"), json!({})).await
}

async fn ok(app: &Router, mine: Uuid, id: Uuid, name: &str) -> Value {
    let (status, trade) = verb(app, mine, id, name).await;
    assert_eq!(status, StatusCode::OK, ":{name} {trade}");
    trade
}

async fn get(app: &Router, mine: Uuid, id: Uuid) -> Value {
    call(app, "GET", &format!("/api/v1/tenants/{mine}/invoices/{id}"), Value::Null).await.1
}

/// Prices every line of the trade at `price` a unit.
async fn price(app: &Router, mine: Uuid, id: Uuid, price: i64) -> StatusCode {
    let filter = format!("/api/v1/tenants/{mine}/invoiceLines?filter=invoice_id%20%3D%20%22{id}%22");
    let (_, page) = call(app, "GET", &filter, Value::Null).await;
    let mut last = StatusCode::OK;
    for line in page["items"].as_array().unwrap() {
        let uri = format!("/api/v1/tenants/{mine}/invoiceLines/{}", line["id"].as_str().unwrap());
        last = call(app, "PATCH", &uri, json!({"unit_price": price})).await.0;
    }
    last
}

fn state(trade: &Value) -> (Value, Value, Value) {
    (trade["stage"].clone(), trade["status"].clone(), trade["sent_by"].clone())
}

dual!(a_trade_goes_from_rfq_to_receipt_with_one_number);
async fn a_trade_goes_from_rfq_to_receipt_with_one_number(pool: Db) {
    let mine = tenant(&pool, "Salon").await;
    let wholesaler = client(&pool, mine, "Colour Wholesale").await;
    let app = app(pool.clone(), mine);
    let id = rfq(&app, mine, "client", wholesaler, "").await;

    let sent = ok(&app, mine, id, "send").await;
    assert_eq!(state(&sent), (json!("rfq"), json!("sent"), json!("buyer")), "the buyer sends the RFQ without prices");
    assert_eq!((sent["number"].clone(), sent["total"].clone()), (json!("T-0001"), json!(0)));

    let quoting = ok(&app, mine, id, "accept").await;
    assert_eq!(state(&quoting), (json!("quote"), json!("draft"), json!("buyer")), "the supplier takes it up and writes the quote");
    assert_eq!(verb(&app, mine, id, "send").await.0, StatusCode::BAD_REQUEST, "a quote has prices");
    assert_eq!(price(&app, mine, id, 12_000_000).await, StatusCode::OK);
    let quoted = ok(&app, mine, id, "send").await;
    assert_eq!(state(&quoted), (json!("quote"), json!("sent"), json!("seller")));
    assert_eq!((quoted["number"].clone(), quoted["total"].clone()), (json!("T-0001"), json!(120_000_000)), "the number stays");

    let countering = ok(&app, mine, id, "revise").await;
    assert_eq!(state(&countering), (json!("quote"), json!("draft"), json!("seller")), "the buyer counters");
    assert_eq!(price(&app, mine, id, 10_000_000).await, StatusCode::OK);
    let countered = ok(&app, mine, id, "send").await;
    assert_eq!((state(&countered), countered["total"].clone()), ((json!("quote"), json!("sent"), json!("buyer")), json!(100_000_000)));

    let ordering = ok(&app, mine, id, "accept").await;
    assert_eq!(state(&ordering), (json!("order"), json!("draft"), json!("seller")), "the buyer writes the order");
    assert_eq!(state(&ok(&app, mine, id, "send").await), (json!("order"), json!("sent"), json!("buyer")));
    let billing = ok(&app, mine, id, "accept").await;
    assert_eq!(state(&billing), (json!("invoice"), json!("draft"), json!("buyer")), "the seller writes the invoice");
    let billed = ok(&app, mine, id, "send").await;
    assert_eq!((state(&billed), billed["balance_due"].clone()), ((json!("invoice"), json!("sent"), json!("seller")), json!(100_000_000)));
    assert_eq!(verb(&app, mine, id, "accept").await.0, StatusCode::CONFLICT, "an invoice is paid, not accepted");

    let payment = json!({"invoice_id": id, "date": "2026-12-10", "amount": 100_000_000, "method": "bank_transfer", "status": "succeeded"});
    let (status, paid) = call(&app, "POST", &format!("/api/v1/tenants/{mine}/payments"), payment).await;
    assert_eq!(status, StatusCode::OK, "{paid}");
    let receipt = get(&app, mine, id).await;
    assert_eq!((receipt["stage"].clone(), receipt["balance_due"].clone(), receipt["number"].clone()), (json!("receipt"), json!(0), json!("T-0001")));
    let uri = format!("/api/v1/tenants/{mine}/payments/{}", paid["id"].as_str().unwrap());
    assert_eq!(call(&app, "PATCH", &uri, json!({"refunded": 40_000_000})).await.0, StatusCode::OK);
    assert_eq!(get(&app, mine, id).await["stage"], "invoice", "a refund leaves something due again");

    let history: i64 = Db::query_scalar("SELECT count(*) FROM audit_entries WHERE table_name = 'billing_invoices' AND record_id = $1")
        .bind(id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(history >= 12, "every change, the verbs and payments included, is in the audit log against its id: {history}");
}

dual!(only_a_sent_trade_is_answered_and_a_declined_one_ends);
async fn only_a_sent_trade_is_answered_and_a_declined_one_ends(pool: Db) {
    let mine = tenant(&pool, "Salon").await;
    let wholesaler = client(&pool, mine, "Colour Wholesale").await;
    let app = app(pool.clone(), mine);
    let id = rfq(&app, mine, "client", wholesaler, "").await;
    for name in ["revise", "accept", "decline", "void"] {
        assert_eq!(verb(&app, mine, id, name).await.0, StatusCode::CONFLICT, "a draft is not {name}d");
    }
    ok(&app, mine, id, "send").await;
    assert_eq!(verb(&app, mine, id, "send").await.0, StatusCode::CONFLICT, "sent twice");
    let declined = ok(&app, mine, id, "decline").await;
    assert_eq!(state(&declined), (json!("rfq"), json!("declined"), json!("buyer")));
    for name in ["send", "revise", "accept", "decline", "void"] {
        assert_eq!(verb(&app, mine, id, name).await.0, StatusCode::CONFLICT, "a declined trade is not {name}d");
    }
    assert_eq!(verb(&app, mine, Uuid::now_v7(), "accept").await.0, StatusCode::NOT_FOUND);
}

dual!(accepting_one_suppliers_quote_expires_the_others_for_the_same_reference);
async fn accepting_one_suppliers_quote_expires_the_others_for_the_same_reference(pool: Db) {
    let mine = tenant(&pool, "Salon").await;
    let (first, second, third) = (client(&pool, mine, "First").await, client(&pool, mine, "Second").await, client(&pool, mine, "Third").await);
    let app = app(pool.clone(), mine);
    let trades = [rfq(&app, mine, "client", first, "RFQ-7").await, rfq(&app, mine, "client", second, "RFQ-7").await, rfq(&app, mine, "client", third, "RFQ-7").await];
    let elsewhere = rfq(&app, mine, "client", second, "RFQ-8").await;
    for id in trades.iter().chain([&elsewhere]) {
        ok(&app, mine, *id, "send").await;
    }
    let numbers: Vec<Value> = numbers_of(&app, mine, &trades).await;
    assert_eq!(numbers, [json!("T-0001"), json!("T-0002"), json!("T-0003")], "each supplier's copy is a trade of its own");
    for id in &trades[..2] {
        ok(&app, mine, *id, "accept").await;
        price(&app, mine, *id, 5_000_000).await;
        ok(&app, mine, *id, "send").await;
    }

    let ordering = ok(&app, mine, trades[0], "accept").await;
    assert_eq!(state(&ordering), (json!("order"), json!("draft"), json!("seller")));
    assert_eq!(state(&get(&app, mine, trades[1]).await), (json!("quote"), json!("expired"), json!("seller")), "the other quote");
    assert_eq!(state(&get(&app, mine, trades[2]).await), (json!("rfq"), json!("expired"), json!("buyer")), "the RFQ never quoted");
    assert_eq!(get(&app, mine, elsewhere).await["status"], "sent", "another reference is untouched");
    assert_eq!(verb(&app, mine, trades[1], "accept").await.0, StatusCode::CONFLICT, "an expired quote is not accepted");
}

async fn numbers_of(app: &Router, mine: Uuid, ids: &[Uuid]) -> Vec<Value> {
    let mut numbers = vec![];
    for id in ids {
        numbers.push(get(app, mine, *id).await["number"].clone());
    }
    numbers
}

dual!(another_tenant_makes_its_own_moves);
async fn another_tenant_makes_its_own_moves(pool: Db) {
    let (mine, supplier) = (tenant(&pool, "Salon").await, tenant(&pool, "Wholesaler").await);
    let app = app(pool.clone(), mine);
    let id = rfq(&app, mine, "tenant", supplier, "").await;
    ok(&app, mine, id, "send").await;
    for name in ["revise", "accept", "decline"] {
        assert_eq!(verb(&app, mine, id, name).await.0, StatusCode::CONFLICT, "the supplier tenant answers, not the buyer: {name}");
    }

    Db::query("UPDATE billing_invoices SET stage = 'quote', status = 'draft' WHERE id = $1").bind(id).execute(&pool).await.unwrap();
    let item = format!("/api/v1/tenants/{mine}/invoices/{id}");
    assert_eq!(call(&app, "PATCH", &item, json!({"comments": "mine now"})).await.0, StatusCode::CONFLICT, "the supplier writes the quote");
    assert_eq!(price(&app, mine, id, 1).await, StatusCode::CONFLICT, "nor its lines");
    assert_eq!(verb(&app, mine, id, "send").await.0, StatusCode::CONFLICT, "nor sends it");
}
