//! type0 HTTP host (thin binary over this lib). Phase-2 vertical slice: the Application API for
//! conversations/messages (docs/contract.md §6) + an SSE live stream (§5.1 shape).
//!
//! Not yet wired: the public client API, widget loader, outbound webhooks, auth enforcement — the
//! `Store` trait and `type0-auth` are in place for them to land against.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::get,
    Json, Router,
};
use futures::StreamExt;
use serde::Deserialize;
use std::convert::Infallible;
use std::sync::Arc;
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;
use type0_core::*;
use type0_store::{Store, StoreError};

/// A server→client event pushed over SSE (and, later, outbound webhooks).
#[derive(Debug, Clone)]
pub struct StreamEvent {
    pub conversation_id: i64,
    pub event: &'static str,
    /// The resume cursor for this event (the message id), emitted as the SSE `id:` field.
    pub id: Option<i64>,
    pub data: serde_json::Value,
}

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<dyn Store>,
    pub bus: broadcast::Sender<StreamEvent>,
}

impl AppState {
    pub fn new(store: Arc<dyn Store>) -> Self {
        let (bus, _) = broadcast::channel(1024);
        Self { store, bus }
    }

    fn publish(
        &self,
        conversation_id: i64,
        event: &'static str,
        id: Option<i64>,
        data: serde_json::Value,
    ) {
        // Err only means no subscribers; that's fine.
        let _ = self.bus.send(StreamEvent {
            conversation_id,
            event,
            id,
            data,
        });
    }
}

/// Map store errors onto the contract's error model (docs/contract.md §10).
struct ApiError(StoreError);

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        ApiError(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code) = match &self.0 {
            StoreError::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            StoreError::Data(_) => (StatusCode::UNPROCESSABLE_ENTITY, "unprocessable"),
            StoreError::Db(_) => (StatusCode::INTERNAL_SERVER_ERROR, "server_error"),
        };
        let body = Json(serde_json::json!({
            "error": { "code": code, "message": self.0.to_string() }
        }));
        (status, body).into_response()
    }
}

type ApiResult<T> = std::result::Result<T, ApiError>;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/v1/contacts", axum::routing::post(create_contact))
        .route("/api/v1/contacts/{id}", get(get_contact))
        .route(
            "/api/v1/conversations",
            get(list_conversations).post(create_conversation),
        )
        .route(
            "/api/v1/conversations/{id}",
            get(get_conversation).patch(patch_conversation),
        )
        .route(
            "/api/v1/conversations/{id}/messages",
            get(list_messages).post(create_message),
        )
        .route("/api/v1/conversations/{id}/stream", get(stream))
        .with_state(state)
}

async fn health() -> &'static str {
    "ok"
}

#[derive(Deserialize)]
struct NewContactBody {
    identifier: Option<String>,
    name: Option<String>,
    email: Option<String>,
}

async fn create_contact(
    State(st): State<AppState>,
    Json(b): Json<NewContactBody>,
) -> ApiResult<impl IntoResponse> {
    let c = st
        .store
        .create_contact(b.identifier, b.name, b.email)
        .await?;
    Ok((StatusCode::CREATED, Json(c)))
}

