//! Chat surfaces (TPD-messaging, #385): a surface is sent and stored as the sender wrote it; the avatar, time and read
//! mark are fields of the message; a blocking surface says so; the data beside a browser's message is kept with it.

#[macro_use]
mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn;
use axum::{Extension, Router};
use megh::auth::AccessToken;
use megh::auth::rest::AppContext;
use megh::messaging::{
    Avatar, History, Message, Messaging, Notice, Party, ReadMark, Signal, Surface, TimeFormat,
};
use megh::{Broker, Db, Grant, HistoryOptions, HistoryProvider, Topic, authorizer};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver as Receiver, unbounded_channel as channel};
use tower::ServiceExt;
use uuid::Uuid;

async fn tenant(pool: &Db) -> Uuid {
    Db::query_scalar("INSERT INTO tenants (name) VALUES ($1) RETURNING id")
        .bind("Salon")
        .fetch_one(pool)
        .await
        .unwrap()
}

fn marks() -> ReadMark {
    ReadMark {
        sent: "✓".into(),
        read: "✓✓".into(),
    }
}

fn configured(pool: &Db, broker: Broker, tenant: Uuid) -> Messaging {
    Messaging::new(pool.clone(), broker, tenant)
        .with_avatar(|_| Avatar::Text("XS".into()))
        .with_timestamp(TimeFormat("%H:%M"))
        .with_read_mark(marks())
}

fn pair() -> (Party, Party) {
    (Party::Member(Uuid::now_v7()), Party::Client(Uuid::now_v7()))
}

fn messages(messaging: &Messaging, me: Party) -> Receiver<Message> {
    let (tx, rx) = channel();
    messaging.on(me, move |message| tx.send(message).unwrap());
    rx
}

fn notices(messaging: &Messaging, me: Party) -> Receiver<Notice> {
    let (tx, rx) = channel();
    messaging.on_event(me, move |notice| tx.send(notice).unwrap());
    rx
}

async fn next<T>(rx: &mut Receiver<T>) -> T {
    tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap()
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(100)).await;
}

/// The data of every message kept for the client, oldest first, as a reconnecting browser receives it.
async fn kept(pool: &Db, tenant: Uuid, client: Party) -> Vec<Value> {
    let topic = Topic::new(format!(
        "tenants/{tenant}/clients/{}/members/*",
        client.id()
    ));
    let events = History::new(pool.clone())
        .fetch_history(
            &topic,
            &HistoryOptions {
                since: None,
                limit: None,
            },
        )
        .await
        .unwrap();
    events.into_iter().map(|event| event.data).collect()
}

/// A model's own a2ui, with ids the chat must not treat as its own.
fn own() -> Vec<Value> {
    vec![
        json!({"version": "1.0", "createSurface": {"surfaceId": "order", "catalogId": "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
            "sendDataModel": true, "dataModel": {"status": "open"}}}),
        json!({"version": "1.0", "updateComponents": {"surfaceId": "order", "components": [
            {"id": "root", "component": "Column", "children": ["avatar", "time", "mark", "content"]},
            {"id": "avatar", "component": "Text", "text": "a"},
            {"id": "time", "component": "Text", "text": "b"},
            {"id": "mark", "component": "Text", "text": "c"},
            {"id": "content", "component": "Text", "text": "d"},
        ]}}),
    ]
}

// ── Rule 1: the sender's a2ui, unchanged ────────────────────────────────────────────────────────────────────────────

#[test]
fn a_models_a2ui_is_not_renamed() {
    assert_eq!(Surface::a2ui(own()).messages("unused"), own());
}

dual!(a_models_a2ui_is_sent_and_stored_as_written);
async fn a_models_a2ui_is_sent_and_stored_as_written(pool: Db) {
    let salon = tenant(&pool).await;
    let messaging = configured(&pool, Broker::new(), salon);
    let (agent, ann) = pair();

    let sent = messaging
        .send(Surface::a2ui(own()), agent, ann)
        .await
        .unwrap();

    assert_eq!(sent.body, Value::Array(own()));
    assert_eq!(
        kept(&pool, salon, ann).await[0]["body"],
        Value::Array(own())
    );
}

