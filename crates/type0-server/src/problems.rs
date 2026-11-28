//! Proactive outreach (docs/proactive-outreach.md): telemetry **Signals** are ingested and correlated
//! into **Problems**, which agents triage and reach out from. Ingest attributes a signal to a contact
//! by verifying the same HMAC signed identity the widget uses; outreach is agent-gated and idempotent.

use crate::{audit, ApiError, ApiResult, AppState, Caller};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Extension, Json,
};
use serde::Deserialize;
use serde_json::json;
use type0_core::{MessageType, NewConversation, NewMessage, NewSignal, ProblemFilter};

const KINDS: &[&str] = &[
    "http_error",
    "slow_response",
    "js_error",
    "availability",
    "custom",
];
const SEVERITIES: &[&str] = &["info", "warn", "critical"];

#[derive(Deserialize)]
pub(crate) struct SignalIdentity {
    channel_token: String,
    external_id: String,
    /// HMAC of `external_id` with the channel's secret — the widget's `verify_identifier` scheme.
    sig: String,
}

#[derive(Deserialize)]
pub(crate) struct SignalBody {
    kind: String,
    route: String,
    #[serde(default)]
    severity: Option<String>,
    #[serde(default)]
    count: Option<i64>,
    #[serde(default)]
    source: Option<String>,
    dedup_key: String,
    #[serde(default)]
    meta: Option<serde_json::Value>,
    #[serde(default)]
    identity: Option<SignalIdentity>,
}

/// `POST /api/v1/signals` — ingest one telemetry signal; correlate into a Problem (creating one when
/// none is open for this `kind`+`route`) and attribute the affected contact if a verified identity is
/// supplied. Returns the (updated) Problem.
pub(crate) async fn ingest_signal(
    State(st): State<AppState>,
    Json(b): Json<SignalBody>,
) -> ApiResult<impl IntoResponse> {
    if !KINDS.contains(&b.kind.as_str()) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "unknown signal kind",
        ));
    }
    let severity = b.severity.clone().unwrap_or_else(|| "warn".into());
    if !SEVERITIES.contains(&severity.as_str()) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "severity must be info | warn | critical",
        ));
    }
    if b.route.trim().is_empty() || b.dedup_key.trim().is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "route and dedup_key are required",
        ));
    }
    let count = b.count.unwrap_or(1).max(1);

    // Attribution: verify the signed identity (same scheme as the widget) → find-or-create contact.
    let mut product = b.source.clone();
    let contact_id = if let Some(idy) = &b.identity {
        let ch = st
            .channel_by_token(&idy.channel_token)
            .ok_or_else(|| ApiError::not_found("channel"))?;
        if !type0_auth::verify_identifier(&ch.hmac_secret, &idy.external_id, &idy.sig) {
            return Err(ApiError::unauthorized());
        }
        product = Some(idy.channel_token.clone());
        let contact = match st.store.get_contact_by_identifier(&idy.external_id).await {
            Ok(c) => c,
            Err(_) => {
                st.store
                    .create_contact(Some(idy.external_id.clone()), None, None)
                    .await?
            }
        };
        Some(contact.id)
    } else {
        None
    };

    // Correlate into an open Problem, or open a new one.
    let problem = match st.store.find_open_problem(&b.kind, &b.route).await? {
        Some(p) => p,
        None => {
            let slug = format!(
                "p-{}-{}",
                crate::slugify(&format!("{} {}", b.kind, b.route)),
                uuid::Uuid::new_v4().simple()
            );
            let title = format!("{} on {}", human_kind(&b.kind), b.route);
            st.store
                .create_problem(
                    &slug,
                    &title,
                    &b.kind,
                    &b.route,
                    &severity,
                    product.as_deref(),
                )
                .await?
        }
    };

    let updated = st
        .store
        .record_signal(
            problem.id,
            NewSignal {
                kind: b.kind,
                route: b.route,
                severity,
                count,
                source: b.source,
                dedup_key: b.dedup_key,
                meta: b.meta.as_ref().map(|m| m.to_string()),
                contact_id,
            },
        )
        .await?;
    Ok((StatusCode::ACCEPTED, Json(updated)))
}