async fn get_contact(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<impl IntoResponse> {
    Ok(Json(st.store.get_contact(id).await?))
}

async fn create_conversation(
    State(st): State<AppState>,
    Json(new): Json<NewConversation>,
) -> ApiResult<impl IntoResponse> {
    let conv = st.store.create_conversation(new).await?;
    st.publish(
        conv.id,
        "conversation.created",
        None,
        serde_json::to_value(&conv).unwrap(),
    );
    Ok((StatusCode::CREATED, Json(conv)))
}

async fn get_conversation(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<impl IntoResponse> {
    Ok(Json(st.store.get_conversation(id).await?))
}

async fn list_conversations(
    State(st): State<AppState>,
    Query(filter): Query<ConversationFilter>,
) -> ApiResult<impl IntoResponse> {
    Ok(Json(st.store.list_conversations(filter).await?))
}

async fn patch_conversation(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(patch): Json<ConversationPatch>,
) -> ApiResult<impl IntoResponse> {
    let conv = st.store.update_conversation(id, patch).await?;
    st.publish(
        conv.id,
        "conversation.updated",
        None,
        serde_json::to_value(&conv).unwrap(),
    );
    Ok(Json(conv))
}

/// History query: `?since=<message_id>&limit=<n>` for cursor pagination / reconnect backfill.
#[derive(Deserialize, Default)]
#[serde(default)]
struct HistoryQuery {
    since: Option<i64>,
    limit: Option<i64>,
}

async fn list_messages(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<HistoryQuery>,
) -> ApiResult<impl IntoResponse> {
    let msgs = match q.since {
        Some(after) => {
            st.store
                .messages_since(id, after, q.limit.unwrap_or(500))
                .await?
        }
        None => st.store.list_messages(id).await?,
    };
    Ok(Json(msgs))
}

async fn create_message(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(new): Json<NewMessage>,
) -> ApiResult<impl IntoResponse> {
    let msg = st.store.create_message(id, new).await?;
    st.publish(
        id,
        "message.created",
        Some(msg.id),
        serde_json::to_value(&msg).unwrap(),
    );
    Ok((StatusCode::CREATED, Json(msg)))
}

fn sse_event(name: &str, id: Option<i64>, data: &serde_json::Value) -> Event {
    let mut e = Event::default().event(name);
    if let Some(i) = id {
        e = e.id(i.to_string());
    }
    e.json_data(data)
        .unwrap_or_else(|_| Event::default().comment("encode error"))
}

/// SSE: live events for a conversation (contract §5.1). The transport is a notifier, not the source
/// of truth — the store is. On reconnect the browser resends `Last-Event-ID`; we **replay missed
/// persisted messages from the DB** before going live, so no event is lost in the gap. (Clients also
/// dedupe by `id`, since a message can appear in both the backfill and the live buffer.) A fresh
/// connection with no `Last-Event-ID` is expected to have loaded history via `GET …/messages` first.
async fn stream(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Sse<impl futures::Stream<Item = Result<Event, Infallible>>> {
    // Subscribe FIRST so nothing published after this instant is lost; the backfill query then
    // covers everything up to now (any overlap is deduped client-side by id).
    let rx = st.bus.subscribe();

    let last_event_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<i64>().ok());

    let backfill: Vec<Message> = match last_event_id {
        Some(leid) => st
            .store
            .messages_since(id, leid, 1000)
            .await
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let backfill_stream = futures::stream::iter(backfill.into_iter().map(|m| {
        let data = serde_json::to_value(&m).unwrap_or_default();
        Ok(sse_event("message.created", Some(m.id), &data))
    }));

    let live = BroadcastStream::new(rx).filter_map(move |ev| async move {
        match ev {
            Ok(ev) if ev.conversation_id == id => Some(Ok(sse_event(ev.event, ev.id, &ev.data))),
            _ => None,
        }
    });

    Sse::new(backfill_stream.chain(live)).keep_alive(KeepAlive::default())
}

#[derive(Debug, Clone)]
pub struct Config {
    pub bind_addr: String,
    pub database_url: String,
}

impl Config {
    pub fn from_env() -> Self {
        Config {
            bind_addr: std::env::var("TYPE0_BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:4000".into()),
            database_url: std::env::var("TYPE0_DATABASE_URL")
                .unwrap_or_else(|_| "sqlite://type0.db".into()),
        }
    }
}

/// Boot the store and serve. Thin `main.rs` just calls this.
pub async fn run(cfg: Config) -> Result<(), Box<dyn std::error::Error>> {
    let store = type0_store::SqliteStore::connect(&cfg.database_url).await?;
    let state = AppState::new(Arc::new(store));
    let app = router(state).layer(tower_http::trace::TraceLayer::new_for_http());

    let listener = tokio::net::TcpListener::bind(&cfg.bind_addr).await?;
    tracing::info!("type0-server listening on {}", cfg.bind_addr);
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    async fn test_app() -> Router {
        let store = type0_store::SqliteStore::connect("sqlite::memory:")
            .await
            .unwrap();
        router(AppState::new(Arc::new(store)))
    }

    #[tokio::test]
    async fn health_ok() {
        let app = test_app().await;
        let res = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn create_and_list_conversation() {
        let app = test_app().await;
        // contact
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/contacts")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"identifier":"nurse.jane","name":"Jane"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);

        // conversation
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/conversations")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"channel":"web","contact_id":1,"priority":"urgent"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);

        // queue filter
        let res = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/conversations?status=pending&priority=urgent")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }
}
