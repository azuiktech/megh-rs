//! Specification: docs/TPD-model-apis.md (issue #349). `megh::model::router()`: tasks that combine booking operations
//! into one, and views of a few operations with their own compact types; each tool named as its function; bound only
//! when the app merges the router.

#[macro_use]
mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn;
use axum::{Extension, Router};
use chrono::{DateTime, FixedOffset};
use megh::auth::rest::AppContext;
use megh::billing::ids::{Formats, Middle, Numbering};
use megh::{Db, Grant, authorizer};
use serde_json::{Value, json};
use tower::util::MapRequestLayer;
use tower::{Layer, ServiceExt};
use utoipa_axum::router::OpenApiRouter;
use uuid::Uuid;

const MON_WED: &str =
    "DTSTART;TZID=Asia/Kolkata:20261023T000000\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE;UNTIL=20261230T235959Z";

/// A time on Monday 2026-10-26, India time.
fn at(time: &str) -> String {
    format!("2026-10-26T{time}:00+05:30")
}

fn instant(value: &Value) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(value.as_str().unwrap_or_default()).unwrap()
}

/// The plain booking and billing routes at `/api/v1`, megh's model routes at `/api/v1/model`.
fn app(pool: Db) -> Router {
    let (plain, _) = OpenApiRouter::new().merge(megh::booking::router()).merge(megh::billing::router()).split_for_parts();
    let (model, _) = megh::model::router().split_for_parts();
    Router::new()
        .nest("/api/v1", plain.layer(from_fn(authorizer)))
        .nest("/api/v1/model", model.layer(from_fn(authorizer)))
        .layer(Extension(vec![Grant::new("*")]))
        .layer(Extension(Formats::new(Numbering::new("INV", "-", Middle::Year, 4).unwrap(), Numbering::new("PAY", "-", Middle::None, 4).unwrap())))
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

fn keys(value: &Value) -> Vec<String> {
    value.as_object().map(|map| map.keys().cloned().collect()).unwrap_or_default()
}

/// A clinic open Monday and Wednesday 9:00–16:00 India time with one room, a one-hour service and one client.
struct Clinic {
    app: Router,
    tenant: Uuid,
    room: String,
    float: String,
    ada: String,
}

impl Clinic {
    async fn new(pool: Db) -> Self {
        let tenant: Uuid = Db::query_scalar("INSERT INTO tenants (name) VALUES ('Clinic') RETURNING id")
            .fetch_one(&pool)
            .await
            .unwrap();
        let app = app(pool);
        let clinic = Clinic { app, tenant, room: String::new(), float: String::new(), ada: String::new() };
        let room = clinic.post("resources", json!({"name": "Room 1", "role": "pod"})).await;
        let float = clinic.post("services", json!({"name": "Float", "steps": [{"duration": "PT1H"}], "price": 50000000, "currency": "USD"})).await;
        let ada = clinic.post("clients", json!({"first_name": "Ada", "last_name": "L", "name": "Ada", "email": "ada@example.com", "mobile_phone": "+919800000001"})).await;
        clinic.post("schedules", json!({"name": "Clinic hours", "recurrence": MON_WED, "starts_at": "09:00:00", "ends_at": "16:00:00"})).await;
        Clinic { room, float, ada, ..clinic }
    }

    /// Creates a row through the plain routes and answers its id.
    async fn post(&self, path: &str, body: Value) -> String {
        let (status, saved) = call(&self.app, "POST", &format!("/api/v1/tenants/{}/{path}", self.tenant), body).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        saved["id"].as_str().unwrap().to_string()
    }

    async fn model(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        call(&self.app, method, &format!("/api/v1/model/tenants/{}/{path}", self.tenant), body).await
    }

    async fn book(&self, from: &str, to: &str) -> (StatusCode, Value) {
        let payment = json!({"payer_id": self.ada, "method": "card"});
        self.model("POST", "tasks/book_appointment", json!({"client_id": self.ada, "service_id": self.float, "from": from, "to": to, "payment": payment})).await
    }

    async fn appointment(&self, id: &Value) -> Value {
        let id = id.as_str().unwrap();
        let (status, got) = call(&self.app, "GET", &format!("/api/v1/tenants/{}/appointments/{id}", self.tenant), Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{got}");
        got
    }
}

// --- Tasks ---

dual!(book_appointment_books_the_first_open_time);
async fn book_appointment_books_the_first_open_time(pool: Db) {
    let clinic = Clinic::new(pool).await;

    let (status, booked) = clinic.book(&at("09:00"), &at("12:00")).await;
    assert_eq!(status, StatusCode::OK, "{booked}");
    assert_eq!(instant(&booked["starts_at"]), instant(&json!(at("09:00"))), "the first open time: {booked}");
    assert_eq!(instant(&booked["ends_at"]), instant(&json!(at("10:00"))), "{booked}");
    assert_eq!((booked["resource_id"].clone(), booked["provider_ids"].clone()), (json!(clinic.room), json!([])), "{booked}");

    let stored = clinic.appointment(&booked["appointment_id"]).await;
    assert_eq!(stored["status"], "booked", "{stored}");
    assert_eq!((stored["client_id"].clone(), stored["service_id"].clone()), (json!(clinic.ada), json!(clinic.float)));
    assert_eq!(instant(&stored["starts_at"]), instant(&booked["starts_at"]));

    let (status, next) = clinic.book(&at("09:00"), &at("12:00")).await;
    assert_eq!(status, StatusCode::OK, "{next}");
    assert!(instant(&next["starts_at"]) >= instant(&booked["ends_at"]), "the room is taken until the first ends: {next}");
}

dual!(book_appointment_with_no_open_time_is_a_conflict);
async fn book_appointment_with_no_open_time_is_a_conflict(pool: Db) {
    let clinic = Clinic::new(pool).await;

    let tuesday = |time: &str| format!("2026-10-27T{time}:00+05:30");
    let (status, got) = clinic.book(&tuesday("09:00"), &tuesday("12:00")).await;
    assert_eq!(status, StatusCode::CONFLICT, "closed on Tuesday: {got}");

    let (status, list) = call(&clinic.app, "GET", &format!("/api/v1/tenants/{}/appointments", clinic.tenant), Value::Null).await;
    assert_eq!((status, list["items"].clone()), (StatusCode::OK, json!([])), "nothing booked");
}

dual!(reschedule_appointment_moves_it_to_the_first_open_time);
async fn reschedule_appointment_moves_it_to_the_first_open_time(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let (_, booked) = clinic.book(&at("09:00"), &at("12:00")).await;

    let body = json!({"appointment_id": booked["appointment_id"], "from": at("13:00"), "to": at("16:00")});
    let (status, moved) = clinic.model("POST", "tasks/reschedule_appointment", body).await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["appointment_id"], booked["appointment_id"], "the same appointment");
    assert_eq!(instant(&moved["starts_at"]), instant(&json!(at("13:00"))), "{moved}");
    assert_eq!(instant(&moved["ends_at"]), instant(&json!(at("14:00"))), "{moved}");

    let stored = clinic.appointment(&booked["appointment_id"]).await;
    assert_eq!(instant(&stored["starts_at"]), instant(&json!(at("13:00"))), "{stored}");
    assert_eq!(stored["status"], "booked", "{stored}");

    let (status, again) = clinic.book(&at("09:00"), &at("10:00")).await;
    assert_eq!(status, StatusCode::OK, "the old time is free again: {again}");
}

dual!(reschedule_appointment_with_no_open_time_is_a_conflict);
async fn reschedule_appointment_with_no_open_time_is_a_conflict(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let (_, booked) = clinic.book(&at("09:00"), &at("12:00")).await;

    let tuesday = |time: &str| format!("2026-10-27T{time}:00+05:30");
    let body = json!({"appointment_id": booked["appointment_id"], "from": tuesday("09:00"), "to": tuesday("12:00")});
    let (status, got) = clinic.model("POST", "tasks/reschedule_appointment", body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{got}");

    let stored = clinic.appointment(&booked["appointment_id"]).await;
    assert_eq!(instant(&stored["starts_at"]), instant(&json!(at("09:00"))), "not moved: {stored}");
}

// --- Views ---

dual!(get_appointment_answers_only_what_a_model_needs);
async fn get_appointment_answers_only_what_a_model_needs(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let (_, booked) = clinic.book(&at("09:00"), &at("12:00")).await;
    let id = booked["appointment_id"].as_str().unwrap();

    let (status, view) = clinic.model("GET", &format!("appointments/{id}"), Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(keys(&view), ["id", "client_id", "service_id", "resource_id", "provider_ids", "starts_at", "ends_at", "status"], "empty note left out: {view}");
    assert_eq!((view["id"].clone(), view["client_id"].clone(), view["status"].clone()), (json!(id), json!(clinic.ada), json!("booked")));
    assert_eq!(instant(&view["starts_at"]), instant(&json!(at("09:00"))), "{view}");

    let (status, _) = clinic.model("GET", &format!("appointments/{}", Uuid::now_v7()), Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

dual!(cancel_appointment_cancels_it);
async fn cancel_appointment_cancels_it(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let (_, booked) = clinic.book(&at("09:00"), &at("12:00")).await;
    let id = booked["appointment_id"].as_str().unwrap();

    let (status, view) = clinic.model("DELETE", &format!("appointments/{id}"), Value::Null).await;
    assert_eq!((status, view["status"].clone()), (StatusCode::OK, json!("cancelled")), "{view}");
    assert!(view.get("tenant_id").is_none() && view.get("deleted_at").is_none(), "a view: {view}");
    assert_eq!(clinic.appointment(&booked["appointment_id"]).await["status"], "cancelled");
}

dual!(list_appointments_takes_plain_parameters);
async fn list_appointments_takes_plain_parameters(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let (_, first) = clinic.book(&at("09:00"), &at("10:00")).await;
    let (_, second) = clinic.book(&at("13:00"), &at("16:00")).await;

    let (status, all) = clinic.model("GET", &format!("appointments?client_id={}", clinic.ada), Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{all}");
    let ids = |list: &Value| list["appointments"].as_array().unwrap().iter().map(|view| view["id"].clone()).collect::<Vec<_>>();
    let mut found = ids(&all);
    found.sort_by_key(|id| id.to_string());
    let mut expected = vec![first["appointment_id"].clone(), second["appointment_id"].clone()];
    expected.sort_by_key(|id| id.to_string());
    assert_eq!(found, expected, "{all}");
    assert_eq!(keys(&all), ["appointments"], "no next page token when there is none: {all}");

    let morning = format!("appointments?from={}&to={}", "2026-10-26T03:00:00Z", "2026-10-26T05:00:00Z");
    let (status, early) = clinic.model("GET", &morning, Value::Null).await;
    assert_eq!((status, ids(&early)), (StatusCode::OK, vec![first["appointment_id"].clone()]), "{early}");

    let (status, none) = clinic.model("GET", &format!("appointments?client_id={}", Uuid::now_v7()), Value::Null).await;
    assert_eq!((status, none), (StatusCode::OK, json!({"appointments": []})), "a list is always sent");
}

dual!(list_services_answers_name_and_price);
async fn list_services_answers_name_and_price(pool: Db) {
    let clinic = Clinic::new(pool).await;

    let (status, services) = clinic.model("GET", "services", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{services}");
    assert_eq!(services, json!([{"id": clinic.float, "name": "Float", "price": "50.00 USD"}]), "empty description left out");
}

dual!(find_client_by_email_or_phone);
async fn find_client_by_email_or_phone(pool: Db) {
    let clinic = Clinic::new(pool).await;
    clinic.post("clients", json!({"first_name": "Bo", "last_name": "K", "name": "Bo"})).await;
    let ada = json!([{"id": clinic.ada, "name": "Ada", "email": "ada@example.com", "phone": "+919800000001"}]);

    let (status, by_email) = clinic.model("GET", "clients?email=ada@example.com", Value::Null).await;
    assert_eq!((status, by_email), (StatusCode::OK, ada.clone()));
    let (status, by_phone) = clinic.model("GET", "clients?phone=%2B919800000001", Value::Null).await;
    assert_eq!((status, by_phone), (StatusCode::OK, ada));
    let (status, nobody) = clinic.model("GET", "clients?email=nobody@example.com", Value::Null).await;
    assert_eq!((status, nobody), (StatusCode::OK, json!([])));
}

dual!(get_invoice_answers_its_amounts_as_money);
async fn get_invoice_answers_its_amounts_as_money(pool: Db) {
    let clinic = Clinic::new(pool.clone()).await;
    let buyer: Uuid = Db::query_scalar("INSERT INTO tenants (name) VALUES ('Ada') RETURNING id").fetch_one(&pool).await.unwrap();
    let invoice = clinic.post("invoices", json!({"seller_kind": "tenant", "seller_id": clinic.tenant, "buyer_kind": "tenant", "buyer_id": buyer, "status": "draft", "date": "2026-10-22", "due_date": "2026-11-21", "currency": "USD"})).await;
    clinic.post("invoiceLines", json!({"invoice_id": invoice, "position": 1, "description": "Tooth cleaning", "quantity": "1.5", "unit_price": 80000000})).await;
    let (status, opened) = call(&clinic.app, "POST", &format!("/api/v1/tenants/{}/invoices/{invoice}:open", clinic.tenant), Value::Null).await;
    assert_eq!(status, StatusCode::OK, "totals are fixed when the invoice is sent: {opened}");

    let (status, view) = clinic.model("GET", &format!("invoices/{invoice}"), Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(keys(&view), ["id", "number", "status", "date", "due_date", "total", "amount_paid", "balance_due"], "{view}");
    assert_eq!((view["number"].clone(), view["status"].clone(), view["date"].clone(), view["due_date"].clone()), (json!("INV-2026-0001"), json!("sent"), json!("2026-10-22"), json!("2026-11-21")));
    assert_eq!((view["total"].clone(), view["amount_paid"].clone(), view["balance_due"].clone()), (json!("120.00 USD"), json!("0.00 USD"), json!("120.00 USD")), "{view}");
}

// --- Binding and names ---

#[test]
fn each_tool_is_named_as_its_function() {
    let (_, spec) = megh::model::router().split_for_parts();
    let spec = serde_json::to_value(spec).unwrap();
    let operation = |path: &str, method: &str| spec["paths"][path][method]["operationId"].clone();
    let base = "/tenants/{tenant_id}";
    let expected = [
        (format!("{base}/tasks/book_appointment"), "post", "book_appointment"),
        (format!("{base}/tasks/reschedule_appointment"), "post", "reschedule_appointment"),
        (format!("{base}/appointments/{{id}}"), "get", "get_appointment"),
        (format!("{base}/appointments/{{id}}"), "delete", "cancel_appointment"),
        (format!("{base}/appointments"), "get", "list_appointments"),
        (format!("{base}/services"), "get", "list_services"),
        (format!("{base}/clients"), "get", "find_client"),
        (format!("{base}/invoices/{{id}}"), "get", "get_invoice"),
    ];
    expected.iter().for_each(|(path, method, name)| assert_eq!(operation(path, method), json!(name), "{method} {path}"));
    let count = spec["paths"].as_object().unwrap().values().flat_map(|item| item.as_object().unwrap().keys().filter(|key| ["get", "post", "put", "patch", "delete"].contains(&key.as_str()))).count();
    assert_eq!(count, expected.len(), "only these routes: {}", spec["paths"]);

    let (_, booking) = megh::booking::router().split_for_parts();
    let booking = serde_json::to_value(booking).unwrap();
    assert_eq!(booking["paths"]["/tenants/{tenant_id}/appointments/{id}"]["get"]["operationId"], "appointments_get", "the plain routes keep their names");
    assert!(booking["paths"].as_object().unwrap().keys().all(|path| !path.contains("/tasks/")), "booking alone binds no task");
}
