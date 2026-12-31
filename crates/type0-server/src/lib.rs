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

mod auth;
mod embeddings;
mod id0;
mod intake;
mod mailer;
mod markdown;
mod problems;
mod public;
mod routing;
mod search;
mod webhook;
pub use auth::Caller;
pub use mailer::SmtpConfig;
pub use routing::RoutingConfig;
pub use webhook::WebhookSubscription;

use axum::http::header::AUTHORIZATION;
use axum::middleware;

tokio::task_local! {
    /// Client IP for the in-flight request, scoped by the access-log middleware so audit writes can
    /// pick it up without every handler having to extract it.
    static CLIENT_IP: Option<String>;
}

/// Best-effort client IP from proxy headers (`X-Forwarded-For` first hop, then `X-Real-IP`).
fn client_ip(h: &HeaderMap) -> Option<String> {
    h.get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            h.get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
}

/// Access log + per-request IP scope. Logs one INFO line per request (method, path, status, latency,
/// ip) and makes the IP available to [`audit`] via a task-local for the whole downstream future.
async fn access_log(
    State(st): State<AppState>,
    req: axum::extract::Request,
    next: middleware::Next,
) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let ip = client_ip(req.headers());
    let started = std::time::Instant::now();
    let res = CLIENT_IP.scope(ip.clone(), next.run(req)).await;
    let ms = started.elapsed().as_millis();
    let status = res.status().as_u16();
    tracing::info!(
        target: "type0::access",
        %method, path, status, ms,
        ip = ip.as_deref().unwrap_or("-"),
        "request"
    );
    // Self-health: turn type0's own 5xx / slow responses into internal Problems (off unless
    // configured). Done off the response path so it never adds latency, and skipped for the
    // problems/signals endpoints themselves to avoid a feedback loop.
    if let Some(sh) = &st.self_health {
        let slow = ms as u64 >= sh.slow_ms;
        if (status >= 500 || slow)
            && !path.starts_with("/api/v1/problems")
            && !path.starts_with("/api/v1/signals")
        {
            let (kind, severity) = if status >= 500 {
                ("http_error", "critical")
            } else {
                ("slow_response", "warn")
            };
            let st2 = st.clone();
            let p = path.clone();
            tokio::spawn(async move {
                problems::record_self_health(&st2, kind, &p, severity, status, ms as i64).await;
            });
        }
    }
    res
}

/// Append an audit record for a state-changing action. Best-effort: a failure is logged, never
/// surfaced to the caller. Actor and client IP are derived from the request context.
pub(crate) async fn audit(
    st: &AppState,
    caller: &Caller,
    action: &str,
    entity_type: &str,
    entity_id: Option<String>,
    summary: Option<String>,
) {
    let (actor_kind, actor_id, actor_label) = match caller {
        Caller::Service => ("service".to_string(), None, "service token".to_string()),
        Caller::Agent(a) => (
            "agent".to_string(),
            Some(a.id),
            format!("{} <{}>", a.name, a.email),
        ),
    };
    let ip = CLIENT_IP.try_with(|v| v.clone()).ok().flatten();
    let entry = NewAudit {
        actor_kind,
        actor_id,
        actor_label,
        action: action.to_string(),
        entity_type: entity_type.to_string(),
        entity_id,
        summary,
        ip,
    };
    if let Err(e) = st.store.record_audit(entry).await {
        tracing::warn!("audit write failed for {action}: {e}");
    }
}

/// A server→client event pushed over SSE (and, later, outbound webhooks).
#[derive(Debug, Clone)]
pub struct StreamEvent {
    pub conversation_id: i64,
    pub event: &'static str,
    /// The resume cursor for this event (the message id), emitted as the SSE `id:` field.
    pub id: Option<i64>,
    pub data: serde_json::Value,
}

/// A widget channel (contract §2–§3). `token` is public (ships in the page); `hmac_secret` validates
/// host-vouched identities. Config-driven for now (`TYPE0_CHANNELS`); a CRUD surface lands later.
pub use type0_core::Channel;

/// Public, secret-free view of a channel for the agent UI directory (`GET /api/v1/channels`).
#[derive(Debug, Clone, serde::Serialize)]
pub struct ChannelMeta {
    pub token: String,
    pub label: String,
    pub product: String,
    pub kind: String,
    pub identity_required: bool,
}

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<dyn Store>,
    pub bus: broadcast::Sender<StreamEvent>,
    /// Bearer token required on the Application API; `None` disables auth (local dev).
    pub api_token: Option<String>,
    /// When set, type0 also accepts id0 (suite shared sign-in) bearer tokens,
    /// validated against id0's JWKS. `None` ⇒ service-token / agent-session auth
    /// only. See `src/id0.rs`.
    pub id0: Option<Arc<id0::Verifier>>,
    /// Widget channels — an in-memory cache of the store's channels, shared across clones and
    /// refreshed on every runtime CRUD so lookups stay a synchronous read.
    pub channels: Arc<std::sync::RwLock<Vec<Channel>>>,
    /// Rule-based routing & triage config (from `TYPE0_ROUTING`).
    pub routing: RoutingConfig,
    /// Agent session lifetime in seconds (sliding — extended on each authenticated use).
    pub session_ttl_secs: i64,
    /// SMTP sender for outbound email on email-kind channels; `None` disables native email send.
    pub mailer: Option<Arc<mailer::Mailer>>,
    /// SLA targets for breach reporting; `None` disables SLA metrics.
    pub sla: Option<SlaConfig>,
    /// Self-health collector: when set, type0 raises internal Problems from its own 5xx / slow
    /// responses (observed in the access-log middleware). `None` disables it. From `TYPE0_SELF_HEALTH`.
    pub self_health: Option<SelfHealthConfig>,
    /// Text-embedding provider for semantic search; `None` ⇒ lexical (BM25) search only.
    pub embedder: Option<Arc<embeddings::Embedder>>,
    /// Per-server cache of article embeddings, rebuilt lazily on search and invalidated when an
    /// article's `updated_at` changes.
    pub embed_cache: Arc<EmbedCache>,
    /// How search is running (semantic vs lexical) and whether it's degraded — surfaced at `/status`.
    pub search_status: SearchStatus,
}

/// Article embeddings kept in memory: `id → (updated_at unix secs, vector)`.
type EmbedCache = std::sync::RwLock<std::collections::HashMap<i64, (i64, Vec<f32>)>>;

/// The effective search mode, set once at boot. `degraded` means embeddings were configured but the
/// provider isn't usable (bad config, or a valid key with the service down) — search silently fell
/// back to lexical, which an operator should know about.
#[derive(Clone, Debug, serde::Serialize)]
pub struct SearchStatus {
    /// `true` when semantic (hybrid) search is active; `false` for lexical-only (BM25).
    pub semantic: bool,
    /// `true` when an embeddings provider was configured (regardless of whether it works).
    pub embeddings_configured: bool,
    /// `true` when configured but not active — the signal that something is wrong.
    pub degraded: bool,
    /// Human-readable reason when degraded (e.g. the probe error).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl SearchStatus {
    /// Lexical-only, by design (no embeddings configured).
    fn lexical() -> Self {
        Self {
            semantic: false,
            embeddings_configured: false,
            degraded: false,
            note: None,
        }
    }
    /// Semantic active.
    fn semantic() -> Self {
        Self {
            semantic: true,
            embeddings_configured: true,
            degraded: false,
            note: None,
        }
    }
    /// Configured but unusable — fell back to lexical.
    fn degraded(note: impl Into<String>) -> Self {
        Self {
            semantic: false,
            embeddings_configured: true,
            degraded: true,
            note: Some(note.into()),
        }
    }
}

/// SLA targets (minutes) for first response and resolution. From `TYPE0_SLA`.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct SlaConfig {
    pub response_mins: i64,
    pub resolution_mins: i64,
    /// How often the breach monitor scans, in seconds (default 60, clamped 10–3600). The monitor
    /// fires a `sla.breached` event (→ webhooks/SSE) once per conversation per breach kind.
    #[serde(default)]
    pub check_secs: Option<i64>,
}

/// Self-health collector config. From `TYPE0_SELF_HEALTH` JSON, e.g. `{"slow_ms":2000}`. Presence
/// enables it: type0 then raises internal Problems from its own 5xx responses and from any response
/// slower than `slow_ms`.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct SelfHealthConfig {
    /// A response slower than this (ms) raises/updates a `slow_response` self-health Problem.
    #[serde(default = "default_slow_ms")]
    pub slow_ms: u64,
}

fn default_slow_ms() -> u64 {
    2000
}

/// Default agent session lifetime: 7 days.
pub const DEFAULT_SESSION_TTL_SECS: i64 = 7 * 24 * 60 * 60;

impl AppState {
    pub fn new(store: Arc<dyn Store>) -> Self {
        let (bus, _) = broadcast::channel(1024);
        Self {
            store,
            bus,
            api_token: None,
            id0: None,
            channels: Arc::new(std::sync::RwLock::new(Vec::new())),
            routing: RoutingConfig::default(),
            session_ttl_secs: DEFAULT_SESSION_TTL_SECS,
            mailer: None,
            sla: None,
            self_health: None,
            embedder: None,
            embed_cache: Arc::new(EmbedCache::default()),
            search_status: SearchStatus::lexical(),
        }
    }

    /// Replace the channel cache (after a (re)load from the store).
    pub(crate) fn set_channels(&self, channels: Vec<Channel>) {
        *self.channels.write().unwrap() = channels;
    }

    /// Find a channel by its public token (returns a clone — the lock is never held across `.await`).
    pub(crate) fn channel_by_token(&self, token: &str) -> Option<Channel> {
        self.channels
            .read()
            .unwrap()
            .iter()
            .find(|c| c.token == token)
            .cloned()
    }

