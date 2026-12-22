//! docs/TPD-billing.md section 8: a trade has a buyer and a seller, one of them the tenant, the other a client of the
//! tenant or a tenant. A purchase order is a trade the tenant buys, at the order stage.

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

async fn client(pool: &Db, tenant: Uuid, name: &str, role: Option<&str>) -> Uuid {
    Db::query_scalar(
        "INSERT INTO clients (tenant_id, id, first_name, last_name, name, role) VALUES ($1, uuidv7(), $2, 'X', $2, $3) RETURNING id",
    ).sqlite("INSERT INTO clients (tenant_id, id, first_name, last_name, name, role) VALUES ($1, (unhex(printf('%012x', CAST(unixepoch('subsec') * 1000 AS INTEGER)) || '7' || substr(hex(randomblob(2)), 2, 3) || substr('89ab', 1 + abs(random()) % 4, 1) || substr(hex(randomblob(2)), 2, 3) || hex(randomblob(6)))), $2, 'X', $2, $3) RETURNING id",)
    .bind(tenant)
    .bind(name)
    .bind(role)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn app(pool: Db, tenant: Uuid) -> Router {
    let formats = Formats::new(
        Numbering::new("INV", "-", Middle::Year, 4).unwrap(),
        Numbering::new("PAY", "-", Middle::None, 4).unwrap(),
    );
    let (api, _) = megh::billing::router().split_for_parts();
    let grants = vec![
        Grant::new(format!("tenants:read:{tenant}")),
        Grant::new("trades:*"),
    ];
    Router::new()
        .nest("/api/v1", api.layer(from_fn(authorizer)))
        .layer(Extension(grants))
        .layer(Extension(formats))
        .with_state(AppContext { pool })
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

fn draft(mine: Uuid, buyer_kind: &str, buyer: Uuid) -> Value {
    json!({"seller_kind": "tenant", "seller_id": mine, "buyer_kind": buyer_kind, "buyer_id": buyer, "status": "draft", "date": "2026-10-27", "due_date": "2026-11-26", "currency": "USD"})
}

/// The tenant buys from `seller`.
fn bought(mine: Uuid, seller_kind: &str, seller: Uuid) -> Value {
    json!({"buyer_kind": "tenant", "buyer_id": mine, "seller_kind": seller_kind, "seller_id": seller, "status": "draft", "date": "2026-10-27", "due_date": "2026-11-26", "currency": "USD"})
}

dual!(a_trade_is_between_the_tenant_and_a_client_or_a_tenant);
async fn a_trade_is_between_the_tenant_and_a_client_or_a_tenant(pool: Db) {
    let mine = tenant(&pool, "Salon").await;
    let other = tenant(&pool, "Other salon").await;
    let ada = client(&pool, mine, "Ada", None).await;
    let theirs = client(&pool, other, "Bea", None).await;
    let app = app(pool, mine);
    let trades = format!("/api/v1/tenants/{mine}/trades");

    let (status, to_ada) = call(&app, "POST", &trades, draft(mine, "client", ada)).await;
    assert_eq!(status, StatusCode::OK, "{to_ada}");
    assert_eq!(
        (
            to_ada["stage"].clone(),
            to_ada["buyer_kind"].clone(),
            to_ada["buyer_id"].clone(),
            to_ada["seller_id"].clone(),
            to_ada["sent_by"].clone(),
            to_ada["reference"].clone()
        ),
        (
            json!("invoice"),
            json!("client"),
            json!(ada),
            json!(mine),
            Value::Null,
            json!("")
        ),
        "a trade unless told"
    );
    assert_eq!(
        (to_ada["kind"].clone(), to_ada["party_id"].clone()),
        (Value::Null, Value::Null),
        "buyer and seller replace kind and party"
    );

    let (status, to_tenant) = call(&app, "POST", &trades, draft(mine, "tenant", other)).await;
    assert_eq!(status, StatusCode::OK, "{to_tenant}");
    let (status, from_tenant) = call(&app, "POST", &trades, bought(mine, "tenant", other)).await;
    assert_eq!(status, StatusCode::OK, "{from_tenant}");

    for (case, body) in [
        ("another tenant's client", draft(mine, "client", theirs)),
        ("no such client", draft(mine, "client", Uuid::now_v7())),
        ("no such tenant", draft(mine, "tenant", Uuid::now_v7())),
        ("a client named as a tenant", draft(mine, "tenant", ada)),
        ("an unknown party kind", draft(mine, "supplier", ada)),
        ("the tenant on both sides", draft(mine, "tenant", mine)),
        ("the tenant on neither side", bought(other, "client", ada)),
        ("a receipt is not raised", {
            let mut body = draft(mine, "client", ada);
            body["stage"] = json!("receipt");
            body
        }),
        ("sent_by is set by sending", {
            let mut body = draft(mine, "client", ada);
            body["sent_by"] = json!("seller");
            body
        }),
    ] {
        assert_eq!(
            call(&app, "POST", &trades, body).await.0,
            StatusCode::BAD_REQUEST,
            "{case}"
        );
    }

    let item = format!("{trades}/{}", to_ada["id"].as_str().unwrap());
    for (field, value) in [
        ("buyer_id", json!(other)),
        ("buyer_kind", json!("tenant")),
        ("seller_id", json!(other)),
        ("stage", json!("order")),
        ("sent_by", json!("seller")),
    ] {
        assert_eq!(
            call(&app, "PATCH", &item, json!({field: value})).await.0,
            StatusCode::BAD_REQUEST,
            "{field} is not patched"
        );
    }
}

dual!(a_purchase_order_is_a_trade_the_tenant_buys_at_the_order_stage);
async fn a_purchase_order_is_a_trade_the_tenant_buys_at_the_order_stage(pool: Db) {
    let mine = tenant(&pool, "Salon").await;
    let wholesaler = client(&pool, mine, "Colour Wholesale", Some("supplier")).await;
    let app = app(pool, mine);
    let trades = format!("/api/v1/tenants/{mine}/trades");
    let address = json!({
        "line_1": "333 Bush Street", "line_2": null, "city": "San Francisco",
        "region": "CA", "postal_code": "94104", "country": "US"
    });

    let mut order = bought(mine, "client", wholesaler);
    order["stage"] = json!("order");
    order["reference"] = json!("PO-1001");
    order["delivery_date"] = json!("2026-11-02");
    order["deliver_to"] = address.clone();
    let (status, po) = call(&app, "POST", &trades, order).await;
    assert_eq!(status, StatusCode::OK, "{po}");
    assert_eq!(
        (
            po["stage"].clone(),
            po["status"].clone(),
            po["buyer_id"].clone(),
            po["reference"].clone(),
            po["delivery_date"].clone(),
            po["deliver_to"].clone()
        ),
        (
            json!("order"),
            json!("draft"),
            json!(mine),
            json!("PO-1001"),
            json!("2026-11-02"),
            address
        )
    );

    let item = format!("{trades}/{}", po["id"].as_str().unwrap());
    let (status, billed) = call(&app, "PATCH", &item, json!({"reference": "WH-77"})).await;
    assert_eq!(
        (status, billed["reference"].clone()),
        (StatusCode::OK, json!("WH-77")),
        "the reference changes while a draft"
    );
    let orders = format!("{trades}?filter=stage%20%3D%20%22order%22");
    let (_, page) = call(&app, "GET", &orders, Value::Null).await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1, "{page}");
}
