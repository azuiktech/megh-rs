//! Specification: docs/TPD-model-tools.md (issue #349). `megh::model::router()`: tools that project one request onto
//! existing operations; no id in or out; a client named by the tenant's client identity; a trade by its number or
//! draft number; each tool named as its function. The tenant is in the mount, never in the document (issue #364).

#[macro_use]
mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn;
use axum::{Extension, Router};
use chrono::{Datelike, Duration, Local, NaiveDate};
use megh::auth::rest::AppContext;
use megh::billing::ids::{Formats, Middle, Numbering};
use megh::tenant::model::{ClientField, ClientIdentity, set_client_identity};
use megh::{Db, Grant, authorizer};
use serde_json::{Value, json};
use tower::util::MapRequestLayer;
use tower::{Layer, ServiceExt};
use utoipa_axum::router::OpenApiRouter;
use uuid::Uuid;

/// Open Monday and Wednesday, India time.
const MON_WED: &str = "DTSTART;TZID=Asia/Kolkata:20261023T000000\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE";

/// A Monday at least a week ahead.
fn monday() -> NaiveDate {
    let today = Local::now().date_naive();
    today + Duration::days(14 - i64::from(today.weekday().num_days_from_monday()))
}

/// `time` on `day`, India time.
fn at(day: NaiveDate, time: &str) -> String {
    format!("{day}T{time}:00+05:30")
}

fn same_instant(left: &Value, right: &str) -> bool {
    let parse = |text: &str| chrono::DateTime::parse_from_rfc3339(text).unwrap();
    parse(left.as_str().unwrap_or_default()) == parse(right)
}

fn app(pool: Db) -> Router {
    let (plain, _) = OpenApiRouter::new()
        .merge(megh::booking::router())
        .merge(megh::billing::router())
        .split_for_parts();
    let (model, _) = megh::model::router().split_for_parts();
    Router::new()
        .nest("/api/v1", plain.layer(from_fn(authorizer)))
        .nest(
            "/api/v1/tenants/{tenant_id}",
            model.layer(from_fn(authorizer)),
        )
        .layer(Extension(vec![Grant::new("*")]))
        .layer(Extension(Formats::new(
            Numbering::new("INV", "-", Middle::Year, 4).unwrap(),
            Numbering::new("PAY", "-", Middle::None, 4).unwrap(),
        )))
        .with_state(AppContext { pool })
}

async fn call(app: &Router, method: &str, uri: &str, body: Value) -> (StatusCode, Value, String) {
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
    let text = String::from_utf8_lossy(&bytes).to_string();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        text,
    )
}

/// Every UUID in `text`.
fn ids(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_ascii_hexdigit() || c == '-'))
        .filter(|word| Uuid::parse_str(word).is_ok())
        .map(String::from)
        .collect()
}

/// A clinic open Monday and Wednesday 9:00–16:00 India time: one room, a one-hour service, one product, one client.
struct Clinic {
    app: Router,
    tenant: Uuid,
}

const ADA: &str = r#"{"first_name": "Ada", "phone": "+919800000001"}"#;

fn ada() -> Value {
    serde_json::from_str(ADA).unwrap()
}

impl Clinic {
    async fn new(pool: Db) -> Self {
        let tenant: Uuid = Db::query_scalar(
            "INSERT INTO tenants (name, timezone) VALUES ('Clinic', 'Asia/Kolkata') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let clinic = Clinic {
            app: app(pool),
            tenant,
        };
        clinic
            .post("resources", json!({"name": "Room 1", "role": "pod"}))
            .await;
        clinic.post("services", json!({"name": "Float", "steps": [{"duration": "PT1H"}], "price": 50000000, "currency": "USD"})).await;
        clinic.post("products", json!({"sku": "OIL-01", "name": "Lavender oil", "unit": "bottle", "price": 12000000, "currency": "USD"})).await;
        clinic.post("clients", json!({"first_name": "Ada", "last_name": "Lovelace", "name": "Ada Lovelace", "email": "ada@example.com", "mobile_phone": "+919800000001", "birth_date": "1990-12-10"})).await;
        clinic.post("schedules", json!({"name": "Clinic hours", "recurrence": MON_WED, "starts_at": "09:00:00", "ends_at": "16:00:00"})).await;
        clinic
    }