dual!(a_built_surface_is_sent_with_nothing_around_it);
async fn a_built_surface_is_sent_with_nothing_around_it(pool: Db) {
    let messaging = configured(&pool, Broker::new(), tenant(&pool).await);
    let (agent, ann) = pair();
    let surface = Surface::new().text("Book?").button("Yes", "approve");

    let sent = messaging.send(surface.clone(), agent, ann).await.unwrap();

    let id = sent.body[0]["createSurface"]["surfaceId"].as_str().unwrap();
    assert_eq!(sent.body, Value::Array(surface.messages(id)));
}

#[test]
fn a_buttons_context_holds_only_what_the_button_names() {
    let messages = Surface::new()
        .input("Name", "name")
        .button("Go", "go")
        .filled(&json!({"service": "mens_haircut"}))
        .messages("s1");
    let components = messages[1]["updateComponents"]["components"]
        .as_array()
        .unwrap();
    let button = components
        .iter()
        .find(|component| component["component"] == "Button")
        .unwrap();

    let context = &button["action"]["event"]["context"];

    assert!(
        context.is_null() || *context == json!({}),
        "context: {context}"
    );
}

// ── Rule 2: avatar, time and read mark are fields of the message ────────────────────────────────────────────────────

dual!(a_message_carries_its_senders_avatar);
async fn a_message_carries_its_senders_avatar(pool: Db) {
    let salon = tenant(&pool).await;
    let (agent, ann) = pair();
    let with = |avatar: fn(Uuid) -> Avatar| {
        Messaging::new(pool.clone(), Broker::new(), salon).with_avatar(avatar)
    };

    let image = with(|sender| Avatar::Image(format!("https://img.example.com/{sender}.png")))
        .send(Surface::new().text("1"), agent, ann)
        .await
        .unwrap();
    let vector = with(|_| Avatar::Vector("M0 0h24v24z".into()))
        .send(Surface::new().text("2"), agent, ann)
        .await
        .unwrap();
    let text = with(|_| Avatar::Text("XS".into()))
        .send(Surface::new().text("3"), agent, ann)
        .await
        .unwrap();

    assert_eq!(
        image.avatar,
        Some(json!({"image": format!("https://img.example.com/{}.png", agent.id())}))
    );
    assert_eq!(vector.avatar, Some(json!({"vector": "M0 0h24v24z"})));
    assert_eq!(text.avatar, Some(json!({"text": "XS"})));
}

dual!(a_message_carries_its_time);
async fn a_message_carries_its_time(pool: Db) {
    let messaging = configured(&pool, Broker::new(), tenant(&pool).await);
    let (agent, ann) = pair();

    let sent = messaging
        .send(Surface::new().text("Hi"), agent, ann)
        .await
        .unwrap();

    let time = sent.time.expect("a time");
    assert!(
        time.len() == 5 && time.as_bytes()[2] == b':',
        "time: {time}"
    );
}

dual!(a_message_carries_the_sent_mark);
async fn a_message_carries_the_sent_mark(pool: Db) {
    let messaging = configured(&pool, Broker::new(), tenant(&pool).await);
    let (agent, ann) = pair();

    let sent = messaging
        .send(Surface::new().text("Hi"), agent, ann)
        .await
        .unwrap();

    assert_eq!(sent.mark.as_deref(), Some("✓"));
}

dual!(the_other_side_and_history_get_the_same_avatar_time_and_mark);
async fn the_other_side_and_history_get_the_same_avatar_time_and_mark(pool: Db) {
    let salon = tenant(&pool).await;
    let messaging = configured(&pool, Broker::new(), salon);
    let (agent, ann) = pair();
    let mut at_ann = messages(&messaging, ann);
    settle().await;

    let sent = messaging
        .send(Surface::new().text("Hi"), agent, ann)
        .await
        .unwrap();

    let heard = next(&mut at_ann).await;
    let history = kept(&pool, salon, ann).await;
    assert!(sent.time.is_some());
    let expected = (json!({"text": "XS"}), json!(sent.time), json!("✓"));
    assert_eq!(
        (json!(heard.avatar), json!(heard.time), json!(heard.mark)),
        expected
    );
    assert_eq!(
        (
            history[0]["avatar"].clone(),
            history[0]["time"].clone(),
            history[0]["mark"].clone()
        ),
        expected
    );
}