    /// Secret-free channel directory for the agent UI (powers product tags + the source filter).
    pub(crate) fn channel_directory(&self) -> Vec<ChannelMeta> {
        self.channels
            .read()
            .unwrap()
            .iter()
            .map(|c| ChannelMeta {
                token: c.token.clone(),
                label: c.display_label().to_string(),
                product: c.product_key().to_string(),
                kind: c.kind.clone(),
                identity_required: c.identity_required,
            })
            .collect()
    }

    pub(crate) fn publish(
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

/// The contract's error model (docs/contract.md §10): a status + machine code + message.
pub(crate) struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    /// When set, emitted as a `Retry-After: <secs>` header (e.g. a 429 login lockout).
    retry_after: Option<u64>,
}

impl ApiError {
    pub(crate) fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        ApiError {
            status,
            code,
            message: message.into(),
            retry_after: None,
        }
    }
    pub(crate) fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "authentication failed",
        )
    }
    /// 429 for a locked-out login, carrying a `Retry-After` of `retry_after_secs`.
    pub(crate) fn locked(retry_after_secs: u64) -> Self {
        let mut e = Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_requests",
            format!("too many login attempts; retry after {retry_after_secs}s"),
        );
        e.retry_after = Some(retry_after_secs);
        e
    }
    pub(crate) fn not_found(what: &'static str) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", what)
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        let (status, code) = match &e {
            StoreError::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            StoreError::Data(_) => (StatusCode::UNPROCESSABLE_ENTITY, "unprocessable"),
            StoreError::Db(_) => (StatusCode::INTERNAL_SERVER_ERROR, "server_error"),
        };
        ApiError::new(status, code, e.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Json(serde_json::json!({
            "error": { "code": self.code, "message": self.message }
        }));
        let mut res = (self.status, body).into_response();
        if let Some(secs) = self.retry_after {
            if let Ok(val) = axum::http::HeaderValue::from_str(&secs.to_string()) {
                res.headers_mut()
                    .insert(axum::http::header::RETRY_AFTER, val);
            }
        }
        res
    }
}

pub(crate) type ApiResult<T> = std::result::Result<T, ApiError>;

pub fn router(state: AppState) -> Router {
    // Application API — authenticated as the service token OR a logged-in agent (when a token is
    // configured; open in local dev).
    let api = Router::new()
        .route("/me", get(auth::me))
        .route("/status", get(status))
        .route("/metrics", get(metrics))
        .route("/audit", get(list_audit))
        // Proactive outreach: telemetry signals → problems → agent-gated outreach.
        .route("/signals", axum::routing::post(problems::ingest_signal))
        .route("/problems", get(problems::list_problems))
        .route(
            "/problems/{id}",
            get(problems::get_problem).patch(problems::patch_problem),
        )
        .route(
            "/problems/{id}/reach-out",
            axum::routing::post(problems::reach_out),
        )
        .route(
            "/problems/{id}/updates",
            axum::routing::post(problems::post_update),
        )
        .route("/intake/email", axum::routing::post(intake::email))
        .route("/agents", get(auth::list_agents).post(auth::create_agent))
        .route("/articles", get(list_articles).post(create_article))
        .route(
            "/articles/{id}",
            get(get_article).patch(patch_article).delete(delete_article),
        )
        .route("/teams", get(list_teams).post(create_team))
        .route(
            "/teams/{id}/members",
            get(list_team_members).post(add_team_member),
        )
        .route(
            "/teams/{id}/members/{agent_id}",
            axum::routing::delete(remove_team_member),
        )
        .route("/channels", get(list_channels).post(create_channel))
        .route(
            "/channels/{token}",
            axum::routing::patch(patch_channel).delete(delete_channel),
        )
        .route("/contacts", axum::routing::post(create_contact))
        .route("/contacts/{id}", get(get_contact))
        .route(
            "/conversations",
            get(list_conversations).post(create_conversation),
        )
        .route(
            "/conversations/{id}",
            get(get_conversation).patch(patch_conversation),
        )
        .route(
            "/conversations/{id}/messages",
            get(list_messages).post(create_message),
        )
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_auth,
        ));

    Router::new()
        .route("/health", get(health))
        .route("/widget/v1/sdk.js", get(serve_sdk))
        // Login issues the session token, so it sits outside the auth group. Logout reads the token
        // from its own header.
        .route("/auth/login", axum::routing::post(auth::login))
        .route("/auth/logout", axum::routing::post(auth::logout))
        .route("/auth/refresh", axum::routing::post(auth::refresh))
        // Shared sign-in (id0): the gateway's iframe entry point. Validates an id0
        // token, resolves/provisions the agent, mints a session and hands it to the
        // SPA. No-op (401) unless id0 is configured.
        .route("/enter", get(id0::enter))
        // Agent SSE stream is kept out of the auth group: EventSource can't set headers, so it
        // authenticates with `?token=` (or a Bearer header) checked in the handler.
        .route("/api/v1/conversations/{id}/stream", get(app_stream))
        // The React dashboard (web/dist), embedded via rust-embed. `/app` and any
        // client-side route fall back to index.html; hashed assets serve direct.
        .route("/app", get(serve_app_index))
        .route("/app/", get(serve_app_index))
        // Central-serving catalogs from the I18N_DIR volume (before the catch-all).
        .route("/app/i18n/{file}", get(serve_i18n_catalog))
        .route("/app/{*path}", get(serve_app_path))
        // Public status page (no auth) — reads the public status API.
        .route("/status", get(serve_status_html))
        .nest("/api/v1", api)
        .merge(public::router())
        .with_state(state)
}

async fn health() -> &'static str {
    "ok"
}

/// Serve the embeddable widget SDK (contract §4).
async fn serve_sdk() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "application/javascript")],
        include_str!("../assets/sdk.js"),
    )
}

/// The built React dashboard. In release it is embedded in the binary; in debug
/// rust-embed reads `web/dist` from disk, so `cargo build` never needs a frontend
/// build (run `pnpm -C web build` to populate it for local serving).
#[derive(rust_embed::RustEmbed)]
#[folder = "../../web/dist"]
struct WebAssets;

fn web_mime(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("js") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("html") => "text/html; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("json") => "application/json",
        Some("woff2") => "font/woff2",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        _ => "application/octet-stream",
    }
}

/// index.html, uncached so a new build's hashed asset URLs are picked up at once.
fn serve_index() -> axum::response::Response {
    match WebAssets::get("index.html") {
        Some(f) => {
            let html = inject_suite_locales_index(inject_suite_locales(String::from_utf8_lossy(&f.data).into_owned()));
            (
                [
                    (axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8"),
                    (axum::http::header::CACHE_CONTROL, "no-cache"),
                ],
                html.into_bytes(),
            )
                .into_response()
        }
        None => (
            axum::http::StatusCode::NOT_FOUND,
            "dashboard not built — run `pnpm -C web build`",
        )
            .into_response(),
    }
}

async fn serve_app_index() -> axum::response::Response {
    serve_index()
}

/// Serve a hashed asset, or fall back to index.html for client-side routes.
/// Serve a central-serving catalog file (`<locale>.json` or `locales.json`) from
/// the I18N_DIR volume. Only a bare `<name>.json` is allowed (no path traversal);
/// a miss or unconfigured volume is 404, so the runtime fetch falls back to
/// English. The image embeds no catalogs — they are provisioned at install.
async fn serve_i18n_catalog(
    axum::extract::Path(file): axum::extract::Path<String>,
) -> axum::response::Response {
    if file.contains('/') || file.contains("..") || !file.ends_with(".json") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(dir) = std::env::var("I18N_DIR") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match std::fs::read(format!("{dir}/{file}")) {
        Ok(bytes) => (
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            bytes,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn serve_app_path(
    axum::extract::Path(path): axum::extract::Path<String>,
) -> axum::response::Response {
    match WebAssets::get(&path) {
        Some(f) => (
            [
                (axum::http::header::CONTENT_TYPE, web_mime(&path)),
                // Vite fingerprints asset filenames, so they are safe to cache forever.
                (
                    axum::http::header::CACHE_CONTROL,
                    "public, max-age=31536000, immutable",
                ),
            ],
            f.data.into_owned(),
        )
            .into_response(),
        None => serve_index(),
    }
}

async fn serve_status_html() -> impl IntoResponse {
    axum::response::Html(include_str!("../web/status.html"))
}

/// Extract the `Authorization: Bearer <token>` value, if present.
pub(crate) fn bearer_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(|s| s.to_string())
}

/// Constant-time string compare (avoids leaking the token via timing).
pub(crate) fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Deserialize)]
struct NewContactBody {
    identifier: Option<String>,
    name: Option<String>,
    email: Option<String>,
}

/// Channel directory: the products/taps this desk serves, so a unified agent UI can tag each
/// conversation with its product and offer a per-source filter. Secret-free.
async fn list_channels(State(st): State<AppState>) -> impl IntoResponse {
    Json(st.channel_directory())
}

/// Re-read channels from the store into the in-memory cache (after a CRUD change).
async fn reload_channels(st: &AppState) {
    match st.store.list_channels().await {
        Ok(channels) => st.set_channels(channels),
        Err(e) => tracing::error!("could not reload channels: {e}"),
    }
}

fn channel_meta(c: &Channel) -> ChannelMeta {
    ChannelMeta {
        token: c.token.clone(),
        label: c.display_label().to_string(),
        product: c.product_key().to_string(),
        kind: c.kind.clone(),
        identity_required: c.identity_required,
    }
}

#[derive(Deserialize)]
struct NewChannelBody {
    token: String,
    #[serde(default)]
    hmac_secret: String,
    #[serde(default)]
    identity_required: bool,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    product: Option<String>,
    #[serde(default)]
    kind: Option<String>,
}

/// Create a widget channel at runtime (admin/service). Takes effect immediately — no restart.
async fn create_channel(
    State(st): State<AppState>,
    axum::Extension(caller): axum::Extension<Caller>,
    Json(b): Json<NewChannelBody>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&caller)?;
    let token = b.token.trim().to_string();
    if token.is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "token is required",
        ));
    }
    if st.store.get_channel(&token).await.is_ok() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "conflict",
            "a channel with that token already exists",
        ));
    }
    let kind = b
        .kind
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "web".into());
    if kind != "web" && kind != "email" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "kind must be \"web\" or \"email\"",
        ));
    }
    let channel = Channel {
        token,
        hmac_secret: b.hmac_secret,
        kind,
        identity_required: b.identity_required,
        label: b.label.filter(|s| !s.is_empty()),
        product: b.product.filter(|s| !s.is_empty()),
    };
    let created = st.store.create_channel(&channel).await?;
    reload_channels(&st).await;
    audit(
        &st,
        &caller,
        "channel.create",
        "channel",
        Some(created.token.clone()),
        created.product.clone(),
    )
    .await;
    Ok((StatusCode::CREATED, Json(channel_meta(&created))))
}

