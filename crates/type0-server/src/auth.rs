//! Per-agent authentication (docs/contract.md §2). The Application API accepts two kinds of caller:
//!
//! - **Service** — the deployment's `api_token` (host backends, integrations, bots). Full access.
//! - **Agent** — a human who logged in (`POST /auth/login`) and holds an opaque **session token**.
//!
//! Both arrive as `Authorization: Bearer <token>`; the middleware resolves which. Agents are stored
//! with Argon2id password hashes; sessions are opaque tokens in the store (revocable via logout).

use crate::{bearer_token, ct_eq, ApiError, ApiResult, AppState};
use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use type0_core::Agent;
use type0_store::{Store, StoreError};

/// Current unix time in seconds.
fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

/// A fresh opaque session token (256 bits from two v4 UUIDs).
fn new_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Background task: delete expired sessions hourly so the table doesn't grow without bound.
pub(crate) fn spawn_session_cleanup(store: Arc<dyn Store>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(3600));
        loop {
            tick.tick().await;
            match store.delete_expired_sessions(now()).await {
                Ok(n) if n > 0 => tracing::info!("session cleanup: removed {n} expired"),
                Ok(_) => {}
                Err(e) => tracing::warn!("session cleanup failed: {e}"),
            }
        }
    });
}

/// Who is making an authenticated request.
#[derive(Clone)]
pub enum Caller {
    /// Holder of the service `api_token` (operator / integration).
    Service,
    /// A logged-in human agent.
    Agent(Agent),
}

impl Caller {
    pub fn agent(&self) -> Option<&Agent> {
        match self {
            Caller::Agent(a) => Some(a),
            Caller::Service => None,
        }
    }
    /// May provision/modify other agents: the service token, or an `admin`-role agent.
    pub fn is_admin(&self) -> bool {
        matches!(self, Caller::Service) || self.agent().map(|a| a.role == "admin").unwrap_or(false)
    }
}

/// Resolve a presented bearer token to a [`Caller`]. `None` ⇒ unauthenticated.
///
/// With no token presented and no `api_token` configured we return `Service` — preserving the
/// open local-dev mode. Once an `api_token` is set, anonymous access is rejected.
pub(crate) async fn resolve_caller(st: &AppState, bearer: Option<&str>) -> Option<Caller> {
    match bearer {
        Some(tok) => {
            if let Some(expected) = &st.api_token {
                if ct_eq(tok, expected) {
                    return Some(Caller::Service);
                }
            }
            // id0 (shared sign-in): a valid id0 JWT entitled to type0 resolves to its
            // agent (provisioned on first arrival). A non-JWT session token fails this
            // fast and falls through to the session lookup below. No-op unless id0 is on.
            if let Some(agent) = crate::id0::resolve_agent(st, tok).await {
                return Some(Caller::Agent(agent));
            }
            match st.store.session_agent(tok).await {
                Ok(agent) => {
                    // Sliding expiry: each authenticated use extends the session.
                    let _ = st
                        .store
                        .renew_session(tok, now() + st.session_ttl_secs)
                        .await;
                    Some(Caller::Agent(agent))
                }
                Err(_) => None,
            }
        }
        None => st.api_token.is_none().then_some(Caller::Service),
    }
}

/// Middleware for the Application API: resolves the caller and stashes it in request extensions.
pub(crate) async fn require_auth(
    State(st): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let bearer = bearer_token(req.headers());
    match resolve_caller(&st, bearer.as_deref()).await {
        Some(caller) => {
            req.extensions_mut().insert(caller);
            Ok(next.run(req).await)
        }
        None => Err(StatusCode::UNAUTHORIZED),
    }
}

#[derive(Deserialize)]
pub(crate) struct LoginBody {
    email: String,
    password: String,
}