dual!(a_reply_carries_avatar_time_and_mark);
async fn a_reply_carries_avatar_time_and_mark(pool: Db) {
    let messaging = configured(&pool, Broker::new(), tenant(&pool).await);
    let (agent, ann) = pair();
    let question = messaging
        .send(Surface::new().text("Is 10:00 free?"), ann, agent)
        .await
        .unwrap();

    let answer = messaging
        .reply(Surface::new().text("Yes"), &question)
        .await
        .unwrap();

    assert_eq!(
        (answer.avatar, answer.time.is_some(), answer.mark.as_deref()),
        (Some(json!({"text": "XS"})), true, Some("✓"))
    );
}

fn welcome() -> Surface {
    Surface::new().text("Welcome")
}

dual!(the_greeting_carries_avatar_time_and_mark_when_shown_and_when_stored);
async fn the_greeting_carries_avatar_time_and_mark_when_shown_and_when_stored(pool: Db) {
    let salon = tenant(&pool).await;
    let messaging = configured(&pool, Broker::new(), salon).with_greeting(welcome);
    let (agent, ann) = pair();
    let mut at_agent = messages(&messaging, agent);
    let mut at_ann = messages(&messaging, ann);
    settle().await;

    messaging
        .send_event(Signal::Opened, ann, agent)
        .await
        .unwrap();
    let shown = next(&mut at_ann).await;
    messaging
        .send(Surface::new().text("Hello"), ann, agent)
        .await
        .unwrap();
    next(&mut at_agent).await;
    let history = kept(&pool, salon, ann).await;

    assert_eq!(
        (shown.avatar, shown.time.is_some(), shown.mark.as_deref()),
        (Some(json!({"text": "XS"})), true, Some("✓"))
    );
    assert_eq!(
        (
            history[0]["avatar"].clone(),
            history[0]["time"].is_string(),
            history[0]["mark"].clone()
        ),
        (json!({"text": "XS"}), true, json!("✓"))
    );
}

dual!(a_read_tells_the_sender_the_read_mark);
async fn a_read_tells_the_sender_the_read_mark(pool: Db) {
    let messaging = configured(&pool, Broker::new(), tenant(&pool).await);
    let (agent, ann) = pair();
    let mut at_agent = notices(&messaging, agent);
    settle().await;
    let sent = messaging
        .send(Surface::new().text("Book?"), agent, ann)
        .await
        .unwrap();

    messaging
        .send_event(Signal::Read(sent.id), ann, agent)
        .await
        .unwrap();

    let notice = next(&mut at_agent).await;
    assert_eq!(
        (notice.signal, notice.mark.as_deref()),
        (Signal::Read(sent.id), Some("✓✓"))
    );
}

dual!(a_read_turns_the_kept_mark_and_leaves_the_body);
async fn a_read_turns_the_kept_mark_and_leaves_the_body(pool: Db) {
    let salon = tenant(&pool).await;
    let messaging = configured(&pool, Broker::new(), salon);
    let (agent, ann) = pair();
    let sent = messaging
        .send(Surface::a2ui(own()), agent, ann)
        .await
        .unwrap();

    messaging
        .send_event(Signal::Read(sent.id), ann, agent)
        .await
        .unwrap();

    let history = kept(&pool, salon, ann).await;
    assert_eq!(
        (history[0]["mark"].clone(), history[0]["body"].clone()),
        (json!("✓✓"), Value::Array(own()))
    );
}

dual!(a_read_turns_only_what_the_other_side_sent_up_to_it);
async fn a_read_turns_only_what_the_other_side_sent_up_to_it(pool: Db) {
    let salon = tenant(&pool).await;
    let messaging = configured(&pool, Broker::new(), salon);
    let (agent, ann) = pair();
    let say = |text: &'static str, from, to| {
        let messaging = messaging.clone();
        async move {
            tokio::time::sleep(Duration::from_millis(2)).await;
            messaging
                .send(Surface::new().text(text), from, to)
                .await
                .unwrap()
        }
    };
    say("first", agent, ann).await;
    say("mine", ann, agent).await;
    let second = say("second", agent, ann).await;
    say("third", agent, ann).await;

    messaging
        .send_event(Signal::Read(second.id), ann, agent)
        .await
        .unwrap();

    let marked = kept(&pool, salon, ann)
        .await
        .into_iter()
        .map(|message| message["mark"].clone())
        .collect::<Vec<_>>();
    assert_eq!(marked, [json!("✓✓"), json!("✓"), json!("✓✓"), json!("✓")]);
}