/// Edit a channel's secret / identity requirement / label / product (admin/service).
async fn patch_channel(
    State(st): State<AppState>,
    axum::Extension(caller): axum::Extension<Caller>,
    Path(token): Path<String>,
    Json(patch): Json<type0_core::ChannelPatch>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&caller)?;
    let updated = st.store.update_channel(&token, patch).await?;
    reload_channels(&st).await;
    audit(
        &st,
        &caller,
        "channel.update",
        "channel",
        Some(token.clone()),
        None,
    )
    .await;
    Ok(Json(channel_meta(&updated)))
}

/// Remove a channel (admin/service). Its token stops resolving immediately.
async fn delete_channel(
    State(st): State<AppState>,
    axum::Extension(caller): axum::Extension<Caller>,
    Path(token): Path<String>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&caller)?;
    st.store.delete_channel(&token).await?;
    reload_channels(&st).await;
    audit(
        &st,
        &caller,
        "channel.delete",
        "channel",
        Some(token.clone()),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Turn a title into a URL-safe slug: lowercase, alphanumerics kept, runs of anything else → `-`.
pub(crate) fn slugify(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut dash = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.extend(ch.to_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

#[derive(Deserialize)]
struct ArticleFilterQuery {
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
    /// Admins can list drafts too; default is published-only.
    #[serde(default)]
    include_drafts: bool,
    /// Restrict to one visibility (`public`/`internal`); omit for both.
    #[serde(default)]
    visibility: Option<String>,
}

async fn list_articles(
    State(st): State<AppState>,
    Query(f): Query<ArticleFilterQuery>,
) -> ApiResult<impl IntoResponse> {
    let filter = type0_core::ArticleFilter {
        published_only: !f.include_drafts,
        category: f.category,
        q: f.q,
        limit: f.limit,
        visibility: f.visibility,
    };
    Ok(Json(st.store.list_articles(filter).await?))
}

/// Validate an article visibility value.
fn valid_visibility(v: &str) -> bool {
    v == "public" || v == "internal"
}

/// An article plus its body rendered to safe HTML (`body_html`), so the agent UI can show a
/// readable article, not just the raw-Markdown editor. Same renderer/sanitiser as the public widget.
#[derive(serde::Serialize)]
struct ArticleWithHtml {
    #[serde(flatten)]
    article: type0_core::Article,
    body_html: String,
}

async fn get_article(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<impl IntoResponse> {
    let article = st.store.get_article(id).await?;
    let body_html = crate::markdown::to_html(&article.body);
    Ok(Json(ArticleWithHtml { article, body_html }))
}

#[derive(Deserialize)]
struct NewArticleBody {
    #[serde(default)]
    slug: Option<String>,
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    published: bool,
    #[serde(default)]
    visibility: Option<String>,
}

async fn create_article(
    State(st): State<AppState>,
    axum::Extension(caller): axum::Extension<Caller>,
    Json(b): Json<NewArticleBody>,
) -> ApiResult<impl IntoResponse> {
    if b.title.trim().is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "title is required",
        ));
    }
    let visibility = b.visibility.unwrap_or_else(|| "public".into());
    if !valid_visibility(&visibility) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "visibility must be \"public\" or \"internal\"",
        ));
    }
    let mut slug = b
        .slug
        .filter(|s| !s.trim().is_empty())
        .map(|s| slugify(&s))
        .unwrap_or_else(|| slugify(&b.title));
    if slug.is_empty() {
        slug = format!("article-{}", uuid::Uuid::new_v4().simple());
    }
    if st.store.get_article_by_slug(&slug).await.is_ok() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "conflict",
            "an article with that slug already exists",
        ));
    }
    let article = st
        .store
        .create_article(
            &slug,
            b.title.trim(),
            &b.body,
            b.category.as_deref(),
            b.published,
        )
        .await?;
    // create_article defaults visibility to "public"; apply an explicit internal choice.
    if visibility != "public" {
        let updated = st
            .store
            .update_article(
                article.id,
                type0_core::ArticlePatch {
                    visibility: Some(visibility),
                    ..Default::default()
                },
            )
            .await?;
        audit(
            &st,
            &caller,
            "article.create",
            "article",
            Some(updated.id.to_string()),
            Some(format!("{} ({})", updated.title, updated.slug)),
        )
        .await;
        return Ok((StatusCode::CREATED, Json(updated)));
    }
    audit(
        &st,
        &caller,
        "article.create",
        "article",
        Some(article.id.to_string()),
        Some(format!("{} ({})", article.title, article.slug)),
    )
    .await;
    Ok((StatusCode::CREATED, Json(article)))
}

async fn patch_article(
    State(st): State<AppState>,
    axum::Extension(caller): axum::Extension<Caller>,
    Path(id): Path<i64>,
    Json(mut patch): Json<type0_core::ArticlePatch>,
) -> ApiResult<impl IntoResponse> {
    if let Some(v) = &patch.visibility {
        if !valid_visibility(v) {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable",
                "visibility must be \"public\" or \"internal\"",
            ));
        }
    }
    if let Some(s) = patch.slug.take() {
        let slug = slugify(&s);
        // A slug change must stay unique (allow keeping the article's own slug).
        if let Ok(existing) = st.store.get_article_by_slug(&slug).await {
            if existing.id != id {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "conflict",
                    "an article with that slug already exists",
                ));
            }
        }
        patch.slug = Some(slug);
    }
    let article = st.store.update_article(id, patch).await?;
    audit(
        &st,
        &caller,
        "article.update",
        "article",
        Some(article.id.to_string()),
        Some(format!("{} ({})", article.title, article.slug)),
    )
    .await;
    Ok(Json(article))
}

async fn delete_article(
    State(st): State<AppState>,
    axum::Extension(caller): axum::Extension<Caller>,
    Path(id): Path<i64>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&caller)?;
    // Capture identity before the row is gone, so the audit entry names what was deleted.
    let summary = st
        .store
        .get_article(id)
        .await
        .ok()
        .map(|a| format!("{} ({})", a.title, a.slug));
    st.store.delete_article(id).await?;
    audit(
        &st,
        &caller,
        "article.delete",
        "article",
        Some(id.to_string()),
        summary,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_teams(State(st): State<AppState>) -> ApiResult<impl IntoResponse> {
    Ok(Json(st.store.list_teams().await?))
}

/// Background SLA breach monitor: periodically fires a `sla.breached` event for each conversation that
/// has newly crossed its first-response or resolution target (once per conversation per kind).
fn spawn_sla_monitor(state: AppState, sla: SlaConfig) {
    let interval = sla.check_secs.unwrap_or(60).clamp(10, 3600) as u64;
    let (resp_secs, res_secs) = (sla.response_mins * 60, sla.resolution_mins * 60);
    tracing::info!("SLA monitor on (every {interval}s)");
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(interval));
        loop {
            tick.tick().await;
            let now = time::OffsetDateTime::now_utc().unix_timestamp();
            let breaches = match state.store.sla_unnotified(now, resp_secs, res_secs).await {
                Ok(b) => b,
                Err(e) => {
                    tracing::warn!("SLA monitor query failed: {e}");
                    continue;
                }
            };
            for (cid, kind) in breaches {
                let conv = state.store.get_conversation(cid).await.ok();
                let data = serde_json::json!({
                    "conversation_id": cid, "kind": kind, "conversation": conv,
                });
                state.publish(cid, "sla.breached", None, data);
                if let Err(e) = state.store.mark_sla_notified(cid, &kind).await {
                    tracing::warn!("SLA monitor could not mark {cid} notified: {e}");
                }
            }
        }
    });
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct MetricsQuery {
    days: Option<i64>,
}

/// Desk reporting — aggregate counts plus windowed throughput/latency (any authenticated caller).
/// Operational status for the admin UI / monitoring: how search is running and whether it's degraded
/// (embeddings configured but the provider is unusable or down).
async fn status(State(st): State<AppState>) -> impl IntoResponse {
    Json(serde_json::json!({ "search": st.search_status }))
}

async fn metrics(
    State(st): State<AppState>,
    Query(q): Query<MetricsQuery>,
) -> ApiResult<impl IntoResponse> {
    let days = q.days.unwrap_or(30).clamp(1, 365);
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let mut m = st.store.metrics(now - days * 86_400).await?;
    m.window_days = days;
    if let Some(sla) = &st.sla {
        let (resp, res) = st
            .store
            .sla_breaches(now, sla.response_mins * 60, sla.resolution_mins * 60)
            .await?;
        m.sla_response_breached = Some(resp);
        m.sla_resolution_breached = Some(res);
    }
    Ok(Json(m))
}

