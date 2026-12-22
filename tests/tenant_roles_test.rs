//! Tenant roles (PRD 5, docs/TPD-grants.md, #339): a tenant defines roles, each a set of grants; a member or client
//! may do what its role and its own grants allow; a member gives only grants its own grants cover; megh gives no other
//! grant.

#[macro_use]
mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn;
use axum::{Extension, Router};
use megh::auth::JwtSession;
use megh::auth::rest::AppContext;
use megh::tenant::Role;
use megh::{Db, Grant, Tenants, authorizer};
use serde_json::{Value, json};
use tower::util::MapRequestLayer;
use tower::{Layer, ServiceExt};
use uuid::Uuid;

const SECRET: &[u8] = b"tenant-roles-test-secret-32-bytes";

async fn tenant(pool: &Db) -> Uuid {
    Db::query_scalar("INSERT INTO tenants (name) VALUES ('Salon') RETURNING id")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn member(pool: &Db, tenant: Uuid) -> Uuid {
    Db::query_scalar(
        "INSERT INTO tenant_members (id, tenant_id, user_id) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(Uuid::now_v7())
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn client(pool: &Db, tenant: Uuid, role: Option<&str>, grants: Option<&str>) -> Uuid {
    Db::query_scalar("INSERT INTO clients (tenant_id, id, first_name, last_name, name, role, grants) VALUES ($1, $2, 'Ada', 'L', 'Ada', $3, $4) RETURNING id")
        .bind(tenant)
        .bind(Uuid::now_v7())
        .bind(role)
        .bind(grants)
        .fetch_one(pool)
        .await
        .unwrap()
}

fn strings(grants: &[&str]) -> Vec<String> {
    grants.iter().map(|grant| grant.to_string()).collect()
}

fn role(tenant: Uuid, name: &str, grants: &[&str]) -> Role {
    Role {
        tenant_id: tenant,
        name: name.into(),
        grants: strings(grants),
    }
}

/// The tenant routes behind the authorizer, called by someone holding `held`.
fn app(pool: Db, held: &[&str]) -> Router {
    let (api, _) = megh::tenant::router().split_for_parts();
    Router::new()
        .nest("/api/v1", api.layer(from_fn(authorizer)))
        .layer(Extension(
            held.iter()
                .map(|grant| Grant::new(*grant))
                .collect::<Vec<_>>(),
        ))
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

async fn member_row(pool: &Db, id: Uuid) -> (Option<String>, Option<String>) {
    Db::query_as("SELECT role, grants FROM tenant_members WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn client_row(pool: &Db, id: Uuid) -> (Option<String>, Option<String>) {
    Db::query_as("SELECT role, grants FROM clients WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

fn scope(grants: &[Grant]) -> Vec<String> {
    grants
        .iter()
        .map(|grant| grant.as_str().to_string())
        .collect()
}

#[test]
fn grants_are_covered_only_by_equal_or_wider_grants() {
    let held = [Grant::new("invoices:*"), Grant::new("clients:read")];
    assert!(Grant::covered(
        &held,
        &[
            Grant::new("invoices:read:1"),
            Grant::new("invoices:create"),
            Grant::new("clients:read")
        ]
    ));
    assert!(!Grant::covered(
        &held,
        &[Grant::new("invoices:read"), Grant::new("clients:update")]
    ));
    assert!(!Grant::covered(&held, &[Grant::new("*")]));
    assert!(Grant::covered(
        &[Grant::new("*")],
        &[Grant::new("*"), Grant::new("anything:at:all")]
    ));
    assert!(Grant::covered(&[], &[]));
    assert!(!Grant::covered(&[], &[Grant::new("invoices:read")]));
}

dual!(a_tenant_puts_lists_and_deletes_its_roles);
async fn a_tenant_puts_lists_and_deletes_its_roles(pool: Db) {
    let (salon, spa) = (tenant(&pool).await, tenant(&pool).await);
    let tenants = Tenants::new(pool.clone());

    tenants
        .put_role(role(salon, "staff", &["invoices:read"]))
        .await
        .unwrap();
    let replaced = tenants
        .put_role(role(salon, "staff", &["invoices:*"]))
        .await
        .unwrap();
    tenants
        .put_role(role(salon, "guest", &["messages:create"]))
        .await
        .unwrap();
    tenants
        .put_role(role(spa, "staff", &["clients:*"]))
        .await
        .unwrap();

    assert_eq!(replaced, role(salon, "staff", &["invoices:*"]));
    let mut names = tenants.roles(salon).await.unwrap();
    names.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(
        names,
        [
            role(salon, "guest", &["messages:create"]),
            role(salon, "staff", &["invoices:*"])
        ]
    );

    tenants.delete_role(salon, "staff").await.unwrap();
    assert_eq!(
        tenants.roles(salon).await.unwrap(),
        [role(salon, "guest", &["messages:create"])]
    );
    assert_eq!(
        tenants.roles(spa).await.unwrap(),
        [role(spa, "staff", &["clients:*"])]
    );
}

dual!(a_party_holds_its_roles_grants_then_its_own);
async fn a_party_holds_its_roles_grants_then_its_own(pool: Db) {
    let (salon, spa) = (tenant(&pool).await, tenant(&pool).await);
    let tenants = Tenants::new(pool.clone());
    tenants
        .put_role(role(salon, "staff", &["invoices:*"]))
        .await
        .unwrap();
    tenants
        .put_role(role(spa, "nurse", &["clients:*"]))
        .await
        .unwrap();
    let own = strings(&["invoices:read:123"]);

    assert_eq!(
        tenants.grants(salon, Some("staff"), &own).await.unwrap(),
        strings(&["invoices:*", "invoices:read:123"])
    );
    assert_eq!(
        tenants.grants(salon, Some("nurse"), &own).await.unwrap(),
        own,
        "another tenant's role matches nothing"
    );
    assert_eq!(
        tenants.grants(salon, None, &own).await.unwrap(),
        own,
        "no role matches nothing"
    );
    assert_eq!(
        tenants.grants(salon, Some("staff"), &[]).await.unwrap(),
        strings(&["invoices:*"])
    );
}

dual!(a_role_is_put_only_with_grants_the_caller_covers);
async fn a_role_is_put_only_with_grants_the_caller_covers(pool: Db) {
    let salon = tenant(&pool).await;
    let uri = format!("/api/v1/tenants/{salon}/roles/staff");
    let read = format!("tenants:read:{salon}");
    let narrow = app(pool.clone(), &[&read, "roles:*"]);
    let wide = app(pool.clone(), &[&read, "roles:*", "invoices:*"]);

    let refused = call(&narrow, "PUT", &uri, json!({"grants": ["invoices:*"]})).await;
    let put = call(
        &wide,
        "PUT",
        &uri,
        json!({"grants": ["invoices:read", "invoices:create"]}),
    )
    .await;
    let listed = call(
        &wide,
        "GET",
        &format!("/api/v1/tenants/{salon}/roles"),
        Value::Null,
    )
    .await;

    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(
        put,
        (
            StatusCode::OK,
            json!({"tenant_id": salon, "name": "staff", "grants": ["invoices:read", "invoices:create"]})
        )
    );
    assert_eq!(
        listed,
        (
            StatusCode::OK,
            json!([{"tenant_id": salon, "name": "staff", "grants": ["invoices:read", "invoices:create"]}])
        )
    );
}

dual!(a_role_is_deleted_by_a_caller_granted_to);
async fn a_role_is_deleted_by_a_caller_granted_to(pool: Db) {
    let salon = tenant(&pool).await;
    Tenants::new(pool.clone())
        .put_role(role(salon, "staff", &["invoices:*"]))
        .await
        .unwrap();
    let uri = format!("/api/v1/tenants/{salon}/roles/staff");

    let refused = call(
        &app(
            pool.clone(),
            &[&format!("tenants:read:{salon}"), "roles:read"],
        ),
        "DELETE",
        &uri,
        Value::Null,
    )
    .await;
    let deleted = call(&app(pool.clone(), &["*"]), "DELETE", &uri, Value::Null).await;

    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(deleted.0, StatusCode::OK);
    assert_eq!(Tenants::new(pool).roles(salon).await.unwrap(), []);
}

dual!(the_owner_permits_a_member_a_role_and_grants_of_its_own);
async fn the_owner_permits_a_member_a_role_and_grants_of_its_own(pool: Db) {
    let salon = tenant(&pool).await;
    let ann = member(&pool, salon).await;
    Tenants::new(pool.clone())
        .put_role(role(salon, "staff", &["invoices:*"]))
        .await
        .unwrap();

    let permitted = call(
        &app(pool.clone(), &["*"]),
        "POST",
        &format!("/api/v1/tenants/{salon}/members/{ann}:permit"),
        json!({"role": "staff", "grants": ["clients:read:123"]}),
    )
    .await;

    assert_eq!(permitted.0, StatusCode::OK);
    let (role, grants) = member_row(&pool, ann).await;
    assert_eq!(role.as_deref(), Some("staff"));
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&grants.unwrap()).unwrap(),
        ["clients:read:123"]
    );
}

dual!(a_member_permits_nothing_beyond_its_own_grants);
async fn a_member_permits_nothing_beyond_its_own_grants(pool: Db) {
    let salon = tenant(&pool).await;
    let ann = member(&pool, salon).await;
    Tenants::new(pool.clone())
        .put_role(role(salon, "staff", &["invoices:*"]))
        .await
        .unwrap();
    let uri = format!("/api/v1/tenants/{salon}/members/{ann}:permit");
    let read = format!("tenants:read:{salon}");
    let manager = app(
        pool.clone(),
        &[&read, "members:permit", "invoices:*", "clients:read"],
    );

    let wider_role = call(
        &app(pool.clone(), &[&read, "members:permit", "clients:*"]),
        "POST",
        &uri,
        json!({"role": "staff", "grants": []}),
    )
    .await;
    let wider_own = call(
        &manager,
        "POST",
        &uri,
        json!({"role": "staff", "grants": ["clients:update"]}),
    )
    .await;
    let covered = call(
        &manager,
        "POST",
        &uri,
        json!({"role": "staff", "grants": ["clients:read:7"]}),
    )
    .await;

    assert_eq!(
        wider_role.0,
        StatusCode::FORBIDDEN,
        "the role gives invoices:*, which the caller lacks"
    );
    assert_eq!(
        wider_own.0,
        StatusCode::FORBIDDEN,
        "clients:update is not covered by clients:read"
    );
    assert_eq!(covered.0, StatusCode::OK);
}

dual!(permitting_needs_the_permit_grant_and_a_member_of_the_tenant);
async fn permitting_needs_the_permit_grant_and_a_member_of_the_tenant(pool: Db) {
    let (salon, spa) = (tenant(&pool).await, tenant(&pool).await);
    let ann = member(&pool, salon).await;
    let body = json!({"role": "staff", "grants": []});

    let ungranted = call(
        &app(
            pool.clone(),
            &[
                &format!("tenants:read:{salon}"),
                "members:update",
                "invoices:*",
            ],
        ),
        "POST",
        &format!("/api/v1/tenants/{salon}/members/{ann}:permit"),
        body.clone(),
    )
    .await;
    let elsewhere = call(
        &app(pool.clone(), &["*"]),
        "POST",
        &format!("/api/v1/tenants/{spa}/members/{ann}:permit"),
        body,
    )
    .await;

    assert_eq!(ungranted.0, StatusCode::FORBIDDEN);
    assert_eq!(elsewhere.0, StatusCode::NOT_FOUND);
    assert_eq!(member_row(&pool, ann).await.0, None);
}

dual!(a_client_is_permitted_a_role_and_grants_of_its_own);
async fn a_client_is_permitted_a_role_and_grants_of_its_own(pool: Db) {
    let salon = tenant(&pool).await;
    let ada = client(&pool, salon, None, None).await;
    Tenants::new(pool.clone())
        .put_role(role(salon, "patient", &["messages:create"]))
        .await
        .unwrap();
    let uri = format!("/api/v1/tenants/{salon}/clients/{ada}:permit");
    let read = format!("tenants:read:{salon}");

    let refused = call(
        &app(pool.clone(), &[&read, "clients:permit"]),
        "POST",
        &uri,
        json!({"role": "patient", "grants": []}),
    )
    .await;
    let permitted = call(
        &app(
            pool.clone(),
            &[&read, "clients:permit", "messages:*", "appointments:read"],
        ),
        "POST",
        &uri,
        json!({"role": "patient", "grants": ["appointments:read:9"]}),
    )
    .await;

    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(permitted.0, StatusCode::OK);
    let (role, grants) = client_row(&pool, ada).await;
    assert_eq!(role.as_deref(), Some("patient"));
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&grants.unwrap()).unwrap(),
        ["appointments:read:9"]
    );
}

dual!(a_clients_token_carries_its_roles_grants_and_its_own_and_nothing_else);
async fn a_clients_token_carries_its_roles_grants_and_its_own_and_nothing_else(pool: Db) {
    let salon = tenant(&pool).await;
    Tenants::new(pool.clone())
        .put_role(role(salon, "patient", &["tenants:read", "messages:create"]))
        .await
        .unwrap();
    let ada = client(
        &pool,
        salon,
        Some("patient"),
        Some(r#"["appointments:read:9"]"#),
    )
    .await;
    let bob = client(&pool, salon, None, None).await;
    let jwt = JwtSession::new(SECRET, Duration::from_secs(60), pool.clone());

    assert_eq!(
        scope(&jwt.issue_client(salon, ada).await.unwrap().scope),
        ["tenants:read", "messages:create", "appointments:read:9"]
    );
    assert_eq!(
        scope(&jwt.issue_client(salon, bob).await.unwrap().scope),
        Vec::<String>::new()
    );
}

async fn session_member(pool: &Db, tenant: Uuid, role: &str, grants: &str) -> Uuid {
    let login = megh::UpsertUserInput {
        provider: "google".into(),
        account_id: "1".into(),
        email: "ann@example.com".into(),
        display_name: None,
        photo_url: None,
    };
    let user = megh::UserRepo::new(pool).upsert(&login).await.unwrap();
    Db::query(
        "INSERT INTO tenant_members (tenant_id, user_id, role, grants) VALUES ($1, $2, $3, $4)",
    )
    .bind(tenant)
    .bind(user.id)
    .bind(role)
    .bind(grants)
    .execute(pool)
    .await
    .unwrap();
    user.id
}

async fn login(
    session: tower_sessions::Session,
    axum::extract::Path(user_id): axum::extract::Path<Uuid>,
) {
    session.insert("user_id", user_id).await.unwrap();
}

dual!(a_members_renewed_token_carries_its_roles_grants_then_its_own);
async fn a_members_renewed_token_carries_its_roles_grants_then_its_own(pool: Db) {
    use axum::routing::get;
    use megh::auth::{AccessToken, JWT_COOKIE, jwt_session};
    let salon = tenant(&pool).await;
    Tenants::new(pool.clone())
        .put_role(role(salon, "staff", &["invoices:*"]))
        .await
        .unwrap();
    let user = session_member(&pool, salon, "staff", r#"["clients:read:123"]"#).await;
    let jwt = JwtSession::new(SECRET, Duration::from_secs(60), pool.clone());
    let app = Router::new()
        .route(
            "/whoami",
            get(|token: Extension<AccessToken>| async move { token.0.scope.clone() }),
        )
        .layer(axum::middleware::from_fn_with_state(jwt, jwt_session))
        .route("/login/{user_id}", get(login))
        .layer(tower_sessions::SessionManagerLayer::new(
            tower_sessions::MemoryStore::default(),
        ));
    let send = |uri: String, cookie: String| {
        let app = app.clone();
        async move {
            app.oneshot(
                Request::get(uri)
                    .header("cookie", cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
        }
    };

    let logged_in = send(format!("/login/{user}"), String::new()).await;
    let session = logged_in.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let renewed = send("/whoami".into(), session).await;

    assert!(
        renewed
            .headers()
            .get_all("set-cookie")
            .iter()
            .any(|value| value.to_str().unwrap().starts_with(JWT_COOKIE))
    );
    let scope = axum::body::to_bytes(renewed.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(
        std::str::from_utf8(&scope).unwrap(),
        "invoices:* clients:read:123"
    );
}

dual!(a_machines_token_carries_its_roles_grants_then_its_own);
async fn a_machines_token_carries_its_roles_grants_then_its_own(pool: Db) {
    use base64::Engine;
    let salon = tenant(&pool).await;
    Tenants::new(pool.clone())
        .put_role(role(salon, "machine", &["appointments:*"]))
        .await
        .unwrap();
    let registered = megh::UserRepo::new(&pool)
        .register_machine(salon, "agent", strings(&["invoices:read"]))
        .await
        .unwrap();
    let machine: Uuid = Db::query_scalar("SELECT m.id FROM tenant_members m JOIN users u ON u.id = m.user_id WHERE u.account_id = $1").bind(&registered.client_id).fetch_one(&pool).await.unwrap();
    Tenants::new(pool.clone())
        .permit_member(
            salon,
            machine,
            &megh::tenant::Permit {
                role: "machine".into(),
                grants: strings(&["invoices:read"]),
            },
        )
        .await
        .unwrap();
    let jwt = JwtSession::new(SECRET, Duration::from_secs(60), pool.clone());
    let app = megh::auth::client_credentials::token_router(
        megh::auth::http::MeghAuthState::new(pool.clone()),
        jwt,
    );
    let exchange = |form: &'static str| {
        let basic = base64::engine::general_purpose::STANDARD
            .encode(format!("{}:{}", registered.client_id, registered.secret));
        let request = Request::post("/auth/megh/token")
            .header("content-type", "application/x-www-form-urlencoded")
            .header("authorization", format!("Basic {basic}"))
            .body(Body::from(form))
            .unwrap();
        let app = app.clone();
        async move {
            let response = app.oneshot(request).await.unwrap();
            serde_json::from_slice::<Value>(
                &axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap(),
            )
            .unwrap()
        }
    };

    let full = exchange("grant_type=client_credentials").await;
    let narrowed = exchange("grant_type=client_credentials&scope=appointments%3Aread").await;

    assert_eq!(full["scope"], "appointments:* invoices:read");
    assert_eq!(
        narrowed["scope"], "appointments:read",
        "a requested scope may narrow the role's grants too"
    );
}
