//! Messaging over the broker, between a client and a member of one tenant: `send(card, from, to)`,
//! `send_event(signal, from, to)`, `on` and `on_event`, the one-time display configuration, and the browser's routes.

#[macro_use]
mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn;
use axum::{Extension, Router};
use megh::Db;
use megh::auth::AccessToken;
use megh::auth::rest::AppContext;
use megh::messaging::{
    Action, Avatar, History, Message, Messaging, Notice, Party, Reaction, ReadMark, Signal,
    Surface, TimeFormat,
};
use megh::{Broker, Grant, HistoryOptions, HistoryProvider, Topic, authorizer};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver as Receiver, unbounded_channel as channel};
use tower::ServiceExt;
use uuid::Uuid;

async fn tenant(pool: &Db, name: &str) -> Uuid {
    Db::query_scalar("INSERT INTO tenants (name) VALUES ($1) RETURNING id")
        .bind(name)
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

fn card(text: &str) -> Surface {
    Surface::new()
        .text(text)
        .row(|r| r.button("yes", "approve").button("no", "reject"))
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

async fn nothing<T: std::fmt::Debug>(rx: &mut Receiver<T>) {
    assert!(
        tokio::time::timeout(Duration::from_millis(300), rx.recv())
            .await
            .is_err()
    );
}

fn components(message: &Message) -> Vec<Value> {
    message.body[1]["updateComponents"]["components"]
        .as_array()
        .unwrap()
        .clone()
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(100)).await;
}

dual!(a_member_sends_a_card_to_a_client_and_the_client_hears_it);
async fn a_member_sends_a_card_to_a_client_and_the_client_hears_it(pool: Db) {
    let messaging = Messaging::new(pool.clone(), Broker::new(), tenant(&pool, "Salon").await);
    let (agent, ann) = (Party::Member(Uuid::now_v7()), Party::Client(Uuid::now_v7()));
    let mut heard = messages(&messaging, ann);
    settle().await;

    let sent = messaging
        .send(card("Do you want to book this appointment?"), agent, ann)
        .await
        .unwrap();

    let got = next(&mut heard).await;
    assert_eq!(got, sent);
    assert_eq!((got.from, got.to), (agent, ann));
    assert_eq!(got.body[0]["version"], "1.0");
    assert!(
        components(&got)
            .iter()
            .any(|c| c["text"] == "Do you want to book this appointment?")
    );
}

dual!(the_member_hears_what_its_clients_send_but_not_its_own);
async fn the_member_hears_what_its_clients_send_but_not_its_own(pool: Db) {
    let messaging = Messaging::new(pool.clone(), Broker::new(), tenant(&pool, "Salon").await);
    let (agent, ann, bob) = (
        Party::Member(Uuid::now_v7()),
        Party::Client(Uuid::now_v7()),
        Party::Client(Uuid::now_v7()),
    );
    let mut heard = messages(&messaging, agent);
    settle().await;

    messaging.send(card("hi"), agent, ann).await.unwrap();
    let from_ann = messaging
        .send(Surface::new().text("from ann"), ann, agent)
        .await
        .unwrap();
    let from_bob = messaging
        .send(Surface::new().text("from bob"), bob, agent)
        .await
        .unwrap();

    assert_eq!(next(&mut heard).await.id, from_ann.id);
    assert_eq!(next(&mut heard).await.id, from_bob.id);
    nothing(&mut heard).await;
}

dual!(messages_are_only_between_a_client_and_a_member);
async fn messages_are_only_between_a_client_and_a_member(pool: Db) {
    let messaging = Messaging::new(pool.clone(), Broker::new(), tenant(&pool, "Salon").await);
    let (a, b) = (Party::Member(Uuid::now_v7()), Party::Member(Uuid::now_v7()));
    assert!(messaging.send(card("x"), a, b).await.is_err());
    assert!(
        messaging
            .send(
                card("x"),
                Party::Client(Uuid::now_v7()),
                Party::Client(Uuid::now_v7())
            )
            .await
            .is_err()
    );
}

dual!(one_tenants_messages_do_not_reach_another);
async fn one_tenants_messages_do_not_reach_another(pool: Db) {
    let broker = Broker::new();
    let salon = Messaging::new(pool.clone(), broker.clone(), tenant(&pool, "Salon").await);
    let spa = Messaging::new(pool.clone(), broker, tenant(&pool, "Spa").await);
    let (agent, ann) = (Party::Member(Uuid::now_v7()), Party::Client(Uuid::now_v7()));
    let mut in_spa = messages(&spa, ann);
    settle().await;

    salon.send(card("hi"), agent, ann).await.unwrap();

    nothing(&mut in_spa).await;
}

dual!(typing_is_an_event_the_other_side_hears);
async fn typing_is_an_event_the_other_side_hears(pool: Db) {
    let messaging = Messaging::new(pool.clone(), Broker::new(), tenant(&pool, "Salon").await);
    let (agent, ann) = (Party::Member(Uuid::now_v7()), Party::Client(Uuid::now_v7()));
    let mut at_ann = notices(&messaging, ann);
    let mut at_agent = notices(&messaging, agent);
    settle().await;

    messaging
        .send_event(Signal::TypingOn, agent, ann)
        .await
        .unwrap();
    messaging
        .send_event(Signal::TypingOff, agent, ann)
        .await
        .unwrap();

    assert_eq!(
        next(&mut at_ann).await,
        Notice {
            from: agent,
            to: ann,
            signal: Signal::TypingOn,
            mark: None
        }
    );
    assert_eq!(next(&mut at_ann).await.signal, Signal::TypingOff);
    nothing(&mut at_agent).await;
}

dual!(avatar_timestamp_and_read_mark_are_set_once_and_go_on_every_message);
async fn avatar_timestamp_and_read_mark_are_set_once_and_go_on_every_message(pool: Db) {
    let messaging = Messaging::new(pool.clone(), Broker::new(), tenant(&pool, "Salon").await)
        .with_avatar(|sender| Avatar::Image(format!("https://img.example.com/{sender}.png")))
        .with_timestamp(TimeFormat("%H:%M"))
        .with_read_mark(marks());
    let (agent_id, ann) = (Uuid::now_v7(), Party::Client(Uuid::now_v7()));

    let sent = messaging
        .send(card("Book?"), Party::Member(agent_id), ann)
        .await
        .unwrap();

    assert_eq!(
        sent.avatar,
        Some(json!({"image": format!("https://img.example.com/{agent_id}.png")}))
    );
    let time = sent.time.clone().unwrap();
    assert!(time.len() == 5 && time.as_bytes()[2] == b':');
    assert_eq!(sent.mark.as_deref(), Some("✓"));
    assert!(!components(&sent).iter().any(|c| c["component"] == "Image"
        || c["component"] == "Icon"
        || c["variant"] == "caption"));
}

dual!(without_configuration_a_message_is_the_surface_alone);
async fn without_configuration_a_message_is_the_surface_alone(pool: Db) {
    let messaging = Messaging::new(pool.clone(), Broker::new(), tenant(&pool, "Salon").await);
    let sent = messaging
        .send(
            Surface::new().text("Hi"),
            Party::Member(Uuid::now_v7()),
            Party::Client(Uuid::now_v7()),
        )
        .await
        .unwrap();
    let all = components(&sent);
    assert_eq!(
        all.iter()
            .map(|c| c["component"].clone())
            .collect::<Vec<_>>(),
        [json!("Column"), json!("Text")]
    );
}

dual!(reading_turns_the_mark_to_read_for_the_sender_and_in_history);
async fn reading_turns_the_mark_to_read_for_the_sender_and_in_history(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let messaging = Messaging::new(pool.clone(), Broker::new(), salon).with_read_mark(marks());
    let (agent, ann) = (Party::Member(Uuid::now_v7()), Party::Client(Uuid::now_v7()));
    let mut at_agent = notices(&messaging, agent);
    settle().await;
    let sent = messaging.send(card("Book?"), agent, ann).await.unwrap();

    messaging
        .send_event(Signal::Read(sent.id), ann, agent)
        .await
        .unwrap();

    let notice = next(&mut at_agent).await;
    assert_eq!(notice.signal, Signal::Read(sent.id));
    assert_eq!(notice.mark.as_deref(), Some("✓✓"));
    let topic = Topic::new(format!("tenants/{salon}/clients/{}/members/*", ann.id()));
    let kept = History::new(pool)
        .fetch_history(
            &topic,
            &HistoryOptions {
                since: None,
                limit: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(kept[0].data["mark"], "✓✓");
}

dual!(a_reconnecting_browser_catches_up_from_the_database);
async fn a_reconnecting_browser_catches_up_from_the_database(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let messaging = Messaging::new(pool.clone(), Broker::new(), salon);
    let (agent_id, ann_id) = (Uuid::now_v7(), Uuid::now_v7());
    let (agent, ann) = (Party::Member(agent_id), Party::Client(ann_id));
    let first = messaging.send(card("one"), agent, ann).await.unwrap();
    let second = messaging.send(card("two"), agent, ann).await.unwrap();
    messaging
        .send(card("to bob"), agent, Party::Client(Uuid::now_v7()))
        .await
        .unwrap();
    let history = History::new(pool.clone());
    let pair = Topic::new(format!(
        "tenants/{salon}/clients/{ann_id}/members/{agent_id}"
    ));

    let missed = history
        .fetch_history_since_id(&pair, &first.id.to_string(), None)
        .await
        .unwrap();

    assert_eq!(
        missed.iter().map(|e| e.id.clone()).collect::<Vec<_>>(),
        [second.id.to_string()]
    );
    assert_eq!(missed[0].topic, pair);
    assert_eq!(missed[0].data["kind"], "message");
    let all = history
        .fetch_history(
            &pair,
            &HistoryOptions {
                since: None,
                limit: Some(50),
            },
        )
        .await
        .unwrap();
    assert_eq!(all.len(), 2);
    let everyone = Topic::new(format!("tenants/{salon}/clients/*/members/{agent_id}"));
    assert_eq!(
        history
            .fetch_history(
                &everyone,
                &HistoryOptions {
                    since: None,
                    limit: None
                }
            )
            .await
            .unwrap()
            .len(),
        3
    );
}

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

dual!(the_browser_sends_answers_and_events_to_its_member);
async fn the_browser_sends_answers_and_events_to_its_member(pool: Db) {
    let (broker, salon, agent_id, ann_id) = (
        Broker::new(),
        tenant(&pool, "Salon").await,
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let messaging = Messaging::new(pool.clone(), broker.clone(), salon);
    let (mut heard, mut noticed) = (
        messages(&messaging, Party::Member(agent_id)),
        notices(&messaging, Party::Member(agent_id)),
    );
    settle().await;
    let app = app(pool.clone(), broker, salon, ann_id);
    let answer = json!({"name": "approve", "surfaceId": "s1", "sourceComponentId": "c1", "timestamp": "2026-11-15T10:00:00Z", "context": {}});

    let sent = post(
        &app,
        &format!("/api/v1/tenants/{salon}/members/{agent_id}/messages"),
        json!({"body": answer}),
    )
    .await;
    let signalled = post(
        &app,
        &format!("/api/v1/tenants/{salon}/members/{agent_id}/events"),
        json!({"signal": "typing_on"}),
    )
    .await;

    assert_eq!((sent, signalled), (StatusCode::OK, StatusCode::NO_CONTENT));
    let message = next(&mut heard).await;
    assert_eq!(
        (message.from, message.body.clone()),
        (Party::Client(ann_id), answer)
    );
    assert_eq!(next(&mut noticed).await.signal, Signal::TypingOn);
}

dual!(filled_data_is_the_data_model_the_read_mark_is_on_the_message_and_labels_show_in_the_surface);
async fn filled_data_is_the_data_model_the_read_mark_is_on_the_message_and_labels_show_in_the_surface(
    pool: Db,
) {
    let messaging = Messaging::new(pool.clone(), Broker::new(), tenant(&pool, "Salon").await)
        .with_read_mark(marks());
    let form = Surface::new()
        .text("Your email?")
        .filled(&json!({"email": "ada@example.com"}))
        .labels(&["intake"]);

    let sent = messaging
        .send(
            form,
            Party::Member(Uuid::now_v7()),
            Party::Client(Uuid::now_v7()),
        )
        .await
        .unwrap();

    assert_eq!(
        sent.body[0]["createSurface"]["dataModel"],
        json!({"email": "ada@example.com"})
    );
    assert_eq!(sent.mark.as_deref(), Some("✓"));
    assert!(components(&sent).iter().any(|c| c["text"] == "intake"));
}

// ── Stock and custom events ─────────────────────────────────────────────────────────────────────────────────────────
//
// megh's stock signals are opened, typing, thinking, read, reaction and moved; any other event is the app's own,
// `Custom(Value)`, in either direction.

dual!(the_stock_and_custom_events_reach_the_other_side);
async fn the_stock_and_custom_events_reach_the_other_side(pool: Db) {
    let messaging = Messaging::new(pool.clone(), Broker::new(), tenant(&pool, "Salon").await);
    let (agent, ann) = (Party::Member(Uuid::now_v7()), Party::Client(Uuid::now_v7()));
    let (mut at_agent, mut at_ann) = (notices(&messaging, agent), notices(&messaging, ann));
    settle().await;
    let preferences = json!({"name": "preferences", "payload": {"language": "en"}});

    messaging
        .send_event(Signal::Opened, ann, agent)
        .await
        .unwrap();
    messaging
        .send_event(Signal::Custom(preferences.clone()), ann, agent)
        .await
        .unwrap();
    messaging
        .send_event(Signal::ThinkingOn, agent, ann)
        .await
        .unwrap();
    messaging
        .send_event(Signal::ThinkingOff, agent, ann)
        .await
        .unwrap();
    messaging
        .send_event(Signal::Custom(json!({"name": "full_screen"})), agent, ann)
        .await
        .unwrap();

    assert_eq!(
        (
            next(&mut at_agent).await.signal,
            next(&mut at_agent).await.signal
        ),
        (Signal::Opened, Signal::Custom(preferences))
    );
    let told = [
        next(&mut at_ann).await.signal,
        next(&mut at_ann).await.signal,
        next(&mut at_ann).await.signal,
    ];
    assert_eq!(
        told,
        [
            Signal::ThinkingOn,
            Signal::ThinkingOff,
            Signal::Custom(json!({"name": "full_screen"}))
        ]
    );
}

dual!(the_new_signals_are_snake_case_on_the_wire);
async fn the_new_signals_are_snake_case_on_the_wire(_pool: Db) {
    let message = Uuid::now_v7();
    let wire = [
        Signal::Opened,
        Signal::ThinkingOn,
        Signal::Reacted {
            message,
            emoji: "👍".into(),
        },
        Signal::Custom(json!({"name": "hidden"})),
    ]
    .map(|signal| serde_json::to_value(signal).unwrap());
    assert_eq!(
        wire,
        [
            json!("opened"),
            json!("thinking_on"),
            json!({"reacted": {"message": message, "emoji": "👍"}}),
            json!({"custom": {"name": "hidden"}})
        ]
    );
}

// ── Reactions ───────────────────────────────────────────────────────────────────────────────────────────────────────
//
// A reaction is kept on the message, one per side (a new one replaces it), and shows in history.

dual!(a_reaction_reaches_the_other_side_and_is_kept_on_the_message);
async fn a_reaction_reaches_the_other_side_and_is_kept_on_the_message(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let messaging = Messaging::new(pool.clone(), Broker::new(), salon);
    let (agent, ann) = (Party::Member(Uuid::now_v7()), Party::Client(Uuid::now_v7()));
    let mut at_ann = notices(&messaging, ann);
    settle().await;
    let thanks = messaging
        .send(Surface::new().text("Thanks!"), ann, agent)
        .await
        .unwrap();

    messaging
        .send_event(
            Signal::Reacted {
                message: thanks.id,
                emoji: "👍".into(),
            },
            agent,
            ann,
        )
        .await
        .unwrap();
    messaging
        .send_event(
            Signal::Reacted {
                message: thanks.id,
                emoji: "❤️".into(),
            },
            agent,
            ann,
        )
        .await
        .unwrap();
    messaging
        .send_event(
            Signal::Reacted {
                message: thanks.id,
                emoji: "😀".into(),
            },
            ann,
            agent,
        )
        .await
        .unwrap();

    assert_eq!(
        next(&mut at_ann).await.signal,
        Signal::Reacted {
            message: thanks.id,
            emoji: "👍".into()
        }
    );
    let topic = Topic::new(format!(
        "tenants/{salon}/clients/{}/members/*",
        match ann {
            Party::Client(id) | Party::Member(id) => id,
        }
    ));
    let kept = History::new(pool)
        .fetch_history(
            &topic,
            &HistoryOptions {
                since: None,
                limit: None,
            },
        )
        .await
        .unwrap();
    let message: Message = serde_json::from_value(kept[0].data.clone()).unwrap();
    assert_eq!(
        message.reactions,
        [
            Reaction {
                from: agent,
                emoji: "❤️".into()
            },
            Reaction {
                from: ann,
                emoji: "😀".into()
            }
        ]
    );
}

// ── What the client said ────────────────────────────────────────────────────────────────────────────────────────────
//
// `Message::action`: the body is a2ui's `action`; `Message::text`: the body is a surface of one `Text`.

fn said(body: Value) -> Message {
    Message {
        id: Uuid::now_v7(),
        from: Party::Client(Uuid::now_v7()),
        to: Party::Member(Uuid::now_v7()),
        body,
        reply_to: None,
        reactions: Vec::new(),
        avatar: None,
        time: None,
        mark: None,
        metadata: Value::Null,
        created_at: chrono::Utc::now(),
    }
}

dual!(a_press_is_read_as_an_action);
async fn a_press_is_read_as_an_action(_pool: Db) {
    let press = json!({"version": "1.0", "action": {"name": "service", "surfaceId": "s1", "sourceComponentId": "c2", "timestamp": "2026-11-29T10:15:30.000Z", "context": {"service": "mens_haircut"}, "userMessage": "Men's Haircut"}});
    let message = said(press);
    assert_eq!(
        message.action(),
        Some(Action {
            name: "service".into(),
            surface_id: "s1".into(),
            context: json!({"service": "mens_haircut"})
        })
    );
    assert_eq!(message.text(), None);
}

dual!(typed_text_is_read_as_text);
async fn typed_text_is_read_as_text(_pool: Db) {
    let typed = json!([{"version": "1.0", "createSurface": {"surfaceId": "t1", "catalogId": "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
        "components": [{"id": "root", "component": "Text", "text": "Do you sell shampoo?"}]}}]);
    let message = said(typed);
    assert_eq!(message.text(), Some("Do you sell shampoo?".to_string()));
    assert_eq!(message.action(), None);
    assert_eq!(said(json!(card("hi").messages("s1"))).text(), None);
}

// ── The greeting ────────────────────────────────────────────────────────────────────────────────────────────────────
//
// `with_greeting`: a member that listens with `on` answers `opened` from a client with no history by sending the
// greeting, not stored. When the client first answers, the greeting is stored before the answer.

fn welcome() -> Surface {
    Surface::new().title("Welcome to XYZ Salon")
}

async fn stored(pool: &Db, client: Uuid) -> i64 {
    Db::query_scalar("SELECT count(*) FROM messages WHERE client_id = $1")
        .bind(client)
        .fetch_one(pool)
        .await
        .unwrap()
}

dual!(a_client_with_no_history_is_greeted_and_nothing_is_stored);
async fn a_client_with_no_history_is_greeted_and_nothing_is_stored(pool: Db) {
    let messaging = Messaging::new(pool.clone(), Broker::new(), tenant(&pool, "Salon").await)
        .with_greeting(welcome);
    let (agent, ann_id) = (Uuid::now_v7(), Uuid::now_v7());
    let _heard = messages(&messaging, Party::Member(agent));
    let mut at_ann = messages(&messaging, Party::Client(ann_id));
    settle().await;

    messaging
        .send_event(Signal::Opened, Party::Client(ann_id), Party::Member(agent))
        .await
        .unwrap();

    let greeting = next(&mut at_ann).await;
    assert_eq!(greeting.from, Party::Member(agent));
    assert!(
        components(&greeting)
            .iter()
            .any(|c| c["text"] == "**Welcome to XYZ Salon**")
    );
    assert_eq!(stored(&pool, ann_id).await, 0);
}

dual!(a_client_with_history_is_not_greeted_again);
async fn a_client_with_history_is_not_greeted_again(pool: Db) {
    let messaging = Messaging::new(pool.clone(), Broker::new(), tenant(&pool, "Salon").await)
        .with_greeting(welcome);
    let (agent, ann) = (Party::Member(Uuid::now_v7()), Party::Client(Uuid::now_v7()));
    let _heard = messages(&messaging, agent);
    messaging
        .send(Surface::new().text("Booked."), agent, ann)
        .await
        .unwrap();
    let mut at_ann = messages(&messaging, ann);
    settle().await;

    messaging
        .send_event(Signal::Opened, ann, agent)
        .await
        .unwrap();

    nothing(&mut at_ann).await;
}

dual!(the_first_answer_stores_the_greeting_before_it);
async fn the_first_answer_stores_the_greeting_before_it(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let messaging = Messaging::new(pool.clone(), Broker::new(), salon).with_greeting(welcome);
    let (agent, ann_id) = (Uuid::now_v7(), Uuid::now_v7());
    let mut heard = messages(&messaging, Party::Member(agent));
    settle().await;

    messaging
        .send(
            Surface::new().text("A haircut please"),
            Party::Client(ann_id),
            Party::Member(agent),
        )
        .await
        .unwrap();
    next(&mut heard).await;

    let topic = Topic::new(format!("tenants/{salon}/clients/{ann_id}/members/{agent}"));
    let kept = History::new(pool)
        .fetch_history(
            &topic,
            &HistoryOptions {
                since: None,
                limit: None,
            },
        )
        .await
        .unwrap();
    let kept = kept
        .into_iter()
        .map(|event| serde_json::from_value::<Message>(event.data).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        kept.iter().map(|m| m.from).collect::<Vec<_>>(),
        [Party::Member(agent), Party::Client(ann_id)]
    );
    assert!(
        components(&kept[0])
            .iter()
            .any(|c| c["text"] == "**Welcome to XYZ Salon**")
    );
}

// ── The greeting's id (#392) ──
//
// The greeting a client is shown and the one stored are one message: a UUID v7 with the time of the client's id, its own
// for each client and member. A `reply_to` of it is kept while the pair has no member message; any other id not of the
// pair is 404. The greeting is stored when the pair has no message older than the answer.

/// Says `ann` opened her chat with `member` and answers the greeting she is shown.
async fn greeted(
    messaging: &Messaging,
    at_ann: &mut Receiver<Message>,
    ann: Uuid,
    member: Uuid,
) -> Message {
    messaging
        .send_event(Signal::Opened, Party::Client(ann), Party::Member(member))
        .await
        .unwrap();
    next(at_ann).await
}

/// The stored messages of the pair, as history shows them.
async fn history(pool: &Db, tenant: Uuid, client: Uuid, member: Uuid) -> Vec<Message> {
    let topic = Topic::new(format!(
        "tenants/{tenant}/clients/{client}/members/{member}"
    ));
    let options = HistoryOptions {
        since: None,
        limit: None,
    };
    History::new(pool.clone())
        .fetch_history(&topic, &options)
        .await
        .unwrap()
        .into_iter()
        .map(|event| serde_json::from_value(event.data).unwrap())
        .collect()
}

fn typed(text: &str) -> Value {
    json!([{"version": "1.0", "createSurface": {"surfaceId": "t1", "components": [{"id": "root", "component": "Text", "text": text}]}}])
}

dual!(the_greeting_shown_and_the_greeting_stored_are_one_message);
async fn the_greeting_shown_and_the_greeting_stored_are_one_message(pool: Db) {
    let (broker, salon) = (Broker::new(), tenant(&pool, "Salon").await);
    let greeter = Messaging::new(pool.clone(), broker.clone(), salon).with_greeting(welcome);
    let listener = Messaging::new(pool.clone(), broker, salon);
    let (agent, ann) = (Uuid::now_v7(), Uuid::now_v7());
    let mut heard = messages(&greeter, Party::Member(agent));
    let mut at_ann = messages(&listener, Party::Client(ann));
    settle().await;
    let shown = greeted(&greeter, &mut at_ann, ann, agent).await;

    greeter
        .send(
            Surface::new().text("Hello"),
            Party::Client(ann),
            Party::Member(agent),
        )
        .await
        .unwrap();
    next(&mut heard).await;

    let kept = history(&pool, salon, ann, agent).await;
    assert_eq!(kept[0].from, Party::Member(agent));
    assert_eq!(kept[0].id, shown.id);
}

dual!(the_greetings_id_is_a_uuid_v7_with_the_time_of_the_clients_id);
async fn the_greetings_id_is_a_uuid_v7_with_the_time_of_the_clients_id(pool: Db) {
    let (broker, salon) = (Broker::new(), tenant(&pool, "Salon").await);
    let greeter = Messaging::new(pool.clone(), broker.clone(), salon).with_greeting(welcome);
    let listener = Messaging::new(pool.clone(), broker, salon);
    let (agent, ann) = (Uuid::now_v7(), Uuid::now_v7());
    let _heard = messages(&greeter, Party::Member(agent));
    let mut at_ann = messages(&listener, Party::Client(ann));
    settle().await;

    let shown = greeted(&greeter, &mut at_ann, ann, agent).await;

    assert_eq!(shown.id.get_version_num(), 7);
    assert_eq!(
        shown.id.get_timestamp().map(|time| time.to_unix()),
        ann.get_timestamp().map(|time| time.to_unix())
    );
}

dual!(a_client_greeted_again_by_a_member_is_shown_the_same_message);
async fn a_client_greeted_again_by_a_member_is_shown_the_same_message(pool: Db) {
    let (broker, salon) = (Broker::new(), tenant(&pool, "Salon").await);
    let greeter = Messaging::new(pool.clone(), broker.clone(), salon).with_greeting(welcome);
    let listener = Messaging::new(pool.clone(), broker, salon);
    let (agent, other, ann) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let _heard = messages(&greeter, Party::Member(agent));
    let _heard_by_other = messages(&greeter, Party::Member(other));
    let mut at_ann = messages(&listener, Party::Client(ann));
    settle().await;

    let first = greeted(&greeter, &mut at_ann, ann, agent).await;
    let again = greeted(&greeter, &mut at_ann, ann, agent).await;
    let elsewhere = greeted(&greeter, &mut at_ann, ann, other).await;

    assert_eq!(again.id, first.id);
    assert_ne!(elsewhere.id, first.id);
}

dual!(the_first_message_can_reply_to_the_greeting_shown);
async fn the_first_message_can_reply_to_the_greeting_shown(pool: Db) {
    let (broker, salon) = (Broker::new(), tenant(&pool, "Salon").await);
    let greeter = Messaging::new(pool.clone(), broker.clone(), salon).with_greeting(welcome);
    let listener = Messaging::new(pool.clone(), broker.clone(), salon);
    let (agent, other, ann) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let mut heard = messages(&greeter, Party::Member(agent));
    let mut at_ann = messages(&listener, Party::Client(ann));
    settle().await;
    let shown = greeted(&greeter, &mut at_ann, ann, agent).await;
    let app = app(pool.clone(), broker, salon, ann);
    let uri = format!("/api/v1/tenants/{salon}/members/{agent}/messages");

    let unknown = post(
        &app,
        &uri,
        json!({"body": typed("Hi"), "reply_to": Uuid::now_v7()}),
    )
    .await;
    let another_pairs = post(
        &app,
        &format!("/api/v1/tenants/{salon}/members/{other}/messages"),
        json!({"body": typed("Hi"), "reply_to": shown.id}),
    )
    .await;
    let replied = post(
        &app,
        &uri,
        json!({"body": typed("Hi"), "reply_to": shown.id}),
    )
    .await;

    assert_eq!(
        (unknown, another_pairs, replied),
        (StatusCode::NOT_FOUND, StatusCode::NOT_FOUND, StatusCode::OK)
    );
    next(&mut heard).await;
    let kept = history(&pool, salon, ann, agent)
        .await
        .into_iter()
        .map(|message| (message.id == shown.id, message.reply_to))
        .collect::<Vec<_>>();
    assert_eq!(kept, [(true, None), (false, Some(shown.id))]);
}

dual!(a_later_message_can_reply_to_the_greeting_shown);
async fn a_later_message_can_reply_to_the_greeting_shown(pool: Db) {
    let (broker, salon) = (Broker::new(), tenant(&pool, "Salon").await);
    let greeter = Messaging::new(pool.clone(), broker.clone(), salon).with_greeting(welcome);
    let listener = Messaging::new(pool.clone(), broker.clone(), salon);
    let (agent, ann) = (Uuid::now_v7(), Uuid::now_v7());
    let mut heard = messages(&greeter, Party::Member(agent));
    let mut at_ann = messages(&listener, Party::Client(ann));
    settle().await;
    let shown = greeted(&greeter, &mut at_ann, ann, agent).await;
    let app = app(pool.clone(), broker, salon, ann);
    let uri = format!("/api/v1/tenants/{salon}/members/{agent}/messages");
    assert_eq!(
        post(&app, &uri, json!({"body": typed("Hello")})).await,
        StatusCode::OK
    );
    next(&mut heard).await;

    let replied = post(
        &app,
        &uri,
        json!({"body": typed("Monday"), "reply_to": shown.id}),
    )
    .await;

    assert_eq!(replied, StatusCode::OK);
    next(&mut heard).await;
    let kept = history(&pool, salon, ann, agent).await;
    assert_eq!(kept.len(), 3);
    assert_eq!((kept[0].id, kept[2].reply_to), (shown.id, Some(shown.id)));
}

dual!(the_greeting_can_be_replied_to_only_while_the_pair_has_no_member_message);
async fn the_greeting_can_be_replied_to_only_while_the_pair_has_no_member_message(pool: Db) {
    let (broker, salon) = (Broker::new(), tenant(&pool, "Salon").await);
    let greeter = Messaging::new(pool.clone(), broker.clone(), salon).with_greeting(welcome);
    let listener = Messaging::new(pool.clone(), broker, salon);
    let (agent, ann) = (Uuid::now_v7(), Uuid::now_v7());
    let _heard = messages(&greeter, Party::Member(agent));
    let mut at_ann = messages(&listener, Party::Client(ann));
    settle().await;
    let shown = greeted(&greeter, &mut at_ann, ann, agent).await;
    // nothing hears this broker, so the greeting is never stored
    let quiet = Broker::new();
    let app = app(pool.clone(), quiet.clone(), salon, ann);
    let uri = format!("/api/v1/tenants/{salon}/members/{agent}/messages");
    let reply = json!({"body": typed("Monday"), "reply_to": shown.id});
    assert_eq!(
        post(&app, &uri, json!({"body": typed("Hello")})).await,
        StatusCode::OK
    );

    let before = post(&app, &uri, reply.clone()).await;
    Messaging::new(pool.clone(), quiet, salon)
        .send(
            Surface::new().text("Which day?"),
            Party::Member(agent),
            Party::Client(ann),
        )
        .await
        .unwrap();
    let after = post(&app, &uri, reply).await;

    assert_eq!((before, after), (StatusCode::OK, StatusCode::NOT_FOUND));
}

dual!(two_first_messages_sent_at_once_store_one_greeting);
async fn two_first_messages_sent_at_once_store_one_greeting(pool: Db) {
    let (broker, salon) = (Broker::new(), tenant(&pool, "Salon").await);
    let greeter = Messaging::new(pool.clone(), broker.clone(), salon).with_greeting(welcome);
    let (agent, ann) = (Uuid::now_v7(), Uuid::now_v7());
    let mut heard = messages(&greeter, Party::Member(agent));
    settle().await;
    // both are stored before the member hears either, as when they are sent at once
    let unheard = Messaging::new(pool.clone(), Broker::new(), salon);
    for text in ["Hello", "Anyone there?"] {
        unheard
            .send(
                Surface::new().text(text),
                Party::Client(ann),
                Party::Member(agent),
            )
            .await
            .unwrap();
    }
    let topic = Topic::new(format!("tenants/{salon}/clients/{ann}/members/{agent}"));
    let options = HistoryOptions {
        since: None,
        limit: None,
    };
    let both = History::new(pool.clone())
        .fetch_history(&topic, &options)
        .await
        .unwrap();

    for event in both {
        broker.publish(event).await;
    }
    next(&mut heard).await;
    next(&mut heard).await;

    let senders = history(&pool, salon, ann, agent)
        .await
        .into_iter()
        .map(|message| message.from)
        .collect::<Vec<_>>();
    assert_eq!(
        senders,
        [Party::Member(agent), Party::Client(ann), Party::Client(ann)]
    );
}

// ── A ready-made a2ui surface ───────────────────────────────────────────────────────────────────────────────────────

dual!(a_ready_made_surface_is_sent_as_it_is_with_avatar_and_mark_on_the_message);
async fn a_ready_made_surface_is_sent_as_it_is_with_avatar_and_mark_on_the_message(pool: Db) {
    let messaging = Messaging::new(pool.clone(), Broker::new(), tenant(&pool, "Salon").await)
        .with_avatar(|_| Avatar::Text("XS".into()))
        .with_read_mark(marks());
    let ready = vec![
        json!({"version": "1.0", "createSurface": {"surfaceId": "order", "dataModel": {"status": "open"},
            "components": [{"id": "root", "component": "Text", "text": "Order 1042"}]}}),
    ];

    let sent = messaging
        .send(
            Surface::a2ui(ready.clone()),
            Party::Member(Uuid::now_v7()),
            Party::Client(Uuid::now_v7()),
        )
        .await
        .unwrap();

    assert_eq!(sent.body, Value::Array(ready));
    assert_eq!(
        (sent.avatar, sent.mark.as_deref()),
        (Some(json!({"text": "XS"})), Some("✓"))
    );
}

// ── Reply-to ────────────────────────────────────────────────────────────────────────────────────────────────────────
//
// A reply is a message with `reply_to`, the id of the message of the same pair it answers. `reply(surface, &message)`
// sends from that message's recipient to its sender. The browser's route keeps `reply_to` and refuses one of another
// pair (404).

dual!(a_reply_answers_a_message_from_its_recipient_to_its_sender);
async fn a_reply_answers_a_message_from_its_recipient_to_its_sender(pool: Db) {
    let salon = tenant(&pool, "Salon").await;
    let messaging = Messaging::new(pool.clone(), Broker::new(), salon);
    let (agent, ann) = (Party::Member(Uuid::now_v7()), Party::Client(Uuid::now_v7()));
    let mut at_ann = messages(&messaging, ann);
    settle().await;
    let question = messaging
        .send(Surface::new().text("Is 10:00 free?"), ann, agent)
        .await
        .unwrap();

    let answer = messaging
        .reply(Surface::new().text("Yes, 10:00 is free."), &question)
        .await
        .unwrap();

    assert_eq!(question.reply_to, None);
    assert_eq!(
        (answer.from, answer.to, answer.reply_to),
        (agent, ann, Some(question.id))
    );
    assert_eq!(next(&mut at_ann).await.reply_to, Some(question.id));
    let topic = Topic::new(format!("tenants/{salon}/clients/{}/members/*", ann.id()));
    let kept = History::new(pool)
        .fetch_history(
            &topic,
            &HistoryOptions {
                since: None,
                limit: None,
            },
        )
        .await
        .unwrap();
    let kept = kept
        .into_iter()
        .map(|event| {
            serde_json::from_value::<Message>(event.data)
                .unwrap()
                .reply_to
        })
        .collect::<Vec<_>>();
    assert_eq!(kept, [None, Some(question.id)]);
}

dual!(the_browser_replies_to_a_message_of_its_own_conversation_only);
async fn the_browser_replies_to_a_message_of_its_own_conversation_only(pool: Db) {
    let (broker, salon, agent_id, ann_id) = (
        Broker::new(),
        tenant(&pool, "Salon").await,
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let messaging = Messaging::new(pool.clone(), broker.clone(), salon);
    let mut heard = messages(&messaging, Party::Member(agent_id));
    settle().await;
    let asked = messaging
        .send(
            Surface::new().text("Which day?"),
            Party::Member(agent_id),
            Party::Client(ann_id),
        )
        .await
        .unwrap();
    let elsewhere = messaging
        .send(
            Surface::new().text("Hi Bob"),
            Party::Member(agent_id),
            Party::Client(Uuid::now_v7()),
        )
        .await
        .unwrap();
    let app = app(pool.clone(), broker, salon, ann_id);
    let uri = format!("/api/v1/tenants/{salon}/members/{agent_id}/messages");
    let typed = json!([{"version": "1.0", "createSurface": {"surfaceId": "t1", "components": [{"id": "root", "component": "Text", "text": "Monday"}]}}]);

    let replied = post(&app, &uri, json!({"body": typed, "reply_to": asked.id})).await;
    let refused = post(&app, &uri, json!({"body": typed, "reply_to": elsewhere.id})).await;

    assert_eq!((replied, refused), (StatusCode::OK, StatusCode::NOT_FOUND));
    assert_eq!(next(&mut heard).await.reply_to, Some(asked.id));
    nothing(&mut heard).await;
}