#[derive(Deserialize)]
struct NewTeamBody {
    name: String,
}

async fn create_team(
    State(st): State<AppState>,
    axum::Extension(caller): axum::Extension<Caller>,
    Json(b): Json<NewTeamBody>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&caller)?;
    if st.store.get_team_by_name(&b.name).await.is_ok() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "conflict",
            "a team with that name already exists",
        ));
    }
    let team = st.store.create_team(&b.name).await?;
    audit(
        &st,
        &caller,
        "team.create",
        "team",
        Some(team.id.to_string()),
        Some(team.name.clone()),
    )
    .await;
    Ok((StatusCode::CREATED, Json(team)))
}

async fn list_team_members(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<impl IntoResponse> {
    st.store.get_team(id).await?; // 404 if the team is unknown
    Ok(Json(st.store.list_team_members(id).await?))
}

#[derive(Deserialize)]
struct TeamMemberBody {
    agent_id: i64,
}

async fn add_team_member(
    State(st): State<AppState>,
    axum::Extension(caller): axum::Extension<Caller>,
    Path(id): Path<i64>,
    Json(b): Json<TeamMemberBody>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&caller)?;
    st.store.get_team(id).await?;
    st.store.get_agent(b.agent_id).await?; // 404 if agent unknown
    st.store.add_team_member(id, b.agent_id).await?;
    audit(
        &st,
        &caller,
        "team.member_add",
        "team",
        Some(id.to_string()),
        Some(format!("agent {}", b.agent_id)),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_team_member(
    State(st): State<AppState>,
    axum::Extension(caller): axum::Extension<Caller>,
    Path((id, agent_id)): Path<(i64, i64)>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&caller)?;
    st.store.remove_team_member(id, agent_id).await?;
    audit(
        &st,
        &caller,
        "team.member_remove",
        "team",
        Some(id.to_string()),
        Some(format!("agent {agent_id}")),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/audit` — the audit trail (admin / service token only), newest first.
async fn list_audit(
    State(st): State<AppState>,
    axum::Extension(caller): axum::Extension<Caller>,
    Query(f): Query<AuditFilter>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&caller)?;
    Ok(Json(st.store.list_audit(f).await?))
}

/// Gate a mutation to an admin agent or the service token.
pub(crate) fn require_admin(caller: &Caller) -> ApiResult<()> {
    if caller.is_admin() {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "admin or service token required",
        ))
    }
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
    axum::Extension(caller): axum::Extension<Caller>,
    Json(new): Json<NewConversation>,
) -> ApiResult<impl IntoResponse> {
    let conv = st.store.create_conversation(new).await?;
    st.publish(
        conv.id,
        "conversation.created",
        None,
        serde_json::to_value(&conv).unwrap(),
    );
    audit(
        &st,
        &caller,
        "conversation.create",
        "conversation",
        Some(conv.id.to_string()),
        Some(format!("on channel {}", conv.channel)),
    )
    .await;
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
    axum::Extension(caller): axum::Extension<Caller>,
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
    audit(
        &st,
        &caller,
        "conversation.update",
        "conversation",
        Some(conv.id.to_string()),
        Some(format!(
            "status={:?} priority={:?} assignee={}",
            conv.status,
            conv.priority,
            conv.assignee_id
                .map(|a| a.to_string())
                .unwrap_or_else(|| "none".into())
        )),
    )
    .await;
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
    // Agent reply on an email-kind channel → send it as a real email (if SMTP configured).
    mailer::maybe_email_reply(&st, id, &msg).await;
    Ok((StatusCode::CREATED, Json(msg)))
}

pub(crate) fn sse_event(name: &str, id: Option<i64>, data: &serde_json::Value) -> Event {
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
/// Shared SSE builder for a conversation — used by both the Application API and the public (widget)
/// stream. Subscribes before backfilling so nothing is lost (at-least-once; clients dedupe by id).
pub(crate) async fn build_conversation_stream(
    st: &AppState,
    id: i64,
    last_event_id: Option<i64>,
    snapshot: bool,
) -> Sse<impl futures::Stream<Item = Result<Event, Infallible>>> {
    let rx = st.bus.subscribe();
    // On (re)connect, lead with the current conversation state so status/priority/assignee/team
    // changes that happened during a gap are reconciled — message replay only covers messages. Agent
    // streams only (`snapshot`); the widget doesn't need internal routing state.
    let mut snapshot_stream = Vec::new();
    if snapshot {
        if let Ok(conv) = st.store.get_conversation(id).await {
            let data = serde_json::to_value(&conv).unwrap_or_default();
            snapshot_stream.push(Ok(sse_event("conversation.updated", None, &data)));
        }
    }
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
    Sse::new(
        futures::stream::iter(snapshot_stream)
            .chain(backfill_stream)
            .chain(live),
    )
    .keep_alive(KeepAlive::default())
}

pub(crate) fn last_event_id(headers: &HeaderMap) -> Option<i64> {
    headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<i64>().ok())
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AppStreamQuery {
    token: Option<String>,
}

async fn app_stream(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<AppStreamQuery>,
    headers: HeaderMap,
) -> Result<Sse<impl futures::Stream<Item = Result<Event, Infallible>>>, StatusCode> {
    // EventSource can't set headers, so the service/session token may arrive as `?token=`; fall back
    // to a Bearer header. Same resolution as the Application API (service token or agent session).
    let presented = q.token.or_else(|| bearer_token(&headers));
    if auth::resolve_caller(&st, presented.as_deref())
        .await
        .is_none()
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let leid = last_event_id(&headers);
    Ok(build_conversation_stream(&st, id, leid, true).await)
}

#[derive(Debug, Clone)]
pub struct Config {
    pub bind_addr: String,
    pub database_url: String,
    /// Bearer token for the Application API; `None` ⇒ auth disabled (local dev).
    pub api_token: Option<String>,
    /// Outbound webhook subscriptions (incl. the triage hook). From `TYPE0_WEBHOOKS` JSON.
    pub webhooks: Vec<WebhookSubscription>,
    /// Widget channels. From `TYPE0_CHANNELS` JSON.
    pub channels: Vec<Channel>,
    /// Rule-based routing & triage. From `TYPE0_ROUTING` JSON.
    pub routing: RoutingConfig,
    /// Agent session lifetime in seconds. From `TYPE0_SESSION_TTL_SECS` (default 7 days).
    pub session_ttl_secs: i64,
    /// Optional SMTP sender for outbound email. From `TYPE0_SMTP` JSON.
    pub smtp: Option<SmtpConfig>,
    /// Optional SLA targets for breach reporting. From `TYPE0_SLA` JSON.
    pub sla: Option<SlaConfig>,
    /// Optional self-health collector (type0's own 5xx / slow responses → internal Problems). From
    /// `TYPE0_SELF_HEALTH` JSON.
    pub self_health: Option<SelfHealthConfig>,
    /// Optional embedding provider for semantic search. From `TYPE0_EMBEDDINGS` JSON.
    pub embeddings: Option<embeddings::EmbeddingConfig>,
    /// Optional first-admin bootstrap, `"email:password:Name"` (`TYPE0_SEED_AGENT`). Created as an
    /// `admin` on boot if that email has no agent yet; otherwise ignored.
    pub seed_agent: Option<(String, String, String)>,
}

/// Parse `TYPE0_SEED_AGENT="email:password:Display Name"` (name may contain colons/spaces).
fn parse_seed_agent(raw: &str) -> Option<(String, String, String)> {
    let mut it = raw.splitn(3, ':');
    let email = it.next()?.trim().to_string();
    let password = it.next()?.to_string();
    let name = it.next().unwrap_or("Admin").trim().to_string();
    if email.is_empty() || password.is_empty() {
        return None;
    }
    Some((
        email,
        password,
        if name.is_empty() {
            "Admin".into()
        } else {
            name
        },
    ))
}

fn default_bind_addr() -> String {
    "0.0.0.0:4000".into()
}
fn default_database_url() -> String {
    "postgres://type0:type0@localhost/type0".into()
}
fn default_session_ttl() -> i64 {
    DEFAULT_SESSION_TTL_SECS
}

/// The file-loadable shape of [`Config`] (TOML via figment). Channels/routing/webhooks are native
/// TOML here (arrays of tables / tables), not JSON strings. Every field has a default so a missing
/// or partial file still deserializes.
#[derive(serde::Deserialize)]
struct FileConfig {
    #[serde(default = "default_bind_addr")]
    bind_addr: String,
    #[serde(default = "default_database_url")]
    database_url: String,
    #[serde(default)]
    api_token: Option<String>,
    /// `"email:password:Name"` — parsed the same as the env var.
    #[serde(default)]
    seed_agent: Option<String>,
    #[serde(default = "default_session_ttl")]
    session_ttl_secs: i64,
    #[serde(default)]
    channels: Vec<Channel>,
    #[serde(default)]
    routing: RoutingConfig,
    #[serde(default)]
    webhooks: Vec<WebhookSubscription>,
    #[serde(default)]
    smtp: Option<SmtpConfig>,
    #[serde(default)]
    sla: Option<SlaConfig>,
    #[serde(default)]
    self_health: Option<SelfHealthConfig>,
    #[serde(default)]
    embeddings: Option<embeddings::EmbeddingConfig>,
}

impl Default for FileConfig {
    fn default() -> Self {
        FileConfig {
            bind_addr: default_bind_addr(),
            database_url: default_database_url(),
            api_token: None,
            seed_agent: None,
            session_ttl_secs: default_session_ttl(),
            channels: Vec::new(),
            routing: RoutingConfig::default(),
            webhooks: Vec::new(),
            smtp: None,
            sla: None,
            self_health: None,
            embeddings: None,
        }
    }
}

fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|s| !s.is_empty())
}

impl Config {
    /// Load configuration from a TOML file (`TYPE0_CONFIG`, default `type0.toml`), then let `TYPE0_*`
    /// environment variables override each field. A missing file is fine (defaults apply); a present
    /// but malformed file is logged and ignored. This keeps the env-only setup working while allowing
    /// a file to hold the structured bits (channels, routing, webhooks).
    pub fn load() -> Self {
        use figment::providers::{Format, Toml};
        let path = std::env::var("TYPE0_CONFIG").unwrap_or_else(|_| "type0.toml".into());
        let present = std::path::Path::new(&path).exists();
        let file: FileConfig = figment::Figment::new()
            .merge(Toml::file(&path))
            .extract()
            .unwrap_or_else(|e| {
                if present {
                    tracing::error!("failed to parse config file {path}: {e} — using defaults");
                }
                FileConfig::default()
            });
        if present {
            tracing::info!("loaded config from {path} (TYPE0_* env vars override)");
        }

        // env overrides (a present env var wins over the file value).
        let api_token = match std::env::var("TYPE0_API_TOKEN") {
            Ok(v) => Some(v).filter(|s| !s.is_empty()),
            Err(_) => file.api_token.filter(|s| !s.is_empty()),
        };
        let channels = match std::env::var("TYPE0_CHANNELS") {
            Ok(j) => serde_json::from_str(&j).unwrap_or_else(|e| {
                tracing::error!("invalid TYPE0_CHANNELS JSON: {e} — keeping file value");
                file.channels
            }),
            Err(_) => file.channels,
        };
        let routing = match std::env::var("TYPE0_ROUTING") {
            Ok(j) => routing::parse(&j),
            Err(_) => file.routing,
        };
        let webhooks = match std::env::var("TYPE0_WEBHOOKS") {
            Ok(j) => webhook::parse_subscriptions(&j),
            Err(_) => file.webhooks,
        };
        let smtp = match std::env::var("TYPE0_SMTP") {
            Ok(j) => serde_json::from_str(&j).unwrap_or_else(|e| {
                tracing::error!("invalid TYPE0_SMTP JSON: {e} — keeping file value");
                file.smtp
            }),
            Err(_) => file.smtp,
        };
        let sla = match std::env::var("TYPE0_SLA") {
            Ok(j) => serde_json::from_str(&j).unwrap_or_else(|e| {
                tracing::error!("invalid TYPE0_SLA JSON: {e} — keeping file value");
                file.sla
            }),
            Err(_) => file.sla,
        };
        let self_health = match std::env::var("TYPE0_SELF_HEALTH") {
            Ok(j) => serde_json::from_str(&j).unwrap_or_else(|e| {
                tracing::error!("invalid TYPE0_SELF_HEALTH JSON: {e} — keeping file value");
                file.self_health
            }),
            Err(_) => file.self_health,
        };
        let embeddings = match std::env::var("TYPE0_EMBEDDINGS") {
            Ok(j) => serde_json::from_str(&j).unwrap_or_else(|e| {
                tracing::error!("invalid TYPE0_EMBEDDINGS JSON: {e} — keeping file value");
                file.embeddings
            }),
            Err(_) => file.embeddings,
        };
        let seed_agent = env_nonempty("TYPE0_SEED_AGENT")
            .or(file.seed_agent)
            .as_deref()
            .and_then(parse_seed_agent);

        Config {
            bind_addr: env_nonempty("TYPE0_BIND_ADDR").unwrap_or(file.bind_addr),
            database_url: env_nonempty("TYPE0_DATABASE_URL").unwrap_or(file.database_url),
            api_token,
            webhooks,
            channels,
            routing,
            session_ttl_secs: env_nonempty("TYPE0_SESSION_TTL_SECS")
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|n| *n > 0)
                .unwrap_or(file.session_ttl_secs),
            smtp,
            sla,
            self_health,
            embeddings,
            seed_agent,
        }
    }

    /// Backwards-compatible alias; configuration now also reads a file. See [`Config::load`].
    pub fn from_env() -> Self {
        Self::load()
    }
}

/// Boot the store and serve. Thin `main.rs` just calls this.
pub async fn run(cfg: Config) -> Result<(), Box<dyn std::error::Error>> {
    let store = type0_store::connect(&cfg.database_url).await?;
    let mut state = AppState::new(store);
    state.api_token = cfg.api_token.clone();
    state.routing = cfg.routing.clone();
    state.session_ttl_secs = cfg.session_ttl_secs;

    // id0 (shared sign-in): when ID0_JWKS_URL / ID0_JWKS_JSON is set, build the JWKS
    // verifier once at boot so type0 ALSO accepts id0 bearer tokens (and /enter works).
    // Off by default — service-token / agent-session auth only.
    if let Some(id0cfg) = id0::Id0Config::from_env() {
        match id0::Verifier::from_config(&id0cfg).await {
            Ok(v) => {
                tracing::info!("id0 client enabled: accepting id0 bearer tokens (shared sign-in)");
                state.id0 = Some(Arc::new(v));
            }
            Err(e) => return Err(format!("id0 configured but JWKS unusable: {e}").into()),
        }
    }
    state.sla = cfg.sla.clone();
    if let Some(sla) = &cfg.sla {
        spawn_sla_monitor(state.clone(), sla.clone());
    }
    state.self_health = cfg.self_health.clone();
    if state.self_health.is_some() {
        tracing::info!("self-health collector on — type0's own 5xx/slow responses raise Problems");
    }
    if let Some(ec) = &cfg.embeddings {
        match ec.build() {
            Some(e) => {
                // Probe availability once at boot so an unreachable/misconfigured endpoint routes to
                // lexical search for the session, instead of failing (and timing out) on every query.
                let probe = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    e.embed(&["ok".to_string()]),
                )
                .await;
                match probe {
                    Ok(Ok(_)) => {
                        tracing::info!("semantic search enabled (embeddings: {})", e.name());
                        state.embedder = Some(e);
                        state.search_status = SearchStatus::semantic();
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(
                            "embeddings provider '{}' failed its probe ({err}) — semantic search disabled, using lexical (BM25)",
                            ec.provider
                        );
                        state.search_status = SearchStatus::degraded(format!(
                            "embeddings provider '{}' unavailable: {err}",
                            ec.provider
                        ));
                    }
                    Err(_) => {
                        tracing::warn!(
                            "embeddings provider '{}' timed out on probe — semantic search disabled, using lexical (BM25)",
                            ec.provider
                        );
                        state.search_status = SearchStatus::degraded(format!(
                            "embeddings provider '{}' unavailable: probe timed out",
                            ec.provider
                        ));
                    }
                }
            }
            None => {
                tracing::info!(
                    "embeddings provider '{}' not usable — search stays lexical (BM25)",
                    ec.provider
                );
                state.search_status = SearchStatus::degraded(format!(
                    "embeddings provider '{}' is misconfigured (check provider/base_url/key)",
                    ec.provider
                ));
            }
        }
    }
    if let Some(smtp) = &cfg.smtp {
        match mailer::Mailer::from_config(smtp) {
            Ok(m) => {
                tracing::info!(
                    "SMTP configured ({}:{}) — email-kind channels send replies",
                    smtp.host,
                    smtp.port
                );
                state.mailer = Some(Arc::new(m));
            }
            Err(e) => tracing::error!("invalid SMTP config, email sending disabled: {e}"),
        }
    }

    // Channels: config-defined ones seed the store (only if that token is absent), then the store is
    // the source of truth. Runtime CRUD edits the store + the in-memory cache.
    for ch in &cfg.channels {
        if state.store.get_channel(&ch.token).await.is_err() {
            if let Err(e) = state.store.create_channel(ch).await {
                tracing::error!("could not seed channel {}: {e}", ch.token);
            }
        }
    }
    match state.store.list_channels().await {
        Ok(channels) => {
            tracing::info!("{} channel(s) active", channels.len());
            state.set_channels(channels);
        }
        Err(e) => tracing::error!("could not load channels: {e}"),
    }
    if state.api_token.is_none() {
        tracing::warn!("TYPE0_API_TOKEN unset — Application API is unauthenticated (dev mode)");
    }

    // Bootstrap the first admin agent if requested and absent.
    if let Some((email, password, name)) = &cfg.seed_agent {
        match state.store.agent_auth(email).await {
            Ok(_) => tracing::info!("seed agent {email} already exists — skipping"),
            Err(_) => match type0_auth::hash_password(password) {
                Ok(hash) => match state.store.create_agent(email, name, &hash, "admin").await {
                    Ok(a) => tracing::info!("seeded admin agent {} (#{})", a.email, a.id),
                    Err(e) => tracing::error!("could not seed agent: {e}"),
                },
                Err(e) => tracing::error!("could not hash seed-agent password: {e}"),
            },
        }
    }
    if state.store.count_agents().await.unwrap_or(0) == 0 {
        tracing::warn!(
            "no agents exist — set TYPE0_SEED_AGENT=\"email:password:Name\" to create the first admin, or POST /api/v1/agents with the service token"
        );
    }

    // Outbound webhook dispatcher consumes the same bus the SSE streams do.
    webhook::spawn_dispatcher(state.bus.subscribe(), cfg.webhooks.clone());

    // Periodically purge expired sessions (hourly).
    auth::spawn_session_cleanup(state.store.clone());

    let app = router(state.clone()).layer(middleware::from_fn_with_state(state, access_log));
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

    /// Serialize DB tests within this binary: they share one throwaway Postgres and each truncates
    /// it on entry, so they must not run concurrently. An async-aware mutex so the guard may be held
    /// across `.await` (clippy's `await_holding_lock`).
    fn db_lock() -> &'static tokio::sync::Mutex<()> {
        static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
        LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
    }

    /// Connect to the throwaway Postgres named by `DATABASE_URL`, reset every app table, and hold a
    /// process-wide lock for the duration of the test. Returns `None` (so the caller early-returns and
    /// the test is skipped) when `DATABASE_URL` is unset — keeping `cargo test` green with no DB.
    async fn test_store() -> Option<(Arc<dyn Store>, tokio::sync::MutexGuard<'static, ()>)> {
        let url = std::env::var("DATABASE_URL").ok()?;
        let guard = db_lock().lock().await;
        let store = type0_store::connect(&url).await.unwrap();
        let pool = sqlx::postgres::PgPool::connect(&url).await.unwrap();
        sqlx::raw_sql(
            "TRUNCATE messages, conversations, contacts, contact_channels, agents, sessions, \
             teams, team_members, articles, channels, audit_log, problems, problem_contacts, \
             signals, problem_updates, login_attempts RESTART IDENTITY",
        )
        .execute(&pool)
        .await
        .unwrap();
        Some((store, guard))
    }

    /// Build the router over a fresh Postgres store, or `None` when `DATABASE_URL` is unset. The
    /// returned guard keeps the DB lock for the test's lifetime.
    async fn test_app() -> Option<(Router, tokio::sync::MutexGuard<'static, ()>)> {
        let (store, guard) = test_store().await?;
        Some((router(AppState::new(store)), guard))
    }

    #[tokio::test]
    #[ignore]
    async fn health_ok() {
        let Some((app, _guard)) = test_app().await else {
            return;
        };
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
    #[ignore]
    async fn create_and_list_conversation() {
        let Some((app, _guard)) = test_app().await else {
            return;
        };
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

    #[tokio::test]
    #[ignore]
    async fn bearer_auth_enforced() {
        let Some((store, _guard)) = test_store().await else {
            return;
        };
        let mut state = AppState::new(store);
        state.api_token = Some("secret-token".into());
        let app = router(state);

        let req = |auth: Option<&str>| {
            let mut b = Request::builder().uri("/api/v1/conversations");
            if let Some(a) = auth {
                b = b.header("authorization", a);
            }
            b.body(Body::empty()).unwrap()
        };

        // Missing / wrong token → 401; correct → 200; health stays open.
        assert_eq!(
            app.clone().oneshot(req(None)).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            app.clone()
                .oneshot(req(Some("Bearer nope")))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            app.clone()
                .oneshot(req(Some("Bearer secret-token")))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            app.oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap()
            )
            .await
            .unwrap()
            .status(),
            StatusCode::OK
        );
    }

    async fn json_body(res: axum::response::Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
    }

    #[tokio::test]
    #[ignore]
    async fn agent_login_me_and_assignment() {
        let Some((store, _guard)) = test_store().await else {
            return;
        };
        // Seed an admin agent directly in the store.
        let hash = type0_auth::hash_password("pw").unwrap();
        let agent = store
            .create_agent("ann@desk.test", "Ann", &hash, "admin")
            .await
            .unwrap();
        let mut state = AppState::new(store);
        state.api_token = Some("svc".into());
        let app = router(state);

        let post = |uri: &str, auth: Option<&str>, body: &str| {
            let mut b = Request::builder()
                .method("POST")
                .uri(uri.to_string())
                .header("content-type", "application/json");
            if let Some(a) = auth {
                b = b.header("authorization", a);
            }
            b.body(Body::from(body.to_string())).unwrap()
        };

        // Wrong password → 401.
        let res = app
            .clone()
            .oneshot(post(
                "/auth/login",
                None,
                r#"{"email":"ann@desk.test","password":"nope"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

        // Correct login → session token.
        let res = app
            .clone()
            .oneshot(post(
                "/auth/login",
                None,
                r#"{"email":"ann@desk.test","password":"pw"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);
        let body = json_body(res).await;
        let token = body["token"].as_str().unwrap().to_string();
        let bearer = format!("Bearer {token}");

        // /me resolves the session to the agent; the service token is not a person (403).
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/me")
                    .header("authorization", &bearer)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(json_body(res).await["name"], "Ann");

        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/me")
                    .header("authorization", "Bearer svc")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN);

        // Seed a contact + conversation with the service token.
        let res = app
            .clone()
            .oneshot(post(
                "/api/v1/contacts",
                Some("Bearer svc"),
                r#"{"identifier":"u","name":"U"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);
        let res = app
            .clone()
            .oneshot(post(
                "/api/v1/conversations",
                Some("Bearer svc"),
                r#"{"channel":"ch_care0","contact_id":1}"#,
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);

        // Self-assign as the agent, then unassign with an explicit null.
        let patch = |body: &str| {
            Request::builder()
                .method("PATCH")
                .uri("/api/v1/conversations/1")
                .header("content-type", "application/json")
                .header("authorization", &bearer)
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let res = app
            .clone()
            .oneshot(patch(&format!(r#"{{"assignee_id":{}}}"#, agent.id)))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(json_body(res).await["assignee_id"], agent.id);

        let res = app
            .clone()
            .oneshot(patch(r#"{"assignee_id":null}"#))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert!(json_body(res).await["assignee_id"].is_null());
    }

    #[tokio::test]
    #[ignore]
    async fn routing_triages_incoming_message() {
        let Some((store, _guard)) = test_store().await else {
            return;
        };
        // A team with one active member.
        let hash = type0_auth::hash_password("pw").unwrap();
        let ann = store
            .create_agent("ann@desk.test", "Ann", &hash, "agent")
            .await
            .unwrap();
        let billing = store.create_team("billing").await.unwrap();
        store.add_team_member(billing.id, ann.id).await.unwrap();

        let mut state = AppState::new(store);
        state.set_channels(vec![Channel {
            token: "ch_care0".into(),
            hmac_secret: String::new(),
            kind: "web".into(),
            identity_required: false,
            label: None,
            product: Some("care0".into()),
        }]);
        // A keyword rule: "refund" ⇒ billing team + urgent (P1), with auto-assign on.
        state.routing = routing::parse(
            r#"{"auto_assign":true,"rules":[
                 {"match":{"any_keyword":["refund","chargeback"]},"set":{"team":"billing","priority":"urgent"}}
               ]}"#,
        );
        let app = router(state);

        let post = |uri: String, body: &str| {
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };

        // Public: contact → conversation → incoming message mentioning a refund.
        let res = app
            .clone()
            .oneshot(post(
                "/api/public/v1/channels/ch_care0/contacts".into(),
                r#"{"name":"U"}"#,
            ))
            .await
            .unwrap();
        let src = json_body(res).await["source_id"]
            .as_str()
            .unwrap()
            .to_string();

        let res = app
            .clone()
            .oneshot(post(
                format!("/api/public/v1/channels/ch_care0/contacts/{src}/conversations"),
                "",
            ))
            .await
            .unwrap();
        let cid = json_body(res).await["id"].as_i64().unwrap();

        // Before the keyword arrives: untriaged (no team/assignee, priority none).
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/conversations/{cid}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let before = json_body(res).await;
        assert!(before["team_id"].is_null());
        assert_eq!(before["priority"], "none");

        let res = app
            .clone()
            .oneshot(post(
                format!(
                    "/api/public/v1/channels/ch_care0/contacts/{src}/conversations/{cid}/messages"
                ),
                r#"{"content":"I need a REFUND on my last invoice"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);

        // After: routed to billing, raised to urgent, auto-assigned to Ann, opened.
        let res = app
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/conversations/{cid}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let after = json_body(res).await;
        assert_eq!(after["team_id"], billing.id);
        assert_eq!(after["priority"], "urgent");
        assert_eq!(after["assignee_id"], ann.id);
        assert_eq!(after["status"], "open");
    }

    async fn login_token(app: &Router) -> String {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"email":"ann@desk.test","password":"pw"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);
        json_body(res).await["token"].as_str().unwrap().to_string()
    }
    async fn me_status(app: &Router, token: &str) -> StatusCode {
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/me")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    #[ignore]
    async fn session_refresh_rotates_the_token() {
        let Some((store, _guard)) = test_store().await else {
            return;
        };
        let hash = type0_auth::hash_password("pw").unwrap();
        store
            .create_agent("ann@desk.test", "Ann", &hash, "agent")
            .await
            .unwrap();
        let mut state = AppState::new(store);
        state.api_token = Some("svc".into());
        let app = router(state);

        let t1 = login_token(&app).await;
        assert_eq!(me_status(&app, &t1).await, StatusCode::OK);

        // Rotate: new token works, old token is revoked.
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/auth/refresh")
                    .header("authorization", format!("Bearer {t1}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);
        let t2 = json_body(res).await["token"].as_str().unwrap().to_string();
        assert_ne!(t1, t2);
        assert_eq!(me_status(&app, &t2).await, StatusCode::OK);
        assert_eq!(me_status(&app, &t1).await, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    #[ignore]
    async fn expired_session_is_rejected() {
        let Some((store, _guard)) = test_store().await else {
            return;
        };
        let hash = type0_auth::hash_password("pw").unwrap();
        store
            .create_agent("ann@desk.test", "Ann", &hash, "agent")
            .await
            .unwrap();
        let mut state = AppState::new(store);
        state.api_token = Some("svc".into());
        state.session_ttl_secs = -1; // sessions are born already expired
        let app = router(state);

        let token = login_token(&app).await;
        assert_eq!(me_status(&app, &token).await, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    #[ignore]
    async fn article_visibility_gates_public() {
        let Some((store, _guard)) = test_store().await else {
            return;
        };
        let mut state = AppState::new(store);
        state.api_token = Some("svc".into());
        let app = router(state);

        let svc_post = |uri: &str, body: &str| {
            Request::builder()
                .method("POST")
                .uri(uri.to_string())
                .header("content-type", "application/json")
                .header("authorization", "Bearer svc")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let public_get = |uri: &str| {
            app.clone().oneshot(
                Request::builder()
                    .uri(uri.to_string())
                    .body(Body::empty())
                    .unwrap(),
            )
        };
        let admin_get = |uri: &str| {
            app.clone().oneshot(
                Request::builder()
                    .uri(uri.to_string())
                    .header("authorization", "Bearer svc")
                    .body(Body::empty())
                    .unwrap(),
            )
        };

        // An internal, published article.
        let res = app
            .clone()
            .oneshot(svc_post(
                "/api/v1/articles",
                r#"{"title":"How routing works","body":"internals","published":true,"visibility":"internal"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);
        assert_eq!(json_body(res).await["visibility"], "internal");

        // Invisible to the public API (list + by-slug).
        let res = public_get("/api/public/v1/help/articles").await.unwrap();
        assert_eq!(json_body(res).await.as_array().unwrap().len(), 0);
        assert_eq!(
            public_get("/api/public/v1/help/articles/how-routing-works")
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        // Visible to agents (admin list, filtered to internal).
        let res = admin_get("/api/v1/articles?visibility=internal")
            .await
            .unwrap();
        assert_eq!(json_body(res).await.as_array().unwrap().len(), 1);

        // A public published article shows up publicly.
        app.clone()
            .oneshot(svc_post(
                "/api/v1/articles",
                r#"{"title":"Reset password","body":"forgot link","published":true}"#,
            ))
            .await
            .unwrap();
        let res = public_get("/api/public/v1/help/articles").await.unwrap();
        assert_eq!(json_body(res).await.as_array().unwrap().len(), 1);

        // Invalid visibility rejected.
        assert_eq!(
            app.clone()
                .oneshot(svc_post(
                    "/api/v1/articles",
                    r#"{"title":"x","visibility":"secret"}"#
                ))
                .await
                .unwrap()
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }

    #[tokio::test]
    #[ignore]
    async fn kb_publish_gate_and_public_search() {
        let Some((store, _guard)) = test_store().await else {
            return;
        };
        let mut state = AppState::new(store);
        state.api_token = Some("svc".into());
        let app = router(state);

        let svc_post = |uri: &str, body: &str| {
            Request::builder()
                .method("POST")
                .uri(uri.to_string())
                .header("content-type", "application/json")
                .header("authorization", "Bearer svc")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let public_get = |uri: &str| {
            app.clone().oneshot(
                Request::builder()
                    .uri(uri.to_string())
                    .body(Body::empty())
                    .unwrap(),
            )
        };

        // Create as a draft; slug derived from the title.
        let res = app
            .clone()
            .oneshot(svc_post(
                "/api/v1/articles",
                r#"{"title":"Reset Your Password","body":"Use the forgot-password link."}"#,
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);
        let created = json_body(res).await;
        let id = created["id"].as_i64().unwrap();
        assert_eq!(created["slug"], "reset-your-password");
        assert_eq!(created["published"], false);

        // Draft is invisible publicly.
        let res = public_get("/api/public/v1/help/articles?q=password")
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(json_body(res).await.as_array().unwrap().len(), 0);
        assert_eq!(
            public_get("/api/public/v1/help/articles/reset-your-password")
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );

        // Publish it.
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("/api/v1/articles/{id}"))
                    .header("content-type", "application/json")
                    .header("authorization", "Bearer svc")
                    .body(Body::from(r#"{"published":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        // Now publicly searchable and fetchable by slug.
        let res = public_get("/api/public/v1/help/articles?q=PASSWORD")
            .await
            .unwrap();
        assert_eq!(json_body(res).await.as_array().unwrap().len(), 1);
        let res = public_get("/api/public/v1/help/articles/reset-your-password")
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(json_body(res).await["title"], "Reset Your Password");
    }

    #[tokio::test]
    #[ignore]
    async fn triage_suggests_articles_once() {
        let Some((store, _guard)) = test_store().await else {
            return;
        };
        store
            .create_article(
                "reset-password",
                "Reset your password",
                "Use the forgot-password link on the login screen.",
                Some("account"),
                true,
            )
            .await
            .unwrap();
        // A team with a member so auto_assign claims the conversation — this used to SUPPRESS
        // suggestions (the bug being fixed): suggestion must still fire on an auto-assigned ticket.
        let hash = type0_auth::hash_password("pw").unwrap();
        let agent = store
            .create_agent("a@x", "Ann", &hash, "agent")
            .await
            .unwrap();
        let team = store.create_team("t1").await.unwrap();
        store.add_team_member(team.id, agent.id).await.unwrap();

        let mut state = AppState::new(store);
        state.set_channels(vec![Channel {
            token: "ch".into(),
            hmac_secret: String::new(),
            kind: "web".into(),
            identity_required: false,
            label: None,
            product: None,
        }]);
        state.routing =
            routing::parse(r#"{"suggest_articles":true,"auto_assign":true,"default_team":"t1"}"#);
        let app = router(state);

        let post = |uri: String, body: &str| {
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let msgs = |cid: i64| {
            app.clone().oneshot(
                Request::builder()
                    .uri(format!("/api/v1/conversations/{cid}/messages"))
                    .body(Body::empty())
                    .unwrap(),
            )
        };

        let res = app
            .clone()
            .oneshot(post("/api/public/v1/channels/ch/contacts".into(), "{}"))
            .await
            .unwrap();
        let src = json_body(res).await["source_id"]
            .as_str()
            .unwrap()
            .to_string();
        let res = app
            .clone()
            .oneshot(post(
                format!("/api/public/v1/channels/ch/contacts/{src}/conversations"),
                "",
            ))
            .await
            .unwrap();
        let cid = json_body(res).await["id"].as_i64().unwrap();

        // First incoming message that mentions a known topic → one activity suggestion.
        app.clone()
            .oneshot(post(
                format!("/api/public/v1/channels/ch/contacts/{src}/conversations/{cid}/messages"),
                r#"{"content":"I forgot my password and need to reset it"}"#,
            ))
            .await
            .unwrap();
        // The conversation was auto-assigned to the team member …
        let conv = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/conversations/{cid}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            json_body(conv).await["assignee_id"],
            agent.id,
            "auto-assigned"
        );

        // … and the suggestion STILL fired (the bug: auto-assign used to suppress it).
        let after1 = json_body(msgs(cid).await.unwrap()).await;
        let rows1 = after1.as_array().unwrap();
        let activities1 = rows1.iter().filter(|m| m["type"] == "activity").count();
        assert_eq!(activities1, 1, "exactly one suggestion activity");
        assert!(rows1.iter().any(|m| m["type"] == "activity"
            && m["content"]
                .as_str()
                .unwrap()
                .contains("Reset your password")));

        // A second incoming must NOT re-suggest (already answered).
        app.clone()
            .oneshot(post(
                format!("/api/public/v1/channels/ch/contacts/{src}/conversations/{cid}/messages"),
                r#"{"content":"still stuck on the password thing"}"#,
            ))
            .await
            .unwrap();
        let after2 = json_body(msgs(cid).await.unwrap()).await;
        let activities2 = after2
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["type"] == "activity")
            .count();
        assert_eq!(activities2, 1, "no duplicate suggestion on later messages");
    }

    #[tokio::test]
    #[ignore]
    async fn channel_crud_takes_effect_at_runtime() {
        let Some((store, _guard)) = test_store().await else {
            return;
        };
        let mut state = AppState::new(store);
        state.api_token = Some("svc".into());
        let app = router(state);

        let svc = |method: &str, uri: &str, body: &str| {
            let mut b = Request::builder()
                .method(method)
                .uri(uri.to_string())
                .header("authorization", "Bearer svc");
            if !body.is_empty() {
                b = b.header("content-type", "application/json");
            }
            b.body(Body::from(body.to_string())).unwrap()
        };
        let public_contact = |token: &str| {
            app.clone().oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/public/v1/channels/{token}/contacts"))
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
        };

        // Unknown channel ⇒ public API 404.
        assert_eq!(
            public_contact("ch_new").await.unwrap().status(),
            StatusCode::NOT_FOUND
        );

        // Create it at runtime (no restart).
        let res = app
            .clone()
            .oneshot(svc(
                "POST",
                "/api/v1/channels",
                r#"{"token":"ch_new","product":"myapp","label":"Web"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);
        // Duplicate ⇒ 409.
        assert_eq!(
            app.clone()
                .oneshot(svc("POST", "/api/v1/channels", r#"{"token":"ch_new"}"#))
                .await
                .unwrap()
                .status(),
            StatusCode::CONFLICT
        );

        // Directory shows it, and the public API now resolves it immediately.
        let dir = json_body(
            app.clone()
                .oneshot(svc("GET", "/api/v1/channels", ""))
                .await
                .unwrap(),
        )
        .await;
        assert!(dir
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["token"] == "ch_new"));
        assert_eq!(
            public_contact("ch_new").await.unwrap().status(),
            StatusCode::CREATED
        );

        // Delete it ⇒ the token stops resolving.
        assert_eq!(
            app.clone()
                .oneshot(svc("DELETE", "/api/v1/channels/ch_new", ""))
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            public_contact("ch_new").await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    #[ignore]
    async fn metrics_endpoint() {
        let Some((store, _guard)) = test_store().await else {
            return;
        };
        store.create_contact(None, None, None).await.unwrap();
        store
            .create_conversation(NewConversation {
                channel: "web".into(),
                contact_id: 1,
                priority: None,
            })
            .await
            .unwrap();
        let mut state = AppState::new(store);
        state.api_token = Some("svc".into());
        state.sla = Some(SlaConfig {
            response_mins: 60,
            resolution_mins: 480,
            check_secs: None,
        });
        let app = router(state);

        // Requires auth.
        assert_eq!(
            app.clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/v1/metrics")
                        .body(Body::empty())
                        .unwrap()
                )
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );

        let res = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/metrics?days=7")
                    .header("authorization", "Bearer svc")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let m = json_body(res).await;
        assert_eq!(m["window_days"], 7);
        assert_eq!(m["open"], 1);
        assert_eq!(m["created"], 1);
        // SLA fields present when configured; the fresh conversation isn't breaching yet.
        assert_eq!(m["sla_response_breached"], 0);
        assert_eq!(m["sla_resolution_breached"], 0);
    }

    #[tokio::test]
    #[ignore]
    async fn csat_submit_and_metrics() {
        let Some((store, _guard)) = test_store().await else {
            return;
        };
        let mut state = AppState::new(store);
        state.api_token = Some("svc".into());
        state.set_channels(vec![Channel {
            token: "ch".into(),
            hmac_secret: String::new(),
            kind: "web".into(),
            identity_required: false,
            label: None,
            product: None,
        }]);
        let app = router(state);

        let ppost = |uri: String, body: &str| {
            app.clone().oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
        };
        let src = json_body(
            ppost("/api/public/v1/channels/ch/contacts".into(), "{}")
                .await
                .unwrap(),
        )
        .await["source_id"]
            .as_str()
            .unwrap()
            .to_string();
        let cid = json_body(
            ppost(
                format!("/api/public/v1/channels/ch/contacts/{src}/conversations"),
                "",
            )
            .await
            .unwrap(),
        )
        .await["id"]
            .as_i64()
            .unwrap();
        let csat_uri =
            format!("/api/public/v1/channels/ch/contacts/{src}/conversations/{cid}/csat");

        // Out-of-range score rejected.
        assert_eq!(
            ppost(csat_uri.clone(), r#"{"score":6}"#)
                .await
                .unwrap()
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        // Valid rating accepted.
        assert_eq!(
            ppost(csat_uri, r#"{"score":5,"comment":"great"}"#)
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT
        );

        // Reflected on the conversation and in metrics.
        let conv = json_body(
            app.clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1/conversations/{cid}"))
                        .header("authorization", "Bearer svc")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(conv["csat_score"], 5);
        let m = json_body(
            app.oneshot(
                Request::builder()
                    .uri("/api/v1/metrics")
                    .header("authorization", "Bearer svc")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(m["csat_count"], 1);
        assert_eq!(m["csat_satisfied"], 1);
        assert_eq!(m["csat_avg"], 5.0);
    }

    #[tokio::test]
    #[ignore]
    async fn email_intake_creates_and_threads() {
        let Some((store, _guard)) = test_store().await else {
            return;
        };
        let mut state = AppState::new(store);
        state.api_token = Some("svc".into());
        state.set_channels(vec![Channel {
            token: "ch_email".into(),
            hmac_secret: String::new(),
            kind: "email".into(),
            identity_required: false,
            label: Some("Support inbox".into()),
            product: Some("care0".into()),
        }]);
        let app = router(state);

        let intake = |body: &str| {
            app.clone().oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/intake/email")
                    .header("content-type", "application/json")
                    .header("authorization", "Bearer svc")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
        };
        let convs = || {
            app.clone().oneshot(
                Request::builder()
                    .uri("/api/v1/conversations")
                    .header("authorization", "Bearer svc")
                    .body(Body::empty())
                    .unwrap(),
            )
        };

        // First email from Jane → new conversation.
        let r = intake(r#"{"channel":"ch_email","from":"jane@x.org","from_name":"Jane","subject":"Locked out","text":"I cannot log in"}"#)
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::CREATED);
        let first = json_body(r).await;
        assert_eq!(first["new_conversation"], true);
        let cid = first["conversation_id"].as_i64().unwrap();

        // Second email from Jane → threads onto the same conversation.
        let r = intake(r#"{"channel":"ch_email","from":"jane@x.org","text":"still stuck"}"#)
            .await
            .unwrap();
        let second = json_body(r).await;
        assert_eq!(second["new_conversation"], false);
        assert_eq!(second["conversation_id"].as_i64().unwrap(), cid);

        // A different sender → a separate conversation.
        let r = intake(r#"{"channel":"ch_email","from":"sam@y.org","text":"different issue"}"#)
            .await
            .unwrap();
        assert_eq!(json_body(r).await["new_conversation"], true);

        // Two conversations total; Jane's carries her email + both messages.
        let list = json_body(convs().await.unwrap()).await;
        let rows = list.as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let jane = rows.iter().find(|c| c["id"].as_i64() == Some(cid)).unwrap();
        assert_eq!(jane["channel"], "ch_email");
        assert_eq!(jane["contact"]["email"], "jane@x.org");

        let msgs = json_body(
            app.clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1/conversations/{cid}/messages"))
                        .header("authorization", "Bearer svc")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap(),
        )
        .await;
        let incoming = msgs
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["type"] == "incoming")
            .count();
        assert_eq!(incoming, 2, "both of Jane's emails on one thread");
        // Subject preserved on the opening message.
        assert!(msgs.as_array().unwrap()[0]["content"]
            .as_str()
            .unwrap()
            .contains("Locked out"));

        // Unknown channel → 404.
        assert_eq!(
            intake(r#"{"channel":"nope","from":"a@b","text":"hi"}"#)
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn config_loads_from_file_with_env_override() {
        let toml = r#"
bind_addr = "127.0.0.1:9999"
database_url = "postgres://type0:type0@file-host/type0"
session_ttl_secs = 123
seed_agent = "admin@file:pw:File Admin"

[[channels]]
token = "ch_file"
product = "fromfile"
identity_required = false

[routing]
suggest_articles = true
"#;
        let path = std::env::temp_dir().join(format!("type0-cfg-{}.toml", std::process::id()));
        std::fs::write(&path, toml).unwrap();
        // Clean slate for the vars this test touches (incl. TYPE0_DATABASE_URL, which the test
        // harness exports — otherwise it would override the file value asserted below).
        for k in [
            "TYPE0_BIND_ADDR",
            "TYPE0_CHANNELS",
            "TYPE0_ROUTING",
            "TYPE0_DATABASE_URL",
        ] {
            std::env::remove_var(k);
        }
        std::env::set_var("TYPE0_CONFIG", &path);

        let c = Config::load();
        assert_eq!(c.bind_addr, "127.0.0.1:9999");
        assert_eq!(c.database_url, "postgres://type0:type0@file-host/type0");
        assert_eq!(c.session_ttl_secs, 123);
        assert_eq!(c.channels.len(), 1);
        assert_eq!(c.channels[0].token, "ch_file");
        assert_eq!(c.channels[0].product.as_deref(), Some("fromfile"));
        assert!(c.routing.suggest_articles);
        assert_eq!(
            c.seed_agent
                .as_ref()
                .map(|(e, _, n)| (e.as_str(), n.as_str())),
            Some(("admin@file", "File Admin"))
        );

        // An env var overrides the file value.
        std::env::set_var("TYPE0_BIND_ADDR", "0.0.0.0:1234");
        assert_eq!(Config::load().bind_addr, "0.0.0.0:1234");

        std::env::remove_var("TYPE0_BIND_ADDR");
        std::env::remove_var("TYPE0_CONFIG");
        let _ = std::fs::remove_file(&path);
    }
}

/// Inject the install's enabled-locales allowlist into the served index.html.
///
/// `SUITE_LOCALES` (comma-separated locale codes, operator-set env) emits a
/// `window.__SUITE_LOCALES__` global that the i18n runtime reads to restrict the
/// language picker to exactly the locales this install enables. Unset or empty =>
/// returned unchanged (the app offers every embedded locale). English is always
/// available regardless. Values are operator-set env, not user input.
/// Inject the central-serving locale index (`window.__SUITE_LOCALES_INDEX__`) read
/// from the I18N_DIR volume's `locales.json`, so the picker builds before any
/// catalog fetch. Absent (an embedded build) => returned unchanged. The file is
/// operator-provisioned, not user input.
fn inject_suite_locales_index(html: String) -> String {
    let Ok(dir) = std::env::var("I18N_DIR") else {
        return html;
    };
    let Ok(raw) = std::fs::read_to_string(format!("{dir}/locales.json")) else {
        return html;
    };
    let raw = raw.trim();
    if raw.is_empty() || raw == "[]" {
        return html;
    }
    let snippet = format!("<script>window.__SUITE_LOCALES_INDEX__={raw};</script>");
    match html.rfind("</head>") {
        Some(i) => {
            let mut s = html;
            s.insert_str(i, &snippet);
            s
        }
        None => format!("{snippet}{html}"),
    }
}

fn inject_suite_locales(html: String) -> String {
    let Ok(raw) = std::env::var("SUITE_LOCALES") else {
        return html;
    };
    let arr: Vec<String> = raw
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")))
        .collect();
    if arr.is_empty() {
        return html;
    }
    let snippet = format!(
        "<script>window.__SUITE_LOCALES__=[{}];</script>",
        arr.join(",")
    );
    match html.rfind("</head>") {
        Some(i) => {
            let mut s = html;
            s.insert_str(i, &snippet);
            s
        }
        None => format!("{snippet}{html}"),
    }
}