    /// Creates a row through the plain routes and answers it.
    async fn post(&self, path: &str, body: Value) -> Value {
        let (status, saved, _) = call(
            &self.app,
            "POST",
            &format!("/api/v1/tenants/{}/{path}", self.tenant),
            body,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        saved
    }

    async fn plain(&self, method: &str, path: &str) -> Value {
        let (status, got, _) = call(
            &self.app,
            method,
            &format!("/api/v1/tenants/{}/{path}", self.tenant),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{got}");
        got
    }

    /// Calls a tool; no answer carries an id.
    async fn tool(&self, name: &str, body: Value) -> (StatusCode, Value, String) {
        let (status, got, text) = call(
            &self.app,
            "POST",
            &format!("/api/v1/tenants/{}/tools/{name}", self.tenant),
            body,
        )
        .await;
        assert_eq!(
            ids(&text),
            Vec::<String>::new(),
            "{name} answers no id: {text}"
        );
        (status, got, text)
    }

    async fn book(&self, client: Value, from: &str, to: &str) -> (StatusCode, Value, String) {
        self.tool("book_appointment", json!({"client": client, "service": "Float", "from": from, "to": to, "payment_method": "card"})).await
    }

    /// The appointments stored, through the plain routes.
    async fn appointments(&self) -> Vec<Value> {
        self.plain("GET", "appointments").await["items"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// A draft trade from the clinic to Ada, of 1.5 × 80.00 USD.
    async fn draft(&self) -> Value {
        let ada = self.plain("GET", "clients").await["items"][0]["id"].clone();
        let trade = self.post("trades", json!({"seller_kind": "tenant", "seller_id": self.tenant, "buyer_kind": "client", "buyer_id": ada, "status": "draft", "date": "2026-10-22", "due_date": "2026-11-21", "currency": "USD"})).await;
        self.post("tradeLines", json!({"trade_id": trade["id"], "position": 1, "description": "Cleaning", "quantity": "1.5", "unit_price": 80000000})).await;
        trade
    }
}

// --- Booking ---

dual!(find_open_times_answers_the_open_times_of_a_service_named);
async fn find_open_times_answers_the_open_times_of_a_service_named(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let day = monday();

    let (status, open, _) = clinic
        .tool(
            "find_open_times",
            json!({"service": "Float", "from": at(day, "09:00"), "to": at(day, "11:00")}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{open}");
    let open = open.as_array().unwrap();
    assert_eq!(open.len(), 2, "{open:?}");
    assert!(
        same_instant(&open[0]["starts_at"], &at(day, "09:00"))
            && same_instant(&open[0]["ends_at"], &at(day, "10:00")),
        "{open:?}"
    );
    assert!(
        same_instant(&open[1]["starts_at"], &at(day, "10:00")),
        "{open:?}"
    );

    let (status, all, _) = clinic.tool("find_open_times", json!({"service": "Float", "from": at(day, "09:00"), "to": at(day + Duration::days(2), "16:00")})).await;
    assert_eq!(
        (status, all.as_array().unwrap().len()),
        (StatusCode::OK, 10),
        "up to 10: {all}"
    );

    let (status, _, text) = clinic
        .tool(
            "find_open_times",
            json!({"service": "Massage", "from": at(day, "09:00"), "to": at(day, "11:00")}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
}

dual!(book_appointment_books_the_client_named_at_the_first_open_time);
async fn book_appointment_books_the_client_named_at_the_first_open_time(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let day = monday();

    let (status, booked, _) = clinic
        .book(ada(), &at(day, "09:00"), &at(day, "12:00"))
        .await;
    assert_eq!(status, StatusCode::OK, "{booked}");
    assert!(
        same_instant(&booked["starts_at"], &at(day, "09:00"))
            && same_instant(&booked["ends_at"], &at(day, "10:00")),
        "{booked}"
    );
    assert_eq!(booked["status"], "booked");

    let by_email = json!({"first_name": "Ada", "email": "ada@example.com"});
    let (status, next, _) = clinic
        .book(by_email, &at(day, "09:00"), &at(day, "12:00"))
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the second field set of the default identity: {next}"
    );
    assert!(
        same_instant(&next["starts_at"], &at(day, "10:00")),
        "the room is taken until 10:00: {next}"
    );
    assert_eq!(clinic.appointments().await.len(), 2);
}

dual!(book_appointment_changes_nothing_unless_exactly_one_client_matches);
async fn book_appointment_changes_nothing_unless_exactly_one_client_matches(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let day = monday();

    let (status, _, text) = clinic
        .book(
            json!({"first_name": "Ada"}),
            &at(day, "09:00"),
            &at(day, "12:00"),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "no field set of the identity is given: {text}"
    );
    let (status, _, text) = clinic
        .book(
            json!({"first_name": "Bea", "phone": "+919800000009"}),
            &at(day, "09:00"),
            &at(day, "12:00"),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");

    clinic.post("clients", json!({"first_name": "Ada", "last_name": "Byron", "name": "Ada Byron", "mobile_phone": "+919800000001"})).await;
    let (status, _, text) = clinic
        .book(ada(), &at(day, "09:00"), &at(day, "12:00"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "two clients match: {text}");
    assert!(
        text.contains("Lovelace") && text.contains("Byron"),
        "the candidates are listed: {text}"
    );
    assert_eq!(
        clinic.appointments().await,
        Vec::<Value>::new(),
        "nothing booked"
    );
}

dual!(book_appointment_with_no_open_time_is_a_conflict);
async fn book_appointment_with_no_open_time_is_a_conflict(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let tuesday = monday() + Duration::days(1);

    let (status, _, text) = clinic
        .book(ada(), &at(tuesday, "09:00"), &at(tuesday, "12:00"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "closed on Tuesday: {text}");
    assert_eq!(clinic.appointments().await, Vec::<Value>::new());
}

dual!(reschedule_appointment_moves_the_appointment_named_by_client_and_start);
async fn reschedule_appointment_moves_the_appointment_named_by_client_and_start(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let (monday, wednesday) = (monday(), monday() + Duration::days(2));
    clinic
        .book(ada(), &at(monday, "09:00"), &at(monday, "12:00"))
        .await;

    let body = json!({"client": ada(), "starts_at": at(monday, "09:00"), "from": at(wednesday, "13:00"), "to": at(wednesday, "16:00")});
    let (status, moved, _) = clinic.tool("reschedule_appointment", body).await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert!(
        same_instant(&moved["starts_at"], &at(wednesday, "13:00"))
            && same_instant(&moved["ends_at"], &at(wednesday, "14:00")),
        "{moved}"
    );
    let stored = clinic.appointments().await;
    assert_eq!(stored.len(), 1, "the same appointment, moved");
    assert!(
        same_instant(&stored[0]["starts_at"], &at(wednesday, "13:00")),
        "{stored:?}"
    );

    let again = json!({"client": ada(), "starts_at": at(monday, "09:00"), "from": at(wednesday, "09:00"), "to": at(wednesday, "12:00")});
    let (status, _, text) = clinic.tool("reschedule_appointment", again).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "no appointment starts there now: {text}"
    );
}

dual!(update_appointment_confirms_completes_and_cancels);
async fn update_appointment_confirms_completes_and_cancels(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let day = monday();
    clinic
        .book(ada(), &at(day, "09:00"), &at(day, "12:00"))
        .await;
    let named =
        |status: &str| json!({"client": ada(), "starts_at": at(day, "09:00"), "status": status});

    let (status, confirmed, _) = clinic.tool("update_appointment", named("confirmed")).await;
    assert_eq!(
        (status, confirmed["status"].clone()),
        (StatusCode::OK, json!("confirmed")),
        "{confirmed}"
    );
    let (status, completed, _) = clinic.tool("update_appointment", named("completed")).await;
    assert_eq!(
        (status, completed["status"].clone()),
        (StatusCode::OK, json!("completed")),
        "{completed}"
    );
    assert_eq!(clinic.appointments().await[0]["status"], "completed");

    clinic
        .book(ada(), &at(day, "13:00"), &at(day, "16:00"))
        .await;
    let afternoon = json!({"client": ada(), "starts_at": at(day, "13:00"), "status": "cancelled"});
    let (status, cancelled, _) = clinic.tool("update_appointment", afternoon).await;
    assert_eq!(
        (status, cancelled["status"].clone()),
        (StatusCode::OK, json!("cancelled")),
        "{cancelled}"
    );
}

dual!(search_appointments_by_client_and_time);
async fn search_appointments_by_client_and_time(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let (monday, wednesday) = (monday(), monday() + Duration::days(2));
    clinic
        .book(ada(), &at(monday, "09:00"), &at(monday, "12:00"))
        .await;
    clinic
        .book(ada(), &at(wednesday, "09:00"), &at(wednesday, "12:00"))
        .await;

    let (status, all, _) = clinic
        .tool("search_appointments", json!({"client": ada()}))
        .await;
    assert_eq!(
        (status, all.as_array().unwrap().len()),
        (StatusCode::OK, 2),
        "{all}"
    );
    let (status, wednesday_only, _) = clinic
        .tool(
            "search_appointments",
            json!({"client": ada(), "from": at(wednesday, "00:00"), "to": at(wednesday, "23:00")}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let found = wednesday_only.as_array().unwrap();
    assert_eq!(found.len(), 1, "{wednesday_only}");
    assert!(
        same_instant(&found[0]["starts_at"], &at(wednesday, "09:00")),
        "{wednesday_only}"
    );
}

// --- Clients ---

dual!(find_client_matches_each_word_in_names_email_or_phone);
async fn find_client_matches_each_word_in_names_email_or_phone(pool: Db) {
    let clinic = Clinic::new(pool).await;
    clinic.post("clients", json!({"first_name": "Bo", "last_name": "Kim", "name": "Bo Kim", "work_phone": "+919800000077"})).await;
    let ada = json!({"first_name": "Ada", "last_name": "Lovelace", "email": "ada@example.com", "phone": "+919800000001", "attributes": {}});
    let names = |found: Value| {
        found
            .as_array()
            .unwrap()
            .iter()
            .map(|client| client["first_name"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };

    let (status, found, _) = clinic
        .tool("find_client", json!({"text": "ada LOVE"}))
        .await;
    assert_eq!(
        (status, found),
        (StatusCode::OK, json!([ada])),
        "each word in a name, in any case"
    );
    let (_, found, _) = clinic
        .tool("find_client", json!({"text": "example.com"}))
        .await;
    assert_eq!(names(found), ["Ada"], "or in the email");
    let (_, found, _) = clinic.tool("find_client", json!({"text": "0077"})).await;
    assert_eq!(names(found), ["Bo"], "or in any phone");
    let (_, found, _) = clinic.tool("find_client", json!({})).await;
    assert_eq!(names(found), ["Ada", "Bo"], "no text, everyone");
    let (status, nobody, _) = clinic.tool("find_client", json!({"text": "ada kim"})).await;
    assert_eq!(
        (status, nobody),
        (StatusCode::OK, json!([])),
        "every word must match"
    );
}

dual!(save_client_changes_the_one_match_or_creates_one);
async fn save_client_changes_the_one_match_or_creates_one(pool: Db) {
    let clinic = Clinic::new(pool).await;

    let (status, saved, _) = clinic
        .tool(
            "save_client",
            json!({"client": ada(), "changes": {"email": "ada@new.example"}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(
        saved,
        json!({"first_name": "Ada", "last_name": "Lovelace", "email": "ada@new.example", "phone": "+919800000001", "attributes": {}})
    );
    assert_eq!(
        clinic.plain("GET", "clients").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "changed, not added"
    );

    let bea = json!({"first_name": "Bea", "phone": "+919800000002"});
    let (status, created, _) = clinic
        .tool(
            "save_client",
            json!({"client": bea, "changes": {"last_name": "Shaw"}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(
        created,
        json!({"first_name": "Bea", "last_name": "Shaw", "phone": "+919800000002", "attributes": {}}),
        "empty values left out, attributes always there"
    );
    assert_eq!(
        clinic.plain("GET", "clients").await["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

dual!(client_identity_is_the_tenants_preference);
async fn client_identity_is_the_tenants_preference(pool: Db) {
    let clinic = Clinic::new(pool.clone()).await;
    let day = monday();
    let identity = ClientIdentity(vec![vec![
        ClientField::FirstName,
        ClientField::LastName,
        ClientField::BirthDate,
    ]]);
    set_client_identity(&pool, clinic.tenant, &identity)
        .await
        .unwrap();

    let (status, _, text) = clinic
        .book(ada(), &at(day, "09:00"), &at(day, "12:00"))
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "first name and phone no longer name a client: {text}"
    );
    let by_birth =
        json!({"first_name": "Ada", "last_name": "Lovelace", "birth_date": "1990-12-10"});
    let (status, booked, _) = clinic
        .book(by_birth, &at(day, "09:00"), &at(day, "12:00"))
        .await;
    assert_eq!(status, StatusCode::OK, "{booked}");
}

// --- Products and trades ---

dual!(search_catalog_finds_products_and_services);
async fn search_catalog_finds_products_and_services(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let oil = json!({"kind": "product", "name": "Lavender oil", "price": "12.00 USD", "sku": "OIL-01", "on_hand": "0", "description": "", "attributes": {}});
    let float = json!({"kind": "service", "name": "Float", "price": "50.00 USD", "duration": "60m", "description": "", "attributes": {}});

    let (status, all, _) = clinic.tool("search_catalog", json!({})).await;
    assert_eq!(
        (status, all),
        (
            StatusCode::OK,
            json!({"items": [oil.clone(), float.clone()], "next_page_token": null})
        ),
        "products, then services, on one page"
    );
    let (_, services, _) = clinic
        .tool("search_catalog", json!({"kind": "service"}))
        .await;
    assert_eq!(services["items"], json!([float.clone()]));
    let (_, products, _) = clinic
        .tool("search_catalog", json!({"kind": "product", "text": "oil"}))
        .await;
    assert_eq!(products["items"], json!([oil]));
    let (status, none, _) = clinic.tool("search_catalog", json!({"text": "None"})).await;
    assert_eq!(
        (status, none),
        (
            StatusCode::OK,
            json!({"items": [], "next_page_token": null})
        )
    );
}

dual!(search_catalog_matches_each_word_anywhere_in_any_case);
async fn search_catalog_matches_each_word_anywhere_in_any_case(pool: Db) {
    let clinic = Clinic::new(pool).await;
    clinic.post("products", json!({"sku": "LAV-50", "name": "Oil, 50ml", "description": "Lavender, cold pressed", "unit": "bottle", "price": 9000000, "currency": "USD"})).await;
    clinic.post("services", json!({"name": "Floating massage", "steps": [{"duration": "PT30M"}], "price": 40000000, "currency": "USD"})).await;
    let names = |found: Value| names_of(&found);

    let (_, found, _) = clinic
        .tool("search_catalog", json!({"text": "lavender OIL"}))
        .await;
    assert_eq!(
        names(found),
        ["Lavender oil", "Oil, 50ml"],
        "each word in the name or the description"
    );
    let (_, found, _) = clinic
        .tool("search_catalog", json!({"text": "lav-5"}))
        .await;
    assert_eq!(names(found), ["Oil, 50ml"], "or in the SKU");
    let (_, found, _) = clinic
        .tool("search_catalog", json!({"text": "float"}))
        .await;
    assert_eq!(names(found), ["Float", "Floating massage"], "services too");
    let (_, found, _) = clinic
        .tool("search_catalog", json!({"text": "float oil"}))
        .await;
    assert_eq!(names(found), Vec::<String>::new(), "every word must match");
}

/// The names of a page's entries.
fn names_of(page: &Value) -> Vec<String> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap().to_string())
        .collect()
}

/// Every page of `search`, read on by its token.
async fn pages(clinic: &Clinic, search: Value) -> Vec<Vec<String>> {
    let (mut pages, mut token) = (vec![], Value::Null);
    loop {
        let mut asked = search.clone();
        asked["page_token"] = token;
        let (status, page, _) = clinic.tool("search_catalog", asked).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        pages.push(names_of(&page));
        token = page["next_page_token"].clone();
        if token.is_null() {
            return pages;
        }
        assert!(pages.len() < 10, "the pages end: {pages:?}");
    }
}

/// Adds products `Soap 01`, `Soap 02`, … and services `Wash 01`, … to the clinic, and answers their names.
async fn stocked(clinic: &Clinic, products: usize, services: usize) -> (Vec<String>, Vec<String>) {
    let named = |name: &str, count: usize| {
        (1..=count)
            .map(|n| format!("{name} {n:02}"))
            .collect::<Vec<_>>()
    };
    let (soaps, washes) = (named("Soap", products), named("Wash", services));
    for name in &soaps {
        clinic.post("products", json!({"sku": name, "name": name, "description": "clean", "unit": "bar", "price": 1000000, "currency": "USD"})).await;
    }
    for name in &washes {
        clinic.post("services", json!({"name": name, "description": "clean", "steps": [{"duration": "PT30M"}], "price": 1000000, "currency": "USD"})).await;
    }
    (soaps, washes)
}

dual!(search_catalog_is_read_page_after_page);
async fn search_catalog_is_read_page_after_page(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let (soaps, washes) = stocked(&clinic, 25, 22).await;

    let all = pages(&clinic, json!({"text": "clean"})).await;
    assert_eq!(
        all.iter().map(Vec::len).collect::<Vec<_>>(),
        [20, 20, 7],
        "20 entries in all on a page"
    );
    assert_eq!(
        all.concat(),
        [soaps.clone(), washes.clone()].concat(),
        "each once, products first, then services"
    );

    assert_eq!(
        pages(&clinic, json!({"text": "clean", "kind": "product"}))
            .await
            .concat(),
        soaps
    );
    assert_eq!(
        pages(&clinic, json!({"text": "clean", "kind": "service"}))
            .await
            .concat(),
        washes
    );
}

dual!(search_catalog_turns_to_services_after_a_full_page_of_products);
async fn search_catalog_turns_to_services_after_a_full_page_of_products(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let (soaps, washes) = stocked(&clinic, 20, 1).await;

    assert_eq!(
        pages(&clinic, json!({"text": "clean"})).await,
        [soaps.clone(), washes]
    );
    assert_eq!(
        pages(&clinic, json!({"text": "clean", "kind": "product"})).await,
        [soaps],
        "a full last page has no token"
    );
}

dual!(search_catalog_refuses_a_token_it_did_not_give);
async fn search_catalog_refuses_a_token_it_did_not_give(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let (status, _, text) = clinic
        .tool("search_catalog", json!({"page_token": "nonsense"}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
}

dual!(a_draft_trade_has_a_draft_number);
async fn a_draft_trade_has_a_draft_number(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let first = clinic.draft().await;
    let second = clinic.draft().await;
    assert_eq!(
        (first["draft_number"].clone(), first["number"].clone()),
        (json!("D-2026-0001"), Value::Null),
        "{first}"
    );
    assert_eq!(second["draft_number"], "D-2026-0002");

    let id = first["id"].as_str().unwrap();
    let sent = clinic.plain("POST", &format!("trades/{id}:send")).await;
    assert_eq!(
        (sent["draft_number"].clone(), sent["number"].clone()),
        (json!("D-2026-0001"), json!("INV-2026-0001")),
        "kept, and numbered: {sent}"
    );
}

dual!(update_trade_sends_a_draft_named_by_its_draft_number);
async fn update_trade_sends_a_draft_named_by_its_draft_number(pool: Db) {
    let clinic = Clinic::new(pool).await;
    clinic.draft().await;

    let (status, sent, _) = clinic
        .tool(
            "update_trade",
            json!({"trade": "D-2026-0001", "action": "send"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{sent}");
    let line = json!({"position": 1, "description": "Cleaning", "quantity": "1.5", "unit_price": "80.00 USD", "total": "120.00 USD"});
    let expected = json!({"number": "INV-2026-0001", "draft_number": "D-2026-0001", "stage": "invoice", "status": "sent", "sent_by": "seller", "date": "2026-10-22", "due_date": "2026-11-21", "total": "120.00 USD", "balance_due": "120.00 USD", "lines": [line], "attributes": {}});
    assert_eq!(
        sent, expected,
        "an empty reference and a line without a SKU leave them out"
    );

    let (status, voided, _) = clinic
        .tool(
            "update_trade",
            json!({"trade": "INV-2026-0001", "action": "void"}),
        )
        .await;
    assert_eq!(
        (status, voided["status"].clone()),
        (StatusCode::OK, json!("void")),
        "{voided}"
    );
    let (status, _, text) = clinic
        .tool(
            "update_trade",
            json!({"trade": "INV-2026-0099", "action": "send"}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
}

dual!(record_payment_answers_the_balance_due);
async fn record_payment_answers_the_balance_due(pool: Db) {
    let clinic = Clinic::new(pool).await;
    clinic.draft().await;
    clinic
        .tool(
            "update_trade",
            json!({"trade": "D-2026-0001", "action": "send"}),
        )
        .await;

    let (status, paid, _) = clinic
        .tool(
            "record_payment",
            json!({"trade": "INV-2026-0001", "amount": "50.00", "method": "card"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{paid}");
    assert_eq!(
        (paid["total"].clone(), paid["balance_due"].clone()),
        (json!("120.00 USD"), json!("70.00 USD")),
        "{paid}"
    );
    assert_eq!(
        clinic.plain("GET", "payments").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

dual!(search_trades_by_status);
async fn search_trades_by_status(pool: Db) {
    let clinic = Clinic::new(pool).await;
    clinic.draft().await;
    clinic.draft().await;
    clinic
        .tool(
            "update_trade",
            json!({"trade": "D-2026-0001", "action": "send"}),
        )
        .await;

    let (status, all, _) = clinic.tool("search_trades", json!({})).await;
    assert_eq!(
        (status, all.as_array().unwrap().len()),
        (StatusCode::OK, 2),
        "{all}"
    );
    let (status, drafts, _) = clinic
        .tool("search_trades", json!({"status": "draft"}))
        .await;
    assert_eq!(status, StatusCode::OK);
    let line = json!({"position": 1, "description": "Cleaning", "quantity": "1.5", "unit_price": "80.00 USD", "total": "0.00 USD"});
    let expected = json!([{"draft_number": "D-2026-0002", "stage": "invoice", "status": "draft", "date": "2026-10-22", "due_date": "2026-11-21", "total": "0.00 USD", "balance_due": "0.00 USD", "lines": [line], "attributes": {}}]);
    assert_eq!(drafts, expected, "no number yet, left out");

    let numbers = |found: Value| {
        found
            .as_array()
            .unwrap()
            .iter()
            .map(|trade| trade["draft_number"].clone())
            .collect::<Vec<_>>()
    };
    let (_, by_number, _) = clinic
        .tool("search_trades", json!({"number": "INV-2026-0001"}))
        .await;
    assert_eq!(numbers(by_number), [json!("D-2026-0001")], "by its number");
    let (_, by_draft, _) = clinic
        .tool(
            "search_trades",
            json!({"number": "D-2026-0002", "status": "draft"}),
        )
        .await;
    assert_eq!(
        numbers(by_draft),
        [json!("D-2026-0002")],
        "or its draft number, with the other filters"
    );
    let (_, none, _) = clinic
        .tool("search_trades", json!({"number": "INV-2026"}))
        .await;
    assert_eq!(none, json!([]), "exactly");
}

// --- Trades ---

/// A supplier the clinic buys from.
fn acme() -> Value {
    json!({"first_name": "Acme", "email": "sales@acme.example"})
}

/// Each line's position, SKU, description, quantity and price.
fn lines(trade: &Value) -> Vec<Value> {
    let fields = ["position", "sku", "description", "quantity", "unit_price"];
    trade["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| json!(fields.map(|field| line[field].clone())))
        .collect()
}

dual!(create_trade_makes_a_trade_with_its_lines);
async fn create_trade_makes_a_trade_with_its_lines(pool: Db) {
    let clinic = Clinic::new(pool).await;
    clinic.post("clients", json!({"first_name": "Acme", "last_name": "Supplies", "name": "Acme Supplies", "role": "supplier", "email": "sales@acme.example"})).await;

    let rfq = json!({"stage": "rfq", "seller": acme(), "reference": "PO-17", "date": "2026-12-10", "due_date": "2026-12-20", "currency": "USD",
        "lines": [{"sku": "OIL-01", "quantity": "10"}, {"description": "Delivery", "quantity": "1"}]});
    let (status, created, _) = clinic.tool("create_trade", rfq).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(
        (
            created["draft_number"].clone(),
            created["stage"].clone(),
            created["status"].clone(),
            created["reference"].clone()
        ),
        (
            json!("D-2026-0001"),
            json!("rfq"),
            json!("draft"),
            json!("PO-17")
        )
    );
    let expected = [
        json!([1, "OIL-01", "Lavender oil", "10", null]),
        json!([2, null, "Delivery", "1", null]),
    ];
    assert_eq!(
        lines(&created),
        expected,
        "an RFQ has no prices; a SKU gives the product's name"
    );

    let stored = clinic.plain("GET", "trades").await["items"].clone();
    assert_eq!(
        (
            stored[0]["buyer_kind"].clone(),
            stored[0]["seller_kind"].clone()
        ),
        (json!("tenant"), json!("client")),
        "the clinic buys"
    );

    let both = json!({"stage": "quote", "buyer": ada(), "seller": acme(), "date": "2026-12-10", "due_date": "2026-12-20", "currency": "USD", "lines": []});
    let (status, _, text) = clinic.tool("create_trade", both).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the clinic is one side: {text}"
    );
    let unknown = json!({"stage": "quote", "buyer": ada(), "date": "2026-12-10", "due_date": "2026-12-20", "currency": "USD", "lines": [{"sku": "NONE", "quantity": "1"}]});
    let (status, _, text) = clinic.tool("create_trade", unknown).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
    assert_eq!(
        clinic.plain("GET", "trades").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "nothing made"
    );
}

dual!(a_purchase_goes_from_rfq_to_invoice_through_the_tools);
async fn a_purchase_goes_from_rfq_to_invoice_through_the_tools(pool: Db) {
    let clinic = Clinic::new(pool).await;
    clinic.post("clients", json!({"first_name": "Acme", "last_name": "Supplies", "name": "Acme Supplies", "role": "supplier", "email": "sales@acme.example"})).await;
    let rfq = json!({"stage": "rfq", "seller": acme(), "reference": "PO-17", "date": "2026-12-10", "due_date": "2026-12-20", "currency": "USD", "lines": [{"sku": "OIL-01", "quantity": "10"}]});
    clinic.tool("create_trade", rfq).await;
    let act = |action: &str| {
        clinic.tool(
            "update_trade",
            json!({"trade": "D-2026-0001", "action": action}),
        )
    };
    let change = |changes: Value| {
        let mut body = changes;
        body["trade"] = json!("D-2026-0001");
        clinic.tool("change_trade_lines", body)
    };

    let asked = act("send").await.1;
    assert_eq!(
        (asked["status"].clone(), asked["sent_by"].clone()),
        (json!("sent"), json!("buyer")),
        "{asked}"
    );
    let quoting = act("accept").await.1;
    assert_eq!(
        quoting["sent_by"], "buyer",
        "who sent last stays until the next send: {quoting}"
    );
    assert_eq!(
        (quoting["stage"].clone(), quoting["status"].clone()),
        (json!("quote"), json!("draft")),
        "{quoting}"
    );
    let (status, priced, _) =
        change(json!({"set": [{"position": 1, "unit_price": "12.00"}]})).await;
    assert_eq!(
        (status, lines(&priced)),
        (
            StatusCode::OK,
            vec![json!([1, "OIL-01", "Lavender oil", "10", "12.00 USD"])]
        ),
        "{priced}"
    );
    assert_eq!(act("send").await.1["total"], "120.00 USD");

    let countering = act("revise").await.1;
    assert_eq!(
        (
            countering["stage"].clone(),
            countering["status"].clone(),
            countering["sent_by"].clone()
        ),
        (json!("quote"), json!("draft"), json!("seller")),
        "a counter-offer: {countering}"
    );
    let counter = json!({"set": [{"position": 1, "unit_price": "10.00"}], "add": [{"description": "Delivery", "quantity": "1", "unit_price": "5.00"}]});
    let (status, countered, _) = change(counter).await;
    assert_eq!(status, StatusCode::OK, "{countered}");
    assert_eq!(
        lines(&countered),
        vec![
            json!([1, "OIL-01", "Lavender oil", "10", "10.00 USD"]),
            json!([2, null, "Delivery", "1", "5.00 USD"])
        ]
    );
    let (status, removed, _) = change(json!({"remove": [2]})).await;
    assert_eq!(
        (status, removed["lines"].as_array().unwrap().len()),
        (StatusCode::OK, 1),
        "{removed}"
    );
    assert_eq!(act("send").await.1["total"], "100.00 USD");

    let (status, _, text) = change(json!({"set": [{"position": 1, "quantity": "20"}]})).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a sent trade is not changed: {text}"
    );
    act("revise").await;
    let (status, _, text) = change(json!({"remove": [9]})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no line 9: {text}");
    act("send").await;

    assert_eq!(act("accept").await.1["stage"], "order");
    act("send").await;
    assert_eq!(act("accept").await.1["stage"], "invoice");
    let billed = act("send").await.1;
    assert_eq!(
        (
            billed["stage"].clone(),
            billed["status"].clone(),
            billed["balance_due"].clone()
        ),
        (json!("invoice"), json!("sent"), json!("100.00 USD")),
        "{billed}"
    );

    let (_, by_reference, _) = clinic
        .tool("search_trades", json!({"reference": "PO-17"}))
        .await;
    assert_eq!(by_reference.as_array().unwrap().len(), 1, "{by_reference}");
    let (_, orders, _) = clinic
        .tool("search_trades", json!({"stage": "order"}))
        .await;
    assert_eq!(orders, json!([]), "it is a trade now");
}

// --- Attributes ---

dual!(every_answer_carries_the_attributes_stored);
async fn every_answer_carries_the_attributes_stored(pool: Db) {
    let clinic = Clinic::new(pool).await;
    let tagged = json!({"tag": "vip"});
    let client = clinic.plain("GET", "clients").await["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    tag(&clinic, format!("clients/{client}")).await;
    let product = clinic.plain("GET", "products").await["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    tag(&clinic, format!("products/{product}")).await;

    let (_, found, _) = clinic.tool("find_client", json!({"text": "Ada"})).await;
    assert_eq!(found[0]["attributes"], tagged, "{found}");
    let (_, catalog, _) = clinic.tool("search_catalog", json!({})).await;
    assert_eq!(
        catalog["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["attributes"].clone())
            .collect::<Vec<_>>(),
        [tagged.clone(), json!({})],
        "the product tagged, the service not: {catalog}"
    );

    let (_, booked, _) = clinic
        .book(ada(), &at(monday(), "09:00"), &at(monday(), "12:00"))
        .await;
    assert_eq!(booked["attributes"], json!({}), "always there: {booked}");
    let id = clinic.appointments().await[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    tag(&clinic, format!("appointments/{id}")).await;
    let (_, searched, _) = clinic
        .tool("search_appointments", json!({"client": ada()}))
        .await;
    assert_eq!(searched[0]["attributes"], tagged, "{searched}");

    let trade = clinic.draft().await;
    tag(&clinic, format!("trades/{}", trade["id"].as_str().unwrap())).await;
    let (_, trades, _) = clinic.tool("search_trades", json!({})).await;
    assert_eq!(trades[0]["attributes"], tagged, "{trades}");
}

async fn tag(clinic: &Clinic, path: String) {
    let (status, tagged, _) = call(
        &clinic.app,
        "PATCH",
        &format!("/api/v1/tenants/{}/{path}", clinic.tenant),
        json!({"attributes": {"tag": "vip"}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{tagged}");
}

// --- Binding and names ---

#[test]
fn the_document_names_no_tenant() {
    let (_, spec) = megh::model::router().split_for_parts();
    let spec = serde_json::to_string(&spec).unwrap();
    assert!(!spec.contains("tenant_id"), "{spec}");
}

dual!(a_tool_acts_only_in_the_tenant_it_is_mounted_for);
async fn a_tool_acts_only_in_the_tenant_it_is_mounted_for(pool: Db) {
    let other = Clinic::new(pool.clone()).await;
    let clinic = Clinic::new(pool).await;
    stocked(&other, 1, 0).await;

    let (status, found, _) = clinic
        .tool(
            "search_catalog",
            json!({"tenant_id": other.tenant, "kind": "product"}),
        )
        .await;
    assert_eq!(
        (status, names_of(&found)),
        (StatusCode::OK, vec!["Lavender oil".to_string()]),
        "a tenant in the body is not read"
    );

    let member = megh::Member {
        id: Uuid::now_v7(),
        tenant_id: clinic.tenant,
        user_id: Uuid::now_v7(),
        role: None,
        grants: vec!["*".into()],
        joined_at: chrono::Utc::now(),
        invited_by: None,
    };
    let signed_in = clinic.app.clone().layer(Extension(member));
    let search = |tenant: Uuid| format!("/api/v1/tenants/{tenant}/tools/search_catalog");
    let (own, _, _) = call(&signed_in, "POST", &search(clinic.tenant), json!({})).await;
    let (theirs, _, _) = call(&signed_in, "POST", &search(other.tenant), json!({})).await;
    assert_eq!((own, theirs), (StatusCode::OK, StatusCode::FORBIDDEN));
}

dual!(a_tool_mounted_without_a_tenant_reads_none_from_the_request);
async fn a_tool_mounted_without_a_tenant_reads_none_from_the_request(pool: Db) {
    let clinic = Clinic::new(pool.clone()).await;
    let (tools, _) = megh::model::router().split_for_parts();
    let unmounted = tools
        .layer(from_fn(authorizer))
        .layer(Extension(vec![Grant::new("*")]))
        .with_state(AppContext { pool });

    let (in_body, _, text) = call(
        &unmounted,
        "POST",
        "/tools/search_catalog",
        json!({"tenant_id": clinic.tenant}),
    )
    .await;
    assert_eq!(in_body, StatusCode::BAD_REQUEST, "{text}");
    let (in_query, _, text) = call(
        &unmounted,
        "POST",
        &format!("/tools/search_catalog?tenant_id={}", clinic.tenant),
        json!({}),
    )
    .await;
    assert_eq!(in_query, StatusCode::BAD_REQUEST, "{text}");
}

#[test]
fn each_tool_is_named_as_its_function() {
    let (_, spec) = megh::model::router().split_for_parts();
    let spec = serde_json::to_value(spec).unwrap();
    let tools = [
        "find_open_times",
        "book_appointment",
        "reschedule_appointment",
        "update_appointment",
        "search_appointments",
        "find_client",
        "save_client",
        "search_catalog",
        "search_trades",
        "record_payment",
        "update_trade",
        "create_trade",
        "change_trade_lines",
    ];
    tools.iter().for_each(|name| {
        let path = format!("/tools/{name}");
        assert_eq!(
            spec["paths"][&path]["post"]["operationId"],
            json!(name),
            "{path}"
        );
    });
    assert_eq!(
        spec["paths"].as_object().unwrap().len(),
        tools.len(),
        "only these tools: {}",
        spec["paths"]
    );

    let (_, booking) = megh::booking::router().split_for_parts();
    let booking = serde_json::to_value(booking).unwrap();
    assert_eq!(
        booking["paths"]["/tenants/{tenant_id}/appointments/{id}"]["get"]["operationId"],
        "appointments_get",
        "the plain routes keep their names"
    );
}
