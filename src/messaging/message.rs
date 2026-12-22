//! Messaging between a client and a member of one tenant: a message is stored, then published on the pair's topic;
//! `on` and `on_event` listen on the broker; `History` lets a reconnecting browser catch up from the database.

use crate::Db;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use futures_util::future::{OptionFuture, ready};
use futures_util::stream::BoxStream;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::types::Json as Column;
use tokio_stream::wrappers::ReceiverStream;
use tower_sessions::Session;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;
use validator::Validate;

use super::surface::Surface;
use crate::auth::AccessToken;
use crate::auth::rest::{ApiError, AppContext, Input};
use crate::event::{
    Broker, Event, HistoryError, HistoryFuture, HistoryOptions, HistoryProvider, Topic,
};

/// Who talks: a member of the tenant (staff, a provider, an agent) or a client (a guest, a prospect, a client).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Party {
    Member(Uuid),
    Client(Uuid),
}

impl Party {
    pub fn id(self) -> Uuid {
        match self {
            Self::Member(id) | Self::Client(id) => id,
        }
    }
}

/// What is said without a message. megh's own: the chat opened, typing, thinking, that messages up to one were read, a
/// reaction to a message, and that a guest is now this client; any other is the app's, `Custom`, with its payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    Opened,
    TypingOn,
    TypingOff,
    ThinkingOn,
    ThinkingOff,
    Read(Uuid),
    Reacted { message: Uuid, emoji: String },
    Moved(Uuid),
    Custom(Value),
}

/// One side's emoji on a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Reaction {
    pub from: Party,
    pub emoji: String,
}

/// A press the renderer sent back: a2ui's `action`, with what was filled and chosen in its context.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Action {
    pub name: String,
    pub surface_id: String,
    pub context: Value,
}

/// What stands for a sender beside their messages.
pub enum Avatar {
    Image(String),
    Vector(String),
    Text(String),
}

/// A `chrono` format for the time shown under a message.
#[derive(Debug, Clone, Copy)]
pub struct TimeFormat(pub &'static str);

/// The emoji of a message that is sent and of one that is read.
#[derive(Debug, Clone)]
pub struct ReadMark {
    pub sent: String,
    pub read: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Message {
    pub id: Uuid,
    pub from: Party,
    pub to: Party,
    /// a2ui 1.0 messages, or the action a renderer sent back.
    #[schema(value_type = Object)]
    pub body: Value,
    /// The message of the same pair this one answers.
    #[serde(default)]
    pub reply_to: Option<Uuid>,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    /// The sender's avatar, drawn beside the message.
    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    pub avatar: Option<Value>,
    /// The time shown with the message.
    #[serde(default)]
    pub time: Option<String>,
    /// The emoji of the message's read state.
    #[serde(default)]
    pub mark: Option<String>,
    /// What the sender's renderer sent beside the body, such as a2ui's data model; megh does not read it.
    #[serde(default)]
    #[schema(value_type = Object)]
    pub metadata: Value,
    pub created_at: DateTime<Utc>,
}

impl Message {
    /// The press, when the body is a2ui's `action`.
    pub fn action(&self) -> Option<Action> {
        serde_json::from_value(self.body.get("action")?.clone()).ok()
    }

    /// The text typed, when the body is a surface of one `Text`.
    pub fn text(&self) -> Option<String> {
        let parts = ["/createSurface/components", "/updateComponents/components"];
        let components = self
            .body
            .as_array()?
            .iter()
            .flat_map(|message| {
                parts
                    .iter()
                    .filter_map(|path| message.pointer(path)?.as_array())
                    .flatten()
            })
            .collect::<Vec<_>>();
        match components[..] {
            [only] if only["component"] == "Text" => only["text"].as_str().map(str::to_string),
            _ => None,
        }
    }
}

/// An event between the two sides; a read carries the emoji of what was read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    pub from: Party,
    pub to: Party,
    pub signal: Signal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
}

/// What travels on a pair's topic.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Delivery {
    Message(Box<Message>),
    Event(Notice),
}