fn human_kind(kind: &str) -> &str {
    match kind {
        "http_error" => "Errors",
        "slow_response" => "Slow responses",
        "js_error" => "Client errors",
        "availability" => "Availability",
        _ => "Issue",
    }
}

/// `GET /api/v1/problems` — open Problems, newest activity first.
pub(crate) async fn list_problems(
    State(st): State<AppState>,
    Query(f): Query<ProblemFilter>,
) -> ApiResult<impl IntoResponse> {
    Ok(Json(st.store.list_problems(f).await?))
}

/// `GET /api/v1/problems/{id}` — a Problem plus its affected contacts (and any outreach so far).
pub(crate) async fn get_problem(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<impl IntoResponse> {
    let problem = st.store.get_problem(id).await?;
    let affected = st.store.affected_contacts(id).await?;
    Ok(Json(json!({ "problem": problem, "affected": affected })))
}

#[derive(Deserialize)]
pub(crate) struct ReachOutBody {
    /// Optional custom outreach message; a default referencing the Problem is used when omitted.
    #[serde(default)]
    message: Option<String>,
}

/// `POST /api/v1/problems/{id}/reach-out` — open an outreach conversation to each affected contact who
/// doesn't have one yet (idempotent per contact). Agent-gated: the agent reviews before this is called.
pub(crate) async fn reach_out(
    State(st): State<AppState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<i64>,
    Json(b): Json<ReachOutBody>,
) -> ApiResult<impl IntoResponse> {
    let problem = st.store.get_problem(id).await?;
    let affected = st.store.affected_contacts(id).await?;
    let text = b.message.clone().unwrap_or_else(|| {
        format!(
            "Heads up — we noticed a problem affecting {} ({}). We're on it and will keep you posted. \
             Reply here if you have questions.",
            problem.route, problem.title
        )
    });
    let channel = problem
        .product
        .clone()
        .unwrap_or_else(|| "proactive".into());
    let mut opened = 0usize;
    for a in &affected {
        if a.outreach_conversation_id.is_some() {
            continue; // already reached out — idempotent
        }
        let conv = st
            .store
            .create_conversation(NewConversation {
                channel: channel.clone(),
                contact_id: a.contact.id,
                priority: None,
            })
            .await?;
        st.store
            .create_message(
                conv.id,
                NewMessage {
                    content: text.clone(),
                    message_type: MessageType::Outgoing,
                    private: false,
                },
            )
            .await?;
        st.store.set_outreach(id, a.contact.id, conv.id).await?;
        st.publish(
            conv.id,
            "conversation.created",
            None,
            serde_json::to_value(&conv).unwrap_or_default(),
        );
        opened += 1;
    }
    audit(
        &st,
        &caller,
        "problem.reach_out",
        "problem",
        Some(id.to_string()),
        Some(format!(
            "opened {opened} outreach conversation(s) of {} affected",
            affected.len()
        )),
    )
    .await;
    Ok(Json(
        json!({ "opened": opened, "affected": affected.len() }),
    ))
}

#[derive(Deserialize)]
pub(crate) struct ProblemPatch {
    status: String,
}

/// `PATCH /api/v1/problems/{id}` — change status (e.g. `mitigating`, `resolved`).
pub(crate) async fn patch_problem(
    State(st): State<AppState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<i64>,
    Json(b): Json<ProblemPatch>,
) -> ApiResult<impl IntoResponse> {
    const STATUSES: &[&str] = &["watching", "open", "mitigating", "resolved"];
    if !STATUSES.contains(&b.status.as_str()) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "status must be watching | open | mitigating | resolved",
        ));
    }
    let problem = st.store.update_problem_status(id, &b.status).await?;
    audit(
        &st,
        &caller,
        "problem.update",
        "problem",
        Some(id.to_string()),
        Some(format!("status={}", b.status)),
    )
    .await;
    Ok(Json(problem))
}
