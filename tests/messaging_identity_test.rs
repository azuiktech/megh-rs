//! Client identity (PRD 11.8): a token for a known client, a guest from the public route that costs nothing until it
//! answers (then kept in the session) and whose token is a bearer token the route answers, never a cookie (#345), the
//! guest's chat moved to the client it turns out to be, and the broker letting a client follow only its own topics.

#[macro_use]
mod common;

use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Request, Response, StatusCode, header};
use axum::middleware::{from_fn, from_fn_with_state};
use axum::{Extension, Router};
use jsonwebtoken::{EncodingKey, Header, encode, get_current_timestamp};
use megh::Db;
use megh::auth::rest::AppContext;
use megh::auth::{AccessToken, JWT_COOKIE, JwtSession, jwt_session};
use megh::messaging::{File, Messaging, MessagingError, Notice, Party, Signal, Surface};
use megh::tenant::Role;
use megh::{Broker, Tenants, Topic, authorizer};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver as Receiver, unbounded_channel as channel};
use tower::ServiceExt;
use tower_sessions::{MemoryStore, SessionManagerLayer};
use uuid::Uuid;

const SECRET: &[u8] = b"identity-test-secret-of-32-bytes!";
const BASE: &str = "https://app.example.com/api/v1";

/// What a tenant lets its guests and clients do: chat with its members.
const CHAT: [&str; 6] = [
    "tenants:read",
    "members:read",
    "messages:create",
    "events:create",
    "attachments:create",
    "attachments:read",
];