impl Delivery {
    fn from(&self) -> Party {
        match self {
            Self::Message(message) => message.from,
            Self::Event(notice) => notice.from,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MessagingError {
    #[error("messages go between a client and a member")]
    NotAPair,
    #[error("no such file or message")]
    NotFound,
    #[error(transparent)]
    File(#[from] std::io::Error),
    #[error(transparent)]
    Session(#[from] tower_sessions::session::Error),
    #[error(transparent)]
    Token(#[from] crate::auth::TokenError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

impl IntoResponse for MessagingError {
    fn into_response(self) -> Response {
        match self {
            Self::NotAPair => (StatusCode::BAD_REQUEST, self.to_string()).into_response(),
            Self::NotFound => (StatusCode::NOT_FOUND, self.to_string()).into_response(),
            Self::File(_) | Self::Session(_) | Self::Token(_) => {
                (StatusCode::INTERNAL_SERVER_ERROR, self.to_string()).into_response()
            }
            Self::Database(error) => ApiError::Database(error).into_response(),
        }
    }
}

/// The topic of a client and a member of a tenant; a missing side is any.
fn topic(tenant_id: Uuid, client: Option<Uuid>, member: Option<Uuid>) -> Topic {
    let any = |id: Option<Uuid>| id.map_or("*".to_string(), |id| id.to_string());
    Topic::new(format!(
        "tenants/{tenant_id}/clients/{}/members/{}",
        any(client),
        any(member)
    ))
}

/// The client, the member, and which of them sends.
pub(super) fn pair(from: Party, to: Party) -> Result<(Uuid, Uuid, &'static str), MessagingError> {
    match (from, to) {
        (Party::Client(client), Party::Member(member)) => Ok((client, member, "client")),
        (Party::Member(member), Party::Client(client)) => Ok((client, member, "member")),
        _ => Err(MessagingError::NotAPair),
    }
}

/// The id of a pair's greeting, shown and stored: a v7 of the time of the client's id, its other bits both ids' XOR.
fn greeting_id(client: Uuid, member: Uuid) -> Uuid {
    let millis = (client.as_u128() >> 80) as u64;
    let bits = (client.as_u128() ^ member.as_u128()).to_be_bytes();
    let rest = std::array::from_fn(|byte| bits[6 + byte]);
    uuid::Builder::from_unix_timestamp_millis(millis, &rest).into_uuid()
}

/// What is kept of a message besides who sends it to whom and when.
struct Draft {
    body: Value,
    avatar: Option<Value>,
    time: Option<String>,
    marks: Option<ReadMark>,
    metadata: Value,
}

impl Draft {
    /// What a browser sends: a body and what its renderer put beside it.
    fn posted(body: Value, metadata: Value) -> Self {
        let metadata = match metadata {
            Value::Null => json!({}),
            given => given,
        };
        Self {
            body,
            avatar: None,
            time: None,
            marks: None,
            metadata,
        }
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    tenant_id: Uuid,
    id: Uuid,
    client_id: Uuid,
    member_id: Uuid,
    sender: String,
    body: Column<Value>,
    reply_to: Option<Uuid>,
    reactions: Column<Vec<Reaction>>,
    avatar: Option<Column<Value>>,
    time: Option<String>,
    mark: Option<String>,
    metadata: Column<Value>,
    created_at: DateTime<Utc>,
}

impl Row {
    fn delivered(self) -> (Message, Event) {
        let (client, member) = (Party::Client(self.client_id), Party::Member(self.member_id));
        let (from, to) = match self.sender.as_str() {
            "member" => (member, client),
            _ => (client, member),
        };
        let message = Message {
            id: self.id,
            from,
            to,
            body: self.body.0,
            reply_to: self.reply_to,
            reactions: self.reactions.0,
            avatar: self.avatar.map(|avatar| avatar.0),
            time: self.time,
            mark: self.mark,
            metadata: self.metadata.0,
            created_at: self.created_at,
        };
        let data =
            serde_json::to_value(Delivery::Message(Box::new(message.clone()))).unwrap_or_default();
        let event = Event::new(
            topic(self.tenant_id, Some(self.client_id), Some(self.member_id)),
            data,
        )
        .with_id(self.id.to_string());
        (
            message,
            Event {
                timestamp: self.created_at,
                ..event
            },
        )
    }
}

#[derive(Clone)]
pub struct Messaging {
    pub(super) pool: Db,
    broker: Broker,
    pub(super) tenant_id: Uuid,
    pub(super) files_at: String,
    avatar: Option<fn(Uuid) -> Avatar>,
    timestamp: Option<TimeFormat>,
    read_mark: Option<ReadMark>,
    greeting: Option<fn() -> Surface>,
}

impl Messaging {
    /// Messaging within one tenant: nothing it sends or hears belongs to another.
    pub fn new(pool: Db, broker: Broker, tenant_id: Uuid) -> Self {
        Self {
            pool,
            broker,
            tenant_id,
            files_at: String::new(),
            avatar: None,
            timestamp: None,
            read_mark: None,
            greeting: None,
        }
    }

    /// The avatar shown beside each message, from the id of its sender.
    pub fn with_avatar(self, avatar: fn(Uuid) -> Avatar) -> Self {
        Self {
            avatar: Some(avatar),
            ..self
        }
    }

    pub fn with_timestamp(self, format: TimeFormat) -> Self {
        Self {
            timestamp: Some(format),
            ..self
        }
    }

    pub fn with_read_mark(self, mark: ReadMark) -> Self {
        Self {
            read_mark: Some(mark),
            ..self
        }
    }

    /// What a member listening with `on` sends a client that opens a chat with no history; stored only once the client
    /// answers.
    pub fn with_greeting(self, greeting: fn() -> Surface) -> Self {
        Self {
            greeting: Some(greeting),
            ..self
        }
    }

    /// Where the routes are mounted (`https://app.example.com/api/v1`), so a file's `fileUri` loads from anywhere.
    pub fn with_files_at(self, base: &str) -> Self {
        Self {
            files_at: base.trim_end_matches('/').to_string(),
            ..self
        }
    }

    /// Sends the surface, with the avatar, time and read mark configured, from one side of a client and a member to the other.
    pub async fn send(
        &self,
        surface: Surface,
        from: Party,
        to: Party,
    ) -> Result<Message, MessagingError> {
        self.store(self.draft(&surface, from), from, to, None).await
    }

    /// Sends the surface as a reply to `message`, from its recipient to its sender.
    pub async fn reply(
        &self,
        surface: Surface,
        message: &Message,
    ) -> Result<Message, MessagingError> {
        self.store(
            self.draft(&surface, message.to),
            message.to,
            message.from,
            Some(message.id),
        )
        .await
    }

    /// Tells the other side something that is not a message; a read turns the read mark of what was read.
    pub async fn send_event(
        &self,
        signal: Signal,
        from: Party,
        to: Party,
    ) -> Result<(), MessagingError> {
        let (client, member, _) = pair(from, to)?;
        let mark = match &signal {
            Signal::Read(up_to) => self.read(client, member, from, *up_to).await?,
            Signal::Reacted { message, emoji } => self
                .react(client, member, from, *message, emoji)
                .await
                .map(|()| None)?,
            Signal::Opened
            | Signal::TypingOn
            | Signal::TypingOff
            | Signal::ThinkingOn
            | Signal::ThinkingOff
            | Signal::Moved(_)
            | Signal::Custom(_) => None,
        };
        let data = serde_json::to_value(Delivery::Event(Notice {
            from,
            to,
            signal,
            mark,
        }))
        .unwrap_or_default();
        self.broker
            .publish(Event::new(
                topic(self.tenant_id, Some(client), Some(member)),
                data,
            ))
            .await;
        Ok(())
    }

    /// Calls `listener` with every message sent to `me`. With a greeting, `me` also greets a client that opens a chat with
    /// no history, and stores that greeting before the client's first answer.
    pub fn on(&self, me: Party, listener: impl Fn(Message) + Send + 'static) {
        let messaging = self.clone();
        self.listen(me, move |deliveries| {
            deliveries
                .then(move |delivery| messaging.clone().greeted(me, delivery))
                .for_each(move |delivery| {
                    match delivery {
                        Delivery::Message(message) => listener(*message),
                        Delivery::Event(_) => (),
                    }
                    ready(())
                })
        })
    }

    /// Calls `listener` with every event sent to `me`.
    pub fn on_event(&self, me: Party, listener: impl Fn(Notice) + Send + 'static) {
        self.listen(me, move |deliveries| {
            deliveries.for_each(move |delivery| {
                match delivery {
                    Delivery::Event(notice) => listener(notice),
                    Delivery::Message(_) => (),
                }
                ready(())
            })
        })
    }

    /// The delivery, after greeting the client it opened a chat with or storing the greeting its first answer follows.
    async fn greeted(self, me: Party, delivery: Delivery) -> Delivery {
        let done = match (self.greeting, &delivery) {
            (
                Some(greeting),
                Delivery::Event(Notice {
                    signal: Signal::Opened,
                    from,
                    ..
                }),
            ) => self.greet(greeting(), me, *from).await,
            (Some(greeting), Delivery::Message(message))
                if matches!(message.from, Party::Client(_)) =>
            {
                self.welcome(greeting(), message).await
            }
            _ => Ok(()),
        };
        done.unwrap_or_else(|error| tracing::warn!(%error, "greeting"));
        delivery
    }

    /// Publishes the greeting, not stored, to a client with no history.
    async fn greet(
        &self,
        greeting: Surface,
        me: Party,
        client: Party,
    ) -> Result<(), MessagingError> {
        let (client_id, member_id, _) = pair(me, client)?;
        let fresh = self.count_before(client_id, member_id, Uuid::max()).await? == 0;
        let Draft {
            body,
            avatar,
            time,
            marks,
            metadata,
        } = self.draft(&greeting, me);
        let message = Message {
            id: greeting_id(client_id, member_id),
            from: me,
            to: client,
            body,
            reply_to: None,
            reactions: Vec::new(),
            avatar,
            time,
            mark: marks.map(|marks| marks.sent),
            metadata,
            created_at: Utc::now(),
        };
        let event = Event::new(
            topic(self.tenant_id, Some(client_id), Some(member_id)),
            serde_json::to_value(Delivery::Message(Box::new(message))).unwrap_or_default(),
        );
        OptionFuture::from(fresh.then(|| self.broker.publish(event))).await;
        Ok(())
    }

    /// Stores the greeting just before a client's first answer, so history shows it first.
    async fn welcome(&self, greeting: Surface, answer: &Message) -> Result<(), MessagingError> {
        let (client_id, member_id, _) = pair(answer.from, answer.to)?;
        let before = answer.created_at - chrono::Duration::milliseconds(1);
        match self.count_before(client_id, member_id, answer.id).await? {
            0 => self
                .insert(
                    self.draft(&greeting, answer.to),
                    (answer.to, answer.from),
                    None,
                    greeting_id(client_id, member_id),
                    before,
                )
                .await
                .map(drop),
            _ => Ok(()),
        }
    }

    /// How many messages of the pair are older than the one of id `before`.
    async fn count_before(
        &self,
        client: Uuid,
        member: Uuid,
        before: Uuid,
    ) -> Result<i64, sqlx::Error> {
        Db::query_scalar("SELECT count(*) FROM messages WHERE tenant_id = $1 AND client_id = $2 AND member_id = $3 AND id < $4")
            .bind(self.tenant_id)
            .bind(client)
            .bind(member)
            .bind(before)
            .fetch_one(&self.pool)
            .await
    }

    fn draft(&self, surface: &Surface, from: Party) -> Draft {
        Draft {
            body: json!(surface.messages(&Uuid::now_v7().to_string())),
            avatar: self.avatar.map(|avatar| avatar_field(avatar(from.id()))),
            time: self
                .timestamp
                .map(|format| Utc::now().format(format.0).to_string()),
            marks: self.read_mark.clone(),
            metadata: json!({}),
        }
    }

    async fn store(
        &self,
        draft: Draft,
        from: Party,
        to: Party,
        reply_to: Option<Uuid>,
    ) -> Result<Message, MessagingError> {
        let (message, event) = self
            .insert(draft, (from, to), reply_to, Uuid::now_v7(), Utc::now())
            .await?
            .delivered();
        self.broker.publish(event).await;
        Ok(message)
    }

    /// Keeps a message; one that answers another must answer a message of the same pair, or the pair's greeting while no
    /// member message is stored (`NotFound` otherwise).
    async fn insert(
        &self,
        draft: Draft,
        (from, to): (Party, Party),
        reply_to: Option<Uuid>,
        id: Uuid,
        at: DateTime<Utc>,
    ) -> Result<Row, MessagingError> {
        let (client, member, sender) = pair(from, to)?;
        let (mark, mark_read) = draft.marks.map(|marks| (marks.sent, marks.read)).unzip();
        let row: Option<Row> = Db::query_as(
            "INSERT INTO messages (tenant_id, id, client_id, member_id, sender, body, created_at, reply_to, avatar, time, mark, mark_read, metadata)
             SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13
             WHERE $8::uuid IS NULL OR EXISTS (SELECT 1 FROM messages WHERE tenant_id = $1 AND client_id = $3 AND member_id = $4 AND id = $8)
                OR ($8 = $14 AND NOT EXISTS (SELECT 1 FROM messages WHERE tenant_id = $1 AND client_id = $3 AND member_id = $4 AND sender = 'member'))
             RETURNING *",
        )
        .sqlite(
            "INSERT INTO messages (tenant_id, id, client_id, member_id, sender, body, created_at, reply_to, avatar, time, mark, mark_read, metadata)
             SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13
             WHERE $8 IS NULL OR EXISTS (SELECT 1 FROM messages WHERE tenant_id = $1 AND client_id = $3 AND member_id = $4 AND id = $8)
                OR ($8 = $14 AND NOT EXISTS (SELECT 1 FROM messages WHERE tenant_id = $1 AND client_id = $3 AND member_id = $4 AND sender = 'member'))
             RETURNING *",
        )
        .bind(self.tenant_id)
        .bind(id)
        .bind(client)
        .bind(member)
        .bind(sender)
        .bind(Column(draft.body))
        .bind(at)
        .bind(reply_to)
        .bind(draft.avatar.map(Column))
        .bind(draft.time)
        .bind(mark)
        .bind(mark_read)
        .bind(Column(draft.metadata))
        .bind(greeting_id(client, member))
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or(MessagingError::NotFound)
    }

    /// Keeps `reactor`'s emoji on a message of the pair, in place of the one it gave before.
    async fn react(
        &self,
        client: Uuid,
        member: Uuid,
        reactor: Party,
        message: Uuid,
        emoji: &str,
    ) -> Result<(), sqlx::Error> {
        let kept: Column<Vec<Reaction>> = Db::query_scalar("SELECT reactions FROM messages WHERE tenant_id = $1 AND client_id = $2 AND member_id = $3 AND id = $4")
            .bind(self.tenant_id)
            .bind(client)
            .bind(member)
            .bind(message)
            .fetch_one(&self.pool)
            .await?;
        let others = kept
            .0
            .into_iter()
            .filter(|reaction| reaction.from != reactor);
        let reactions = others
            .chain([Reaction {
                from: reactor,
                emoji: emoji.to_string(),
            }])
            .collect::<Vec<_>>();
        Db::query("UPDATE messages SET reactions = $5 WHERE tenant_id = $1 AND client_id = $2 AND member_id = $3 AND id = $4")
            .bind(self.tenant_id)
            .bind(client)
            .bind(member)
            .bind(message)
            .bind(Column(reactions))
            .execute(&self.pool)
            .await
            .map(drop)
    }

    /// Marks read what the other side sent `reader` up to `up_to`; answers the emoji their marks turned to.
    async fn read(
        &self,
        client: Uuid,
        member: Uuid,
        reader: Party,
        up_to: Uuid,
    ) -> Result<Option<String>, sqlx::Error> {
        let sender = match reader {
            Party::Client(_) => "member",
            Party::Member(_) => "client",
        };
        let marked: Vec<(Option<String>,)> = Db::query_as(
            "UPDATE messages SET read_at = now(), mark = COALESCE(mark_read, mark)
             WHERE tenant_id = $1 AND client_id = $2 AND member_id = $3 AND sender = $4 AND id <= $5 AND read_at IS NULL
             RETURNING mark_read",
        )
        .sqlite(concat!(
            "UPDATE messages SET read_at = ", crate::sqlite_now!(), ", mark = COALESCE(mark_read, mark)
             WHERE tenant_id = $1 AND client_id = $2 AND member_id = $3 AND sender = $4 AND id <= $5 AND read_at IS NULL
             RETURNING mark_read",
        ))
        .bind(self.tenant_id)
        .bind(client)
        .bind(member)
        .bind(sender)
        .bind(up_to)
        .fetch_all(&self.pool)
        .await?;
        Ok(marked.into_iter().find_map(|(mark,)| mark))
    }

    /// Who `me` is to the broker's authorizer: `me` in this tenant, never sent anywhere, so it is not signed.
    fn listener(&self, me: Party) -> AccessToken {
        let tenant = self.tenant_id.to_string();
        AccessToken {
            sub: me.id(),
            iss: "megh".into(),
            aud: vec![tenant],
            exp: u64::MAX,
            iat: 0,
            client_id: "megh".into(),
            scope: String::new(),
            roles: vec![],
        }
    }

    /// Follows `me`'s topics on the broker and hands the deliveries from the other side to `consume`.
    fn listen<Consumed>(
        &self,
        me: Party,
        consume: impl FnOnce(BoxStream<'static, Delivery>) -> Consumed + Send + 'static,
    ) where
        Consumed: Future<Output = ()> + Send,
    {
        let pattern = match me {
            Party::Client(client) => topic(self.tenant_id, Some(client), None),
            Party::Member(member) => topic(self.tenant_id, None, Some(member)),
        };
        let (broker, owner) = (self.broker.clone(), self.listener(me));
        tokio::spawn(async move {
            let name = Uuid::now_v7().to_string();
            let received = broker.register(&name, Some(owner)).await;
            let _ = broker.subscribe(&name, &[pattern]).await;
            let deliveries = ReceiverStream::new(received)
                .filter_map(|event| ready(serde_json::from_value::<Delivery>(event.data).ok()))
                .filter(move |delivery| ready(delivery.from() != me));
            consume(deliveries.boxed()).await;
        });
    }
}

fn avatar_field(avatar: Avatar) -> Value {
    match avatar {
        Avatar::Image(url) => json!({"image": url}),
        Avatar::Vector(path) => json!({"vector": path}),
        Avatar::Text(text) => json!({"text": text}),
    }
}

/// Which end of the messages `limit` keeps: the oldest (catching up after an id) or the latest (a first look).
enum End {
    Oldest,
    Latest,
}

/// Which messages: those after an id or a time, at most `limit` (none is every one) from one end.
struct Window {
    after: Option<Uuid>,
    since: Option<DateTime<Utc>>,
    limit: Option<usize>,
    end: End,
}

/// The broker's `HistoryProvider` for messaging topics, read from the stored messages; other topics have none.
#[derive(Clone)]
pub struct History {
    pool: Db,
}

impl History {
    pub fn new(pool: Db) -> Self {
        Self { pool }
    }

    async fn events(&self, topic: &Topic, window: Window) -> Result<Vec<Event>, HistoryError> {
        let Some((tenant_id, client, member)) = scope(topic) else {
            return Ok(Vec::new());
        };
        let latest = matches!(window.end, End::Latest);
        let rows: Vec<Row> = Db::query_as(
            "SELECT * FROM (SELECT * FROM messages WHERE tenant_id = $1 AND ($2::uuid IS NULL OR client_id = $2) AND ($3::uuid IS NULL OR member_id = $3)
               AND ($4::uuid IS NULL OR id > $4) AND ($5::timestamptz IS NULL OR created_at > $5)
             ORDER BY CASE WHEN $7 THEN id END DESC, id LIMIT $6) kept ORDER BY id",
        )
        .sqlite(
            "SELECT * FROM (SELECT * FROM messages WHERE tenant_id = $1 AND ($2 IS NULL OR client_id = $2) AND ($3 IS NULL OR member_id = $3)
               AND ($4 IS NULL OR id > $4) AND ($5 IS NULL OR created_at > $5)
             ORDER BY CASE WHEN $7 THEN id END DESC, id LIMIT COALESCE($6, -1)) kept ORDER BY id",
        )
        .bind(tenant_id)
        .bind(client)
        .bind(member)
        .bind(window.after)
        .bind(window.since)
        .bind(window.limit.map(|limit| limit as i64))
        .bind(latest)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|row| row.delivered().1).collect())
    }
}

/// The tenant, client and member of a messaging topic; `*` is any.
pub(super) fn scope(topic: &Topic) -> Option<(Uuid, Option<Uuid>, Option<Uuid>)> {
    match topic.split('/').collect::<Vec<_>>()[..] {
        ["tenants", tenant, "clients", client, "members", member] => {
            Some((tenant.parse().ok()?, side(client)?, side(member)?))
        }
        _ => None,
    }
}

fn side(segment: &str) -> Option<Option<Uuid>> {
    match segment {
        "*" => Some(None),
        id => id.parse().ok().map(Some),
    }
}

impl HistoryProvider for History {
    fn fetch_history<'a>(
        &'a self,
        topic: &'a Topic,
        opts: &'a HistoryOptions,
    ) -> HistoryFuture<'a> {
        Box::pin(self.events(
            topic,
            Window {
                after: None,
                since: opts.since,
                limit: opts.limit,
                end: End::Latest,
            },
        ))
    }

    fn fetch_history_since_id<'a>(
        &'a self,
        topic: &'a Topic,
        last_id: &'a str,
        limit: Option<usize>,
    ) -> HistoryFuture<'a> {
        Box::pin(self.events(
            topic,
            Window {
                after: last_id.parse().ok(),
                since: None,
                limit,
                end: End::Oldest,
            },
        ))
    }
}

/// The browser's routes, signed in as a client: `POST /tenants/{tenant_id}/members/{member_id}/messages`, `…/events`
/// and `…/attachments` (a body over `cap` bytes refused), and `GET /tenants/{tenant_id}/attachments/{id}`; `base` is
/// where they are mounted, for the files' `fileUri`. Takes the `Broker` from an `Extension`.
pub fn router(cap: usize, base: &str) -> OpenApiRouter<AppContext> {
    OpenApiRouter::new()
        .routes(routes!(send))
        .routes(routes!(signal))
        .merge(super::attachment::routes(cap, base))
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
struct Posted {
    tenant_id: Uuid,
    member_id: Uuid,
    #[schema(value_type = Object)]
    body: Value,
    #[serde(default)]
    reply_to: Option<Uuid>,
    #[serde(default)]
    #[schema(value_type = Object)]
    metadata: Value,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
struct Signalled {
    tenant_id: Uuid,
    member_id: Uuid,
    signal: Signal,
}

/// Sends `body`, and `metadata` beside it, from the signed-in client to the member.
#[utoipa::path(
    post,
    path = "/tenants/{tenant_id}/members/{member_id}/messages",
    tag = "messages",
    params(("tenant_id" = Uuid, Path), ("member_id" = Uuid, Path)),
    request_body = Posted,
    responses((status = 200, body = Message)),
)]
async fn send(
    State(ctx): State<AppContext>,
    Extension(broker): Extension<Broker>,
    Extension(token): Extension<AccessToken>,
    session: Option<Extension<Session>>,
    Input(posted): Input<Posted>,
) -> Result<Json<Message>, MessagingError> {
    super::identity::answered(
        &ctx.pool,
        session.map(|Extension(session)| session),
        posted.tenant_id,
        token.sub,
        token.roles.first().map(String::as_str),
    )
    .await?;
    let messaging = Messaging::new(ctx.pool, broker, posted.tenant_id);
    Ok(Json(
        messaging
            .store(
                Draft::posted(posted.body, posted.metadata),
                Party::Client(token.sub),
                Party::Member(posted.member_id),
                posted.reply_to,
            )
            .await?,
    ))
}

/// Sends an event, such as typing, from the signed-in client to the member.
#[utoipa::path(
    post,
    path = "/tenants/{tenant_id}/members/{member_id}/events",
    tag = "messages",
    params(("tenant_id" = Uuid, Path), ("member_id" = Uuid, Path)),
    request_body = Signalled,
    responses((status = 204)),
)]
async fn signal(
    State(ctx): State<AppContext>,
    Extension(broker): Extension<Broker>,
    Extension(token): Extension<AccessToken>,
    Input(signalled): Input<Signalled>,
) -> Result<StatusCode, MessagingError> {
    let messaging = Messaging::new(ctx.pool, broker, signalled.tenant_id);
    messaging
        .send_event(
            signalled.signal,
            Party::Client(token.sub),
            Party::Member(signalled.member_id),
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