// ── The browser's routes ────────────────────────────────────────────────────────────────────────────────────────────

fn app(pool: Db, broker: Broker, tenant: Uuid, client: Uuid) -> Router {
    let (api, _) =
        megh::messaging::router(1 << 20, "https://app.example.com/api/v1").split_for_parts();
    let grants = [
        format!("tenants:read:{tenant}"),
        "members:*".into(),
        "messages:*".into(),
        "events:*".into(),
    ]
    .map(Grant::new)
    .to_vec();
    let token = AccessToken {
        sub: client,
        iss: "megh".into(),
        aud: vec![tenant.to_string()],
        exp: u64::MAX,
        iat: 0,
        client_id: "megh".into(),
        scope: String::new(),
        roles: vec![],
    };
    Router::new()
        .nest("/api/v1", api.layer(from_fn(authorizer)))
        .layer(Extension(grants))
        .layer(Extension(token))
        .layer(Extension(broker))
        .with_state(AppContext { pool })
}

async fn post(app: &Router, uri: &str, body: Value) -> StatusCode {
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json");
    app.clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
        .status()
}

dual!(a_read_from_the_browser_tells_the_member_the_configured_read_mark);
async fn a_read_from_the_browser_tells_the_member_the_configured_read_mark(pool: Db) {
    let (broker, salon) = (Broker::new(), tenant(&pool).await);
    let messaging = configured(&pool, broker.clone(), salon);
    let (agent, ann) = pair();
    let mut at_agent = notices(&messaging, agent);
    settle().await;
    let sent = messaging
        .send(Surface::new().text("Book?"), agent, ann)
        .await
        .unwrap();
    let app = app(pool.clone(), broker, salon, ann.id());

    let status = post(
        &app,
        &format!("/api/v1/tenants/{salon}/members/{}/events", agent.id()),
        json!({"signal": {"read": sent.id}}),
    )
    .await;

    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(next(&mut at_agent).await.mark.as_deref(), Some("✓✓"));
}

dual!(what_the_browser_sends_beside_its_message_reaches_the_member_and_is_kept);
async fn what_the_browser_sends_beside_its_message_reaches_the_member_and_is_kept(pool: Db) {
    let (broker, salon) = (Broker::new(), tenant(&pool).await);
    let messaging = Messaging::new(pool.clone(), broker.clone(), salon);
    let (agent, ann) = pair();
    let mut at_agent = messages(&messaging, agent);
    settle().await;
    let app = app(pool.clone(), broker, salon, ann.id());
    let typed = json!([{"version": "1.0", "createSurface": {"surfaceId": "t1", "components": [{"id": "root", "component": "Text", "text": "Monday"}]}}]);
    let metadata = json!({"a2uiRendererDataModel": {"version": "1.0", "surfaces": {"s1": {"email": "ada@example.com"}}}});

    let status = post(
        &app,
        &format!("/api/v1/tenants/{salon}/members/{}/messages", agent.id()),
        json!({"body": typed, "metadata": metadata}),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(next(&mut at_agent).await.metadata, metadata);
    assert_eq!(kept(&pool, salon, ann).await[0]["metadata"], metadata);
}

// ── Rule 5: blocking ────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn only_a_surface_built_as_blocking_is_marked_blocking() {
    let plain = Surface::new().button("Yes", "approve");

    let blocking = plain.clone().blocking().messages("s1");

    assert_eq!(
        blocking[0]["createSurface"]["metadata"]["extensions"]["megh_blocking"],
        json!(true)
    );
    assert_eq!(
        plain.messages("s1")[0]["createSurface"]["metadata"]["extensions"]["megh_blocking"],
        Value::Null
    );
}