/// A tenant whose `walk-in` and `client` roles may chat.
async fn tenant(pool: &Db, name: &str) -> Uuid {
    let tenant = Db::query_scalar("INSERT INTO tenants (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
    let chat: Vec<String> = CHAT.iter().map(|grant| grant.to_string()).collect();
    for role in ["walk-in", "client"] {
        Tenants::new(pool.clone())
            .put_role(Role {
                tenant_id: tenant,
                name: role.into(),
                grants: chat.clone(),
            })
            .await
            .unwrap();
    }
    tenant
}

async fn client(pool: &Db, tenant: Uuid, name: &str) -> Uuid {
    Db::query_scalar("INSERT INTO clients (tenant_id, id, first_name, last_name, name, role) VALUES ($1, $2, $3, $3, $3, 'client') RETURNING id")
        .bind(tenant)
        .bind(Uuid::now_v7())
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// The business gives every client minted the role `walk-in`.
fn walk_in(
    _: Db,
    _: Uuid,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Option<String>, megh::LifecycleError>> + Send>,
> {
    Box::pin(async { Ok(Some("walk-in".into())) })
}

fn jwt(pool: &Db) -> JwtSession {
    JwtSession::new(SECRET, Duration::from_secs(300), pool.clone()).with_mint(walk_in)
}

fn app(pool: Db, broker: Broker) -> Router {
    let jwt = jwt(&pool);
    let (guests, _) = megh::messaging::guests(jwt.clone()).split_for_parts();
    let (api, _) = megh::messaging::router(1 << 20, BASE).split_for_parts();
    let api = api
        .layer(from_fn(authorizer))
        .layer(from_fn_with_state(jwt, jwt_session));
    Router::new()
        .nest("/api/v1", guests.merge(api))
        .layer(Extension(broker))
        .layer(SessionManagerLayer::new(MemoryStore::default()))
        .with_state(AppContext { pool })
}

async fn call(
    app: &Router,
    uri: &str,
    cookie: &str,
    bearer: Option<&str>,
    body: Value,
) -> Response<Body> {
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/json");
    let request = bearer.into_iter().fold(request, |request, token| {
        request.header(header::AUTHORIZATION, format!("Bearer {token}"))
    });
    app.clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
}

/// A cookie the response set, as `name=value`.
fn set(response: &Response<Body>, name: &str) -> Option<String> {
    let all = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect::<Vec<_>>();
    all.into_iter()
        .find(|v| v.starts_with(&format!("{name}=")))
        .map(|v| v.split(';').next().unwrap().to_string())
}

async fn json(response: Response<Body>) -> Value {
    serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap()
}

/// The website's visit, holding `held` or no token: the guest's id and the token the route answers. The route sets no
/// token cookie.
async fn visit(app: &Router, tenant: Uuid, held: Option<&str>) -> (Uuid, String) {
    let response = call(
        app,
        &format!("/api/v1/tenants/{tenant}/guests"),
        "",
        held,
        json!({}),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        set(&response, JWT_COOKIE),
        None,
        "the guest route sets no token cookie"
    );
    let answer = json(response).await;
    (
        answer["client_id"].as_str().unwrap().parse().unwrap(),
        answer["token"].as_str().unwrap().to_string(),
    )
}

/// A message from the guest holding `token`.
async fn say(app: &Router, tenant: Uuid, member: Uuid, token: &str, text: &str) -> Response<Body> {
    call(
        app,
        &format!("/api/v1/tenants/{tenant}/members/{member}/messages"),
        "",
        Some(token),
        json!({"body": {"text": text}}),
    )
    .await
}

/// A guest token for `client` that expired `ago` before now, signed with `secret`.
fn lapsed(secret: &[u8], tenant: Uuid, client: Uuid, ago: Duration) -> String {
    let exp = get_current_timestamp() - ago.as_secs();
    let token = AccessToken {
        sub: client,
        iss: "megh".into(),
        aud: vec![tenant.to_string()],
        exp,
        iat: exp - 300,
        client_id: "megh".into(),
        scope: CHAT.join(" "),
        roles: vec!["walk-in".into()],
    };
    encode(
        &Header::default(),
        &token,
        &EncodingKey::from_secret(secret),
    )
    .unwrap()
}

const DAY: u64 = 24 * 60 * 60;

async fn stored(pool: &Db, client: Uuid) -> i64 {
    Db::query_scalar("SELECT count(*) FROM messages WHERE client_id = $1")
        .bind(client)
        .fetch_one(pool)
        .await
        .unwrap()
}

fn notices(messaging: &Messaging, me: Party) -> Receiver<Notice> {
    let (tx, rx) = channel();
    messaging.on_event(me, move |notice| tx.send(notice).unwrap());
    rx
}

dual!(a_known_client_gets_a_token_that_carries_its_roles_grants);
async fn a_known_client_gets_a_token_that_carries_its_roles_grants(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let ada = client(&pool, salon, "Ada").await;
    let app = app(pool.clone(), Broker::new());

    let issued = jwt(&pool).issue_client(salon, ada).await.unwrap();
    let sent = call(
        &app,
        &format!(
            "/api/v1/tenants/{salon}/members/{}/messages",
            Uuid::now_v7()
        ),
        "",
        Some(&issued.jwt),
        json!({"body": {"text": "hi"}}),
    )
    .await;

    let scope = issued
        .scope
        .iter()
        .map(|grant| grant.as_str().to_string())
        .collect::<Vec<_>>();
    assert_eq!(scope, CHAT);
    assert_eq!(sent.status(), StatusCode::OK);
    assert_eq!(stored(&pool, ada).await, 1);
}

dual!(a_known_clients_token_is_refused_in_another_tenant);
async fn a_known_clients_token_is_refused_in_another_tenant(pool: Db) {
    let (salon, spa) = (tenant(&pool, "Salon").await, tenant(&pool, "Spa").await);
    let ada = client(&pool, salon, "Ada").await;
    let app = app(pool.clone(), Broker::new());

    let issued = jwt(&pool).issue_client(salon, ada).await.unwrap();
    let sent = call(
        &app,
        &format!("/api/v1/tenants/{spa}/members/{}/messages", Uuid::now_v7()),
        "",
        Some(&issued.jwt),
        json!({"body": {}}),
    )
    .await;

    assert_eq!(sent.status(), StatusCode::FORBIDDEN);
}

async fn guests(pool: &Db, tenant: Uuid) -> i64 {
    Db::query_scalar("SELECT count(*) FROM clients WHERE tenant_id = $1")
        .bind(tenant)
        .fetch_one(pool)
        .await
        .unwrap()
}

dual!(a_visit_answers_a_token_and_writes_no_client_no_session_no_message_and_no_cookie);
async fn a_visit_answers_a_token_and_writes_no_client_no_session_no_message_and_no_cookie(
    pool: Db,
) {
    let salon = tenant(&pool, "Salon").await;
    let app = app(pool.clone(), Broker::new());

    let response = call(
        &app,
        &format!("/api/v1/tenants/{salon}/guests"),
        "",
        None,
        json!({}),
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .count(),
        0,
        "no cookie, no session"
    );
    let answer = json(response).await;
    let guest: Uuid = answer["client_id"].as_str().unwrap().parse().unwrap();
    assert_eq!(answer["expires_in"], 300);
    assert!(
        answer["token"]
            .as_str()
            .is_some_and(|token| !token.is_empty())
    );
    assert_eq!(
        (guests(&pool, salon).await, stored(&pool, guest).await),
        (0, 0)
    );
}

dual!(a_members_token_cookie_is_left_alone);
async fn a_members_token_cookie_is_left_alone(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let app = app(pool.clone(), Broker::new());

    let response = call(
        &app,
        &format!("/api/v1/tenants/{salon}/guests"),
        &format!("{JWT_COOKIE}=a-members-token"),
        None,
        json!({}),
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(set(&response, JWT_COOKIE), None);
}

dual!(a_reload_is_the_same_guest);
async fn a_reload_is_the_same_guest(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let app = app(pool.clone(), Broker::new());

    let (guest, token) = visit(&app, salon, None).await;
    let (again, _) = visit(&app, salon, Some(&token)).await;

    assert_eq!(again, guest);
    assert_eq!(guests(&pool, salon).await, 0);
}

dual!(a_guest_whose_token_expired_less_than_a_year_ago_is_the_same_guest);
async fn a_guest_whose_token_expired_less_than_a_year_ago_is_the_same_guest(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let app = app(pool.clone(), Broker::new());
    let (guest, token) = visit(&app, salon, None).await;
    assert_eq!(
        say(&app, salon, Uuid::now_v7(), &token, "hello")
            .await
            .status(),
        StatusCode::OK
    );

    let (back, renewed) = visit(
        &app,
        salon,
        Some(&lapsed(
            SECRET,
            salon,
            guest,
            Duration::from_secs(364 * DAY),
        )),
    )
    .await;

    assert_eq!(back, guest);
    assert_eq!(
        say(&app, salon, Uuid::now_v7(), &renewed, "back again")
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(stored(&pool, guest).await, 2);
}

dual!(a_guest_whose_token_expired_over_a_year_ago_is_a_new_guest);
async fn a_guest_whose_token_expired_over_a_year_ago_is_a_new_guest(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let app = app(pool.clone(), Broker::new());
    let (guest, _) = visit(&app, salon, None).await;

    let (back, _) = visit(
        &app,
        salon,
        Some(&lapsed(
            SECRET,
            salon,
            guest,
            Duration::from_secs(366 * DAY),
        )),
    )
    .await;

    assert_ne!(back, guest);
}

dual!(a_token_signed_with_another_secret_is_a_new_guest);
async fn a_token_signed_with_another_secret_is_a_new_guest(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let app = app(pool.clone(), Broker::new());
    let (guest, _) = visit(&app, salon, None).await;

    let (back, _) = visit(
        &app,
        salon,
        Some(&lapsed(
            b"another-secret-of-thirty-two-byte",
            salon,
            guest,
            Duration::from_secs(DAY),
        )),
    )
    .await;

    assert_ne!(back, guest);
}

dual!(the_first_answer_writes_the_guest);
async fn the_first_answer_writes_the_guest(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let app = app(pool.clone(), Broker::new());

    let (guest, token) = visit(&app, salon, None).await;
    let answered = say(&app, salon, Uuid::now_v7(), &token, "hello").await;

    assert_eq!(answered.status(), StatusCode::OK);
    let names: (String, String, String, Option<String>) = Db::query_as("SELECT first_name, last_name, name, role FROM clients WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL")
        .bind(salon)
        .bind(guest)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        names,
        (
            "Guest".into(),
            "Guest".into(),
            "Guest".into(),
            Some("walk-in".into())
        )
    );
    assert_eq!(stored(&pool, guest).await, 1);
    say(&app, salon, Uuid::now_v7(), &token, "again").await;
    assert_eq!(guests(&pool, salon).await, 1);
}

dual!(a_guest_in_another_tenant_is_another_guest);
async fn a_guest_in_another_tenant_is_another_guest(pool: Db) {
    let (salon, spa) = (tenant(&pool, "Salon").await, tenant(&pool, "Spa").await);
    let app = app(pool.clone(), Broker::new());

    let (at_salon, token) = visit(&app, salon, None).await;
    let (at_spa, _) = visit(&app, spa, Some(&token)).await;

    assert_ne!(at_spa, at_salon);
}

dual!(an_answered_guests_expired_token_is_renewed_from_the_session);
async fn an_answered_guests_expired_token_is_renewed_from_the_session(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let app = app(pool.clone(), Broker::new());

    let (guest, token) = visit(&app, salon, None).await;
    let answered = say(&app, salon, Uuid::now_v7(), &token, "hello").await;
    let session = set(&answered, "id").unwrap();
    let renewed = call(
        &app,
        &format!(
            "/api/v1/tenants/{salon}/members/{}/messages",
            Uuid::now_v7()
        ),
        &session,
        None,
        json!({"body": {"text": "back again"}}),
    )
    .await;

    assert_eq!(renewed.status(), StatusCode::OK);
    assert!(set(&renewed, JWT_COOKIE).is_some());
    assert_eq!(stored(&pool, guest).await, 2);
}

dual!(identifying_moves_the_guests_chat_to_the_client_and_removes_the_guest);
async fn identifying_moves_the_guests_chat_to_the_client_and_removes_the_guest(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let ada = client(&pool, salon, "Ada").await;
    let broker = Broker::new();
    let app = app(pool.clone(), broker.clone());
    let messaging = Messaging::new(pool.clone(), broker, salon).with_files_at(BASE);
    let agent = Party::Member(Uuid::now_v7());

    let (guest, token) = visit(&app, salon, None).await;
    say(
        &app,
        salon,
        match agent {
            Party::Member(id) => id,
            Party::Client(id) => id,
        },
        &token,
        "book a haircut",
    )
    .await;
    messaging
        .send(
            Surface::new().text("Who are you?"),
            agent,
            Party::Client(guest),
        )
        .await
        .unwrap();
    messaging
        .attach(
            File {
                name: "a.txt".into(),
                mime_type: "text/plain".into(),
                bytes: b"hi".to_vec(),
            },
            Party::Client(guest),
            agent,
        )
        .await
        .unwrap();
    let mut widget = notices(&messaging, Party::Client(guest));
    tokio::time::sleep(Duration::from_millis(100)).await;

    messaging.identify(guest, ada).await.unwrap();

    let (deleted, moved_to): (bool, Option<Uuid>) =
        Db::query_as("SELECT deleted_at IS NOT NULL, moved_to FROM clients WHERE id = $1")
            .bind(guest)
            .fetch_one(&pool)
            .await
            .unwrap();
    let files: i64 = Db::query_scalar("SELECT count(*) FROM attachments WHERE client_id = $1")
        .bind(ada)
        .fetch_one(&pool)
        .await
        .unwrap();
    let notice = tokio::time::timeout(Duration::from_secs(2), widget.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (stored(&pool, guest).await, stored(&pool, ada).await, files),
        (0, 2, 1)
    );
    assert_eq!((deleted, moved_to), (true, Some(ada)));
    assert_eq!(
        (notice.from, notice.to, notice.signal),
        (agent, Party::Client(guest), Signal::Moved(ada))
    );
}

dual!(after_the_move_the_same_browser_is_the_client);
async fn after_the_move_the_same_browser_is_the_client(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let ada = client(&pool, salon, "Ada").await;
    let broker = Broker::new();
    let app = app(pool.clone(), broker.clone());
    let messaging = Messaging::new(pool.clone(), broker, salon);

    let (guest, first) = visit(&app, salon, None).await;
    let answered = say(&app, salon, Uuid::now_v7(), &first, "hello").await;
    let session = set(&answered, "id").unwrap();
    messaging.identify(guest, ada).await.unwrap();
    let (now, token) = visit(&app, salon, Some(&first)).await;
    let renewed = call(
        &app,
        &format!(
            "/api/v1/tenants/{salon}/members/{}/messages",
            Uuid::now_v7()
        ),
        &session,
        None,
        json!({"body": {"text": "renewed as Ada"}}),
    )
    .await;

    assert_eq!(now, ada);
    assert_eq!(
        say(&app, salon, Uuid::now_v7(), &token, "as Ada")
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(renewed.status(), StatusCode::OK);
    assert_eq!(
        (stored(&pool, ada).await, stored(&pool, guest).await),
        (3, 0)
    );
}

dual!(only_a_live_guest_is_identified);
async fn only_a_live_guest_is_identified(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let (ada, bob) = (
        client(&pool, salon, "Ada").await,
        client(&pool, salon, "Bob").await,
    );
    let messaging = Messaging::new(pool.clone(), Broker::new(), salon);

    messaging.identify(bob, ada).await.unwrap();

    assert!(matches!(
        messaging.identify(Uuid::now_v7(), ada).await,
        Err(MessagingError::NotFound)
    ));
    assert!(matches!(
        messaging.identify(bob, ada).await,
        Err(MessagingError::NotFound)
    ));
}

dual!(a_client_follows_only_its_own_topics);
async fn a_client_follows_only_its_own_topics(_pool: Db) {
    let (salon, spa, ada, bob) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let token = AccessToken {
        sub: ada,
        iss: "megh".into(),
        aud: vec![salon.to_string()],
        exp: u64::MAX,
        iat: 0,
        client_id: "megh".into(),
        scope: String::new(),
        roles: vec![],
    };
    let topic = |tenant: Uuid, client: Uuid| {
        Topic::new(format!("tenants/{tenant}/clients/{client}/members/*"))
    };

    assert!(megh::messaging::follows(Some(&token), &topic(salon, ada)));
    assert!(megh::messaging::follows(
        Some(&token),
        &Topic::new(format!(
            "tenants/{salon}/clients/{ada}/members/{}",
            Uuid::now_v7()
        ))
    ));
    assert!(!megh::messaging::follows(Some(&token), &topic(salon, bob)));
    assert!(!megh::messaging::follows(Some(&token), &topic(spa, ada)));
    assert!(!megh::messaging::follows(None, &topic(salon, ada)));
}

dual!(a_member_follows_only_the_topics_it_is_on);
async fn a_member_follows_only_the_topics_it_is_on(_pool: Db) {
    let (salon, spa, mia, sam, ada) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let token = AccessToken {
        sub: mia,
        iss: "megh".into(),
        aud: vec![salon.to_string()],
        exp: u64::MAX,
        iat: 0,
        client_id: "megh".into(),
        scope: String::new(),
        roles: vec![],
    };
    let topic = |tenant: Uuid, client: &str, member: Uuid| {
        Topic::new(format!(
            "tenants/{tenant}/clients/{client}/members/{member}"
        ))
    };

    assert!(megh::messaging::follows(
        Some(&token),
        &topic(salon, "*", mia)
    ));
    assert!(megh::messaging::follows(
        Some(&token),
        &topic(salon, &ada.to_string(), mia)
    ));
    assert!(!megh::messaging::follows(
        Some(&token),
        &topic(salon, "*", sam)
    ));
    assert!(!megh::messaging::follows(
        Some(&token),
        &topic(spa, "*", mia)
    ));
}

dual!(both_sides_hear_each_other_on_a_broker_that_lets_each_follow_only_its_own);
async fn both_sides_hear_each_other_on_a_broker_that_lets_each_follow_only_its_own(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let messaging = Messaging::new(
        pool.clone(),
        Broker::new().with_authorizer(megh::messaging::follows),
        salon,
    );
    let (agent, ada) = (Party::Member(Uuid::now_v7()), Party::Client(Uuid::now_v7()));
    let (heard, mut agent_heard) = channel();
    messaging.on(agent, move |message| heard.send(message).unwrap());
    let (told, mut ada_heard) = channel();
    messaging.on(ada, move |message| told.send(message).unwrap());
    tokio::time::sleep(Duration::from_millis(100)).await;

    messaging
        .send(Surface::new().text("hi"), ada, agent)
        .await
        .unwrap();
    messaging
        .send(Surface::new().text("hello"), agent, ada)
        .await
        .unwrap();

    let within = Duration::from_secs(2);
    assert_eq!(
        tokio::time::timeout(within, agent_heard.recv())
            .await
            .unwrap()
            .unwrap()
            .from,
        ada
    );
    assert_eq!(
        tokio::time::timeout(within, ada_heard.recv())
            .await
            .unwrap()
            .unwrap()
            .from,
        agent
    );
}
