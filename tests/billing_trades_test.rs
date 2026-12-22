//! B5d (docs/TPD-billing.md): trades and tradeLines over HTTP. A trade is created as a draft for a customer tenant
//! and changed only while a draft; its lines are locked with it.

#[macro_use]
mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn;
use axum::{Extension, Router};
use megh::Db;
use megh::auth::rest::AppContext;
use megh::{Grant, authorizer};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

async fn tenant(pool: &Db, name: &str) -> Uuid {
    Db::query_scalar("INSERT INTO tenants (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn service(pool: &Db, tenant: Uuid) -> Uuid {
    Db::query_scalar(r#"INSERT INTO services (tenant_id, id, name, steps) VALUES ($1, $2, 'Cleaning', '[{"duration": "PT30M"}]') RETURNING id"#)
        .bind(tenant)
        .bind(Uuid::now_v7())
        .fetch_one(pool)
        .await
        .unwrap()
}

fn app(pool: Db, grants: &[String]) -> Router {
    let (api, _) = megh::billing::router().split_for_parts();
    Router::new()
        .nest("/api/v1", api.layer(from_fn(authorizer)))
        .layer(Extension(grants.iter().map(Grant::new).collect::<Vec<_>>()))
        .with_state(AppContext { pool })
}

fn grants(tenant: Uuid) -> Vec<String> {
    vec![
        format!("tenants:read:{tenant}"),
        "trades:*".into(),
        "tradeLines:*".into(),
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
    let response = app.clone().oneshot(request.unwrap()).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn trade(seller: Uuid, customer: Uuid) -> Value {
    json!({"seller_kind": "tenant", "seller_id": seller, "buyer_kind": "tenant", "buyer_id": customer, "status": "draft", "date": "2026-10-22", "due_date": "2026-11-21", "currency": "USD"})
}

fn with(mut body: Value, extra: Value) -> Value {
    body.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    body
}

fn line(trade: Uuid) -> Value {
    json!({"trade_id": trade, "position": 1, "description": "Tooth cleaning", "quantity": "1.5", "unit_price": 80000000})
}

async fn open(pool: &Db, id: impl ToString) {
    Db::query("UPDATE billing_trades SET status = 'sent', sent_by = 'seller' WHERE id = $1::uuid").sqlite("UPDATE billing_trades SET status = 'sent', sent_by = 'seller' WHERE id = unhex(replace($1, '-', ''))").bind(id.to_string()).execute(pool).await.unwrap();
}

dual!(a_trade_is_created_as_a_draft_for_a_customer_tenant);
async fn a_trade_is_created_as_a_draft_for_a_customer_tenant(pool: Db) {
    let (mine, other, ada) = (
        tenant(&pool, "Clinic").await,
        tenant(&pool, "Other").await,
        tenant(&pool, "Ada").await,
    );
    let app = app(pool.clone(), &grants(mine));
    let trades = format!("/api/v1/tenants/{mine}/trades");

    let (status, created) = call(
        &app,
        "POST",
        &trades,
        with(
            trade(mine, ada),
            json!({"tenant_id": other, "currency": "usd"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(
        (
            created["tenant_id"].clone(),
            created["currency"].clone(),
            created["number"].clone(),
            created["status"].clone()
        ),
        (json!(mine), json!("USD"), Value::Null, json!("draft"))
    );
    assert_eq!(
        (
            created["total"].clone(),
            created["amount_paid"].clone(),
            created["balance_due"].clone(),
            created["comments"].clone()
        ),
        (json!(0), json!(0), json!(0), json!(""))
    );

    let address = json!({"line_1": "1 Main St", "line_2": null, "city": "Austin", "region": "TX", "postal_code": "78701", "country": "US"});
    let (status, with_address) = call(
        &app,
        "POST",
        &trades,
        with(trade(mine, ada), json!({"bill_to": address})),
    )
    .await;
    assert_eq!(
        (status, with_address["bill_to"].clone()),
        (StatusCode::OK, address.clone())
    );

    for status in ["sent", "void"] {
        assert_eq!(
            call(
                &app,
                "POST",
                &trades,
                with(trade(mine, ada), json!({"status": status}))
            )
            .await
            .0,
            StatusCode::BAD_REQUEST,
            "created as {status}"
        );
    }
    let wrong = [
        (
            "a number",
            with(trade(mine, ada), json!({"number": "INV-1"})),
        ),
        ("no customer", trade(mine, Uuid::now_v7())),
        (
            "a bad currency",
            with(trade(mine, ada), json!({"currency": "ZZZ"})),
        ),
        (
            "an incomplete address",
            with(trade(mine, ada), json!({"bill_to": {"city": "Austin"}})),
        ),
        ("an empty body", json!({})),
    ];
    for (what, body) in wrong {
        assert_eq!(
            call(&app, "POST", &trades, body).await.0,
            StatusCode::BAD_REQUEST,
            "{what}"
        );
    }
}

dual!(a_trade_is_changed_only_while_it_is_a_draft);
async fn a_trade_is_changed_only_while_it_is_a_draft(pool: Db) {
    let (mine, other, ada, bea) = (
        tenant(&pool, "Clinic").await,
        tenant(&pool, "Other").await,
        tenant(&pool, "Ada").await,
        tenant(&pool, "Bea").await,
    );
    let (mine_app, other_app) = (
        app(pool.clone(), &grants(mine)),
        app(pool.clone(), &grants(other)),
    );
    let (_, created) = call(
        &mine_app,
        "POST",
        &format!("/api/v1/tenants/{mine}/trades"),
        trade(mine, ada),
    )
    .await;
    let id = created["id"].as_str().unwrap().to_string();
    let item = format!("/api/v1/tenants/{mine}/trades/{id}");

    let (status, put) = call(
        &mine_app,
        "PUT",
        &item,
        with(
            trade(mine, ada),
            json!({"due_date": "2026-12-01", "comments": "thanks"}),
        ),
    )
    .await;
    assert_eq!(
        (status, put["due_date"].clone(), put["comments"].clone()),
        (StatusCode::OK, json!("2026-12-01"), json!("thanks")),
        "{put}"
    );
    let (status, patched) = call(&mine_app, "PATCH", &item, json!({"comments": "thank you"})).await;
    assert_eq!(
        (
            status,
            patched["comments"].clone(),
            patched["due_date"].clone()
        ),
        (StatusCode::OK, json!("thank you"), json!("2026-12-01")),
        "{patched}"
    );

    assert_eq!(
        call(
            &mine_app,
            "PUT",
            &item,
            with(trade(mine, ada), json!({"status": "sent"}))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST,
        "a PUT does not send it"
    );
    assert_eq!(
        call(
            &mine_app,
            "PUT",
            &item,
            with(trade(mine, ada), json!({"number": "INV-1"}))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST,
        "a PUT does not number it"
    );
    for (field, value) in [
        ("status", json!("sent")),
        ("buyer_id", json!(bea)),
        ("stage", json!("order")),
        ("number", json!("INV-1")),
    ] {
        assert_eq!(
            call(&mine_app, "PATCH", &item, json!({field: value}))
                .await
                .0,
            StatusCode::BAD_REQUEST,
            "patching {field}"
        );
    }
    assert_eq!(
        call(
            &mine_app,
            "PATCH",
            &format!("/api/v1/tenants/{mine}/trades/{}", Uuid::now_v7()),
            json!({"comments": "x"})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &other_app,
            "DELETE",
            &format!("/api/v1/tenants/{other}/trades/{id}"),
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND,
        "another tenant's trade"
    );

    open(&pool, &id).await;
    assert_eq!(
        call(&mine_app, "GET", &item, Value::Null).await.1["status"],
        "sent"
    );
    assert_eq!(
        call(&mine_app, "PUT", &item, trade(mine, ada)).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&mine_app, "PATCH", &item, json!({"comments": "late"}))
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&mine_app, "DELETE", &item, Value::Null).await.0,
        StatusCode::CONFLICT
    );
    Db::query("UPDATE billing_trades SET status = 'void' WHERE id = $1::uuid")
        .sqlite("UPDATE billing_trades SET status = 'void' WHERE id = unhex(replace($1, '-', ''))")
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        call(&mine_app, "DELETE", &item, Value::Null).await.0,
        StatusCode::CONFLICT,
        "a void trade stays"
    );
}

dual!(a_draft_trade_is_deleted_with_its_lines);
async fn a_draft_trade_is_deleted_with_its_lines(pool: Db) {
    let (mine, ada) = (tenant(&pool, "Clinic").await, tenant(&pool, "Ada").await);
    let app = app(pool.clone(), &grants(mine));
    let (_, created) = call(
        &app,
        "POST",
        &format!("/api/v1/tenants/{mine}/trades"),
        trade(mine, ada),
    )
    .await;
    let id: Uuid = created["id"].as_str().unwrap().parse().unwrap();
    let (_, row) = call(
        &app,
        "POST",
        &format!("/api/v1/tenants/{mine}/tradeLines"),
        line(id),
    )
    .await;
    assert_eq!(
        call(
            &app,
            "DELETE",
            &format!("/api/v1/tenants/{mine}/trades/{id}"),
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &app,
            "GET",
            &format!(
                "/api/v1/tenants/{mine}/tradeLines/{}",
                row["id"].as_str().unwrap()
            ),
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}

dual!(a_line_belongs_to_a_draft_trade_of_the_tenant);
async fn a_line_belongs_to_a_draft_trade_of_the_tenant(pool: Db) {
    let (mine, other, ada, theirs_customer) = (
        tenant(&pool, "Clinic").await,
        tenant(&pool, "Other").await,
        tenant(&pool, "Ada").await,
        tenant(&pool, "Cy").await,
    );
    let app = app(pool.clone(), &[grants(mine), grants(other)].concat());
    let new = |tenant: Uuid, customer: Uuid| {
        let app = app.clone();
        async move {
            call(
                &app,
                "POST",
                &format!("/api/v1/tenants/{tenant}/trades"),
                trade(tenant, customer),
            )
            .await
            .1["id"]
                .as_str()
                .unwrap()
                .parse::<Uuid>()
                .unwrap()
        }
    };
    let (first, second, theirs) = (
        new(mine, ada).await,
        new(mine, ada).await,
        new(other, theirs_customer).await,
    );
    let lines = format!("/api/v1/tenants/{mine}/tradeLines");

    let (status, created) = call(
        &app,
        "POST",
        &lines,
        with(
            line(first),
            json!({"tenant_id": other, "discount": "10", "tax_ids": [Uuid::now_v7()]}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(
        (
            created["tenant_id"].clone(),
            created["quantity"].clone(),
            created["discount"].clone(),
            created["total"].clone()
        ),
        (json!(mine), json!("1.5"), json!("10"), json!(0))
    );
    let (status, with_service) = call(
        &app,
        "POST",
        &lines,
        with(
            line(first),
            json!({"position": 2, "service_id": service(&pool, mine).await}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{with_service}");

    let bad = [
        ("another tenant's trade", json!({"trade_id": theirs})),
        ("no trade", json!({"trade_id": Uuid::now_v7()})),
        (
            "another tenant's service",
            json!({"service_id": service(&pool, other).await}),
        ),
        (
            "a product and a service",
            json!({"product_id": Uuid::now_v7(), "service_id": service(&pool, mine).await}),
        ),
        ("no appointment", json!({"appointment_id": Uuid::now_v7()})),
        ("a negative quantity", json!({"quantity": "-1"})),
        ("a discount over 100", json!({"discount": "101"})),
        ("no description", json!({"description": " "})),
    ];
    for (what, extra) in bad {
        assert_eq!(
            call(&app, "POST", &lines, with(line(first), extra)).await.0,
            StatusCode::BAD_REQUEST,
            "{what}"
        );
    }

    let item = format!("{lines}/{}", created["id"].as_str().unwrap());
    assert_eq!(
        call(&app, "PUT", &item, line(second)).await.0,
        StatusCode::BAD_REQUEST,
        "a put does not move a line"
    );
    let (status, put) = call(
        &app,
        "PUT",
        &item,
        with(line(first), json!({"description": "Whitening"})),
    )
    .await;
    assert_eq!(
        (status, put["trade_id"].clone(), put["description"].clone()),
        (StatusCode::OK, json!(first), json!("Whitening")),
        "{put}"
    );
    let (status, patched) = call(&app, "PATCH", &item, json!({"quantity": "3"})).await;
    assert_eq!(
        (
            status,
            patched["quantity"].clone(),
            patched["description"].clone()
        ),
        (StatusCode::OK, json!("3"), json!("Whitening")),
        "{patched}"
    );
    assert_eq!(
        call(&app, "PATCH", &item, json!({"trade_id": first}))
            .await
            .0,
        StatusCode::BAD_REQUEST,
        "a patch does not move a line"
    );
    assert_eq!(
        call(&app, "PUT", &item, line(theirs)).await.0,
        StatusCode::BAD_REQUEST,
        "nor into another tenant's trade"
    );
    let on_first = call(
        &app,
        "GET",
        &format!("{lines}?filter=trade_id%20%3D%20%22{first}%22"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(on_first["items"].as_array().unwrap().len(), 2);

    open(&pool, first).await;
    assert_eq!(
        call(&app, "POST", &lines, line(first)).await.0,
        StatusCode::CONFLICT,
        "a new line on a trade that is not a draft"
    );
    assert_eq!(
        call(&app, "PUT", &item, line(second)).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&app, "PATCH", &item, json!({"quantity": "4"})).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&app, "DELETE", &item, Value::Null).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&app, "GET", &item, Value::Null).await.1["quantity"],
        "3",
        "locked lines are still read"
    );
}

dual!(authorizer_guards_trades_and_lines);
async fn authorizer_guards_trades_and_lines(pool: Db) {
    let (mine, other, ada) = (
        tenant(&pool, "Clinic").await,
        tenant(&pool, "Other").await,
        tenant(&pool, "Ada").await,
    );
    for (segment, body) in [
        ("trades", trade(mine, ada)),
        ("tradeLines", line(Uuid::now_v7())),
    ] {
        let collection = format!("/api/v1/tenants/{mine}/{segment}");
        let read_only = app(
            pool.clone(),
            &[format!("tenants:read:{mine}"), format!("{segment}:read")],
        );
        assert_eq!(
            call(&read_only, "GET", &collection, Value::Null).await.0,
            StatusCode::OK,
            "{segment}"
        );
        assert_eq!(
            call(&read_only, "POST", &collection, body).await.0,
            StatusCode::FORBIDDEN,
            "{segment}"
        );
        let mine_only = app(pool.clone(), &grants(mine));
        assert_eq!(
            call(
                &mine_only,
                "GET",
                &format!("/api/v1/tenants/{other}/{segment}"),
                Value::Null
            )
            .await
            .0,
            StatusCode::FORBIDDEN,
            "{segment}"
        );
    }
}

#[test]
fn trades_and_lines_are_documented_with_their_grants() {
    let (_, api) = megh::billing::router().split_for_parts();
    for path in [
        "/tenants/{tenant_id}/trades",
        "/tenants/{tenant_id}/trades/{id}",
        "/tenants/{tenant_id}/tradeLines",
        "/tenants/{tenant_id}/tradeLines/{id}",
    ] {
        let item = api
            .paths
            .paths
            .get(path)
            .unwrap_or_else(|| panic!("{path}"));
        for operation in [&item.get, &item.post, &item.put, &item.patch, &item.delete]
            .into_iter()
            .flatten()
        {
            assert!(
                operation
                    .security
                    .as_ref()
                    .is_some_and(|security| !security.is_empty()),
                "{path}"
            );
        }
    }
    let tags: Vec<_> = api
        .tags
        .unwrap_or_default()
        .into_iter()
        .map(|tag| tag.name)
        .collect();
    assert!(tags.contains(&"trades".to_string()) && tags.contains(&"tradeLines".to_string()));
}

dual!(a_line_never_moves_to_another_trade);
async fn a_line_never_moves_to_another_trade(pool: Db) {
    let (mine, ada) = (tenant(&pool, "Clinic").await, tenant(&pool, "Ada").await);
    let app = app(pool.clone(), &grants(mine));
    let trades = format!("/api/v1/tenants/{mine}/trades");
    let (_, first) = call(&app, "POST", &trades, trade(mine, ada)).await;
    let (_, second) = call(&app, "POST", &trades, trade(mine, ada)).await;
    let first: Uuid = first["id"].as_str().unwrap().parse().unwrap();
    let second: Uuid = second["id"].as_str().unwrap().parse().unwrap();
    let (_, added) = call(
        &app,
        "POST",
        &format!("/api/v1/tenants/{mine}/tradeLines"),
        line(first),
    )
    .await;
    let item = format!(
        "/api/v1/tenants/{mine}/tradeLines/{}",
        added["id"].as_str().unwrap()
    );

    assert_eq!(
        call(&app, "PUT", &item, line(second)).await.0,
        StatusCode::BAD_REQUEST,
        "PUT to another draft trade"
    );
    assert_eq!(
        call(&app, "GET", &item, Value::Null).await.1["trade_id"],
        json!(first),
        "the line is still on its own trade"
    );
    assert_eq!(
        call(&app, "PUT", &item, line(first)).await.0,
        StatusCode::OK,
        "replacing on its own trade still works"
    );
}