/// `POST /auth/login` — exchange email + password for a session token.
///
/// Hardened per the shared login standard: the account (lower-cased email) is checked against the
/// cross-tenant lockout store first (429 + `Retry-After` while locked); the credential is then
/// verified in constant time whether or not the account exists (no timing oracle); and an unknown
/// email and a wrong password return the identical 401 (no account enumeration). Each failure is
/// recorded; a success clears the counter.
pub(crate) async fn login(
    State(st): State<AppState>,
    Json(b): Json<LoginBody>,
) -> ApiResult<impl IntoResponse> {
    let account = b.email.trim().to_lowercase();

    // 1. Reject early if the account is currently locked out. A locked response is deliberately
    //    distinguishable (429 + Retry-After); that is expected and reveals nothing enumerable.
    if let Some(retry) = st.store.login_lockout_status(&account).await? {
        return Err(ApiError::locked(retry.as_secs()));
    }

    // 2. Look the agent up. A real DB error must surface (not masquerade as a 401).
    let found = match st.store.agent_auth(&b.email).await {
        Ok(pair) => Some(pair),
        Err(StoreError::NotFound) => None,
        Err(e) => return Err(e.into()),
    };

    // 3. Constant-time verify regardless of existence: the None path still spends argon2 time.
    let ok = type0_auth::verify_credential(&b.password, found.as_ref().map(|(_, h)| h.as_str()));
    if !ok {
        // Covers both unknown user and wrong password — identical 401, no enumeration.
        let _ = st.store.record_login_failure(&account).await;
        return Err(ApiError::unauthorized());
    }

    // 4. Success: reset the failure counter (best-effort) and issue a session.
    if let Err(e) = st.store.clear_login_failures(&account).await {
        tracing::warn!("clear_login_failures({account}) failed: {e}");
    }
    let Some((agent, _hash)) = found else {
        return Err(ApiError::unauthorized());
    };
    let token = new_token();
    st.store
        .create_session(&token, agent.id, now() + st.session_ttl_secs)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "token": token, "agent": agent })),
    ))
}

/// `POST /auth/refresh` — rotate the current agent session: issue a new token with a fresh expiry and
/// revoke the old one. Requires a valid (unexpired) agent session; the service token can't refresh.
pub(crate) async fn refresh(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    let old = bearer_token(&headers).ok_or_else(ApiError::unauthorized)?;
    let agent = st
        .store
        .session_agent(&old)
        .await
        .map_err(|_| ApiError::unauthorized())?;
    let token = new_token();
    st.store
        .create_session(&token, agent.id, now() + st.session_ttl_secs)
        .await?;
    let _ = st.store.delete_session(&old).await;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "token": token, "agent": agent })),
    ))
}

/// `POST /auth/logout` — revoke the presented session token (service token / missing ⇒ harmless).
pub(crate) async fn logout(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    if let Some(tok) = bearer_token(&headers) {
        st.store.delete_session(&tok).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/me` — the current agent (403 when the caller is the service token, not a person).
pub(crate) async fn me(Extension(caller): Extension<Caller>) -> ApiResult<Json<Agent>> {
    match caller {
        Caller::Agent(a) => Ok(Json(a)),
        Caller::Service => Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "not_an_agent",
            "authenticated as service, not an agent",
        )),
    }
}

/// `GET /api/v1/agents` — directory (no password hashes) for assignee names + the assign picker.
pub(crate) async fn list_agents(State(st): State<AppState>) -> ApiResult<impl IntoResponse> {
    Ok(Json(st.store.list_agents().await?))
}

#[derive(Deserialize)]
pub(crate) struct NewAgentBody {
    email: String,
    name: String,
    password: String,
    #[serde(default)]
    role: Option<String>,
}

/// `POST /api/v1/agents` — provision an agent. Service token or an admin agent only.
pub(crate) async fn create_agent(
    State(st): State<AppState>,
    Extension(caller): Extension<Caller>,
    Json(b): Json<NewAgentBody>,
) -> ApiResult<impl IntoResponse> {
    if !caller.is_admin() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only an admin or the service token may create agents",
        ));
    }
    let role = b.role.unwrap_or_else(|| "agent".into());
    if role != "agent" && role != "admin" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "role must be \"agent\" or \"admin\"",
        ));
    }
    if st
        .store
        .list_agents()
        .await?
        .iter()
        .any(|a| a.email == b.email)
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "conflict",
            "an agent with that email already exists",
        ));
    }
    let hash = type0_auth::hash_password(&b.password).map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "could not hash password",
        )
    })?;
    let agent = st
        .store
        .create_agent(&b.email, &b.name, &hash, &role)
        .await?;
    crate::audit(
        &st,
        &caller,
        "agent.create",
        "agent",
        Some(agent.id.to_string()),
        Some(format!("{} <{}> ({})", agent.name, agent.email, agent.role)),
    )
    .await;
    Ok((StatusCode::CREATED, Json(agent)))
}
