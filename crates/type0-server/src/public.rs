//! Public client API — the widget ↔ type0 surface (docs/contract.md §5). No Bearer; a channel is
//! addressed by its public `token`, and host-vouched identity is checked with the channel's HMAC
//! secret. Contact sessions are keyed by an opaque `source_id`; the SSE stream is gated by
//! `stream_token`.

use crate::{ApiError, ApiResult, AppState};
use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, Method, StatusCode},
    response::{
        sse::{Event, Sse},
        IntoResponse,
    },
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use std::convert::Infallible;
use tower_http::cors::{Any, CorsLayer};
use type0_core::{ContactChannel, MessageType, NewConversation, NewMessage};

pub(crate) fn router() -> Router<AppState> {
    let base = "/api/public/v1/channels/{token}/contacts";
    Router::new()
        // Help center — published articles only, no auth (self-serve deflection).
        .route("/api/public/v1/help/articles", get(public_list_articles))
        .route(
            "/api/public/v1/help/articles/{slug}",
            get(public_get_article),
        )
        // Public status page — Problems an operator has published, no auth.
        .route("/api/public/v1/status", get(public_list_problems))
        .route("/api/public/v1/status/{slug}", get(public_get_problem))
        // Browser telemetry → signals (channel-token scoped, identity-verified). No service token.
        .route(
            "/api/public/v1/channels/{token}/signals",
            post(public_ingest_signal),
        )
        .route(base, post(create_contact))
        .route(
            &format!("{base}/{{source_id}}/conversations"),
            post(create_conversation),
        )
        .route(
            &format!("{base}/{{source_id}}/conversations/{{cid}}/messages"),
            post(create_message),
        )
        .route(
            &format!("{base}/{{source_id}}/conversations/{{cid}}/stream"),
            get(stream),
        )
        .route(
            &format!("{base}/{{source_id}}/conversations/{{cid}}/csat"),
            post(submit_csat),
        )
        // The widget runs embedded in arbitrary host-app origins, so the public client API must be
        // reachable cross-origin. These endpoints carry no cookies/credentials (contact sessions use
        // an opaque source_id and the SSE stream a query stream_token), so a wildcard origin is safe.
        .layer(public_cors())
}

/// Permissive CORS for the public client API (widget ↔ type0). Credential-less by design, so any
/// origin may call it; only the methods and the one request header the widget actually sends are
/// allowed. Scoped to this router — the authenticated `/api/v1` app API is unaffected.
fn public_cors() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::POST])
        .allow_headers([header::CONTENT_TYPE])
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct HelpQuery {
    q: Option<String>,
    category: Option<String>,
    limit: Option<i64>,
}

/// Rank `candidates` by semantic similarity to `q` using the configured embedder, or `None` if no
/// embedder is set or embedding fails (caller falls back to lexical). Article vectors are cached per
/// server, keyed by `updated_at`, so only new/changed articles are embedded.
async fn semantic_order(
    st: &AppState,
    q: &str,
    candidates: &[type0_core::Article],
) -> Option<Vec<usize>> {
    let embedder = st.embedder.as_ref()?;
    let qvec = embedder
        .embed(&[q.to_string()])
        .await
        .ok()?
        .into_iter()
        .next()?;

    // Which candidates lack a fresh cached vector?
    let (missing_idx, missing_text): (Vec<usize>, Vec<String>) = {
        let cache = st.embed_cache.read().unwrap();
        candidates
            .iter()
            .enumerate()
            .filter_map(|(i, a)| {
                let fresh = cache
                    .get(&a.id)
                    .is_some_and(|(ts, _)| *ts == a.updated_at.unix_timestamp());
                (!fresh).then(|| (i, format!("{}\n{}", a.title, a.body)))
            })
            .unzip()
    };
    if !missing_text.is_empty() {
        if let Ok(vecs) = embedder.embed(&missing_text).await {
            let mut cache = st.embed_cache.write().unwrap();
            for (k, &i) in missing_idx.iter().enumerate() {
                if let Some(v) = vecs.get(k) {
                    cache.insert(
                        candidates[i].id,
                        (candidates[i].updated_at.unix_timestamp(), v.clone()),
                    );
                }
            }
        }
    }

    let cache = st.embed_cache.read().unwrap();
    let mut scored: Vec<(usize, f32)> = candidates
        .iter()
        .enumerate()
        .filter_map(|(i, a)| {
            cache
                .get(&a.id)
                .map(|(_, v)| (i, crate::search::cosine(&qvec, v)))
        })
        .filter(|(_, s)| *s > 0.01) // drop unrelated docs (orthogonal vectors)
        .collect();
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    Some(scored.into_iter().map(|(i, _)| i).collect())
}

/// Public help-center search/list — only published articles are ever returned. With a query it ranks
/// the corpus by relevance (BM25, fused with semantic similarity when embeddings are enabled);
/// without one it lists the most recent.
async fn public_list_articles(
    State(st): State<AppState>,
    Query(h): Query<HelpQuery>,
) -> ApiResult<impl IntoResponse> {
    // Fetch the public, published candidate set once (KB-sized), then rank in-process.
    let candidates = st
        .store
        .list_articles(type0_core::ArticleFilter {
            published_only: true,
            category: h.category,
            q: None,
            limit: Some(1000),
            visibility: Some("public".into()),
        })
        .await?;

    let result: Vec<type0_core::Article> =
        match h.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(q) => {
                let docs: Vec<crate::search::Doc> = candidates
                    .iter()
                    .map(|a| crate::search::Doc {
                        title: &a.title,
                        body: &a.body,
                    })
                    .collect();
                let lex: Vec<usize> = crate::search::bm25_rank(q, &docs)
                    .into_iter()
                    .map(|(i, _)| i)
                    .collect();
                // Fuse with semantic ranking when embeddings are configured; otherwise lexical only.
                let order = match semantic_order(&st, q, &candidates).await {
                    Some(mut sem) => {
                        sem.truncate(50); // only the closest semantic matches contribute
                        crate::search::rrf_fuse(&[&lex, &sem], 60.0)
                    }
                    None => lex,
                };
                let limit = h.limit.unwrap_or(20).clamp(1, 100) as usize;
                order
                    .into_iter()
                    .take(limit)
                    .map(|i| candidates[i].clone())
                    .collect()
            }
            None => {
                let limit = h.limit.unwrap_or(50).clamp(1, 1000) as usize;
                candidates.into_iter().take(limit).collect()
            }
        };
    Ok(Json(result))
}

/// A public article plus its body rendered to safe HTML (`body_html`), so the widget can display it
/// without a client-side Markdown renderer. The raw `body` (Markdown) is kept for any other consumer.
#[derive(serde::Serialize)]
struct PublicArticle {
    #[serde(flatten)]
    article: type0_core::Article,
    body_html: String,
}

/// Public fetch of one article by slug — a draft or internal article is treated as not found.
async fn public_get_article(
    State(st): State<AppState>,
    Path(slug): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let a = st
        .store
        .get_article_by_slug(&slug)
        .await
        .map_err(|_| ApiError::not_found("article"))?;
    if !a.published || a.visibility != "public" {
        return Err(ApiError::not_found("article"));
    }
    let body_html = crate::markdown::to_html(&a.body);
    Ok(Json(PublicArticle {
        article: a,
        body_html,
    }))
}

/// RFC3339 string for a timestamp (the raw `OffsetDateTime` would serialize as an array in `json!`).
fn iso(t: time::OffsetDateTime) -> String {
    t.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

/// `GET /api/public/v1/status` — Problems the operator has published, newest activity first. A slim,
/// secret-free view: no affected contacts or raw signals, just the public incident list.
async fn public_list_problems(State(st): State<AppState>) -> ApiResult<impl IntoResponse> {
    let problems = st.store.list_public_problems().await?;
    let out: Vec<_> = problems
        .iter()
        .map(|p| {
            json!({
                "slug": p.slug, "title": p.title, "kind": p.kind, "route": p.route,
                "status": p.status, "severity": p.severity, "affected_count": p.affected_count,
                "last_seen": iso(p.last_seen), "first_seen": iso(p.first_seen),
            })
        })
        .collect();
    Ok(Json(out))
}

/// `GET /api/public/v1/status/{slug}` — one published Problem plus its update timeline (rendered to
/// safe HTML). 404 if the Problem isn't public.
async fn public_get_problem(
    State(st): State<AppState>,
    Path(slug): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let p = st
        .store
        .get_public_problem(&slug)
        .await
        .map_err(|_| ApiError::not_found("status"))?;
    let updates: Vec<_> = st
        .store
        .list_problem_updates(p.id)
        .await?
        .iter()
        .map(|u| {
            json!({
                "id": u.id, "author": u.author, "created_at": iso(u.created_at),
                "body_html": crate::markdown::to_html(&u.body),
            })
        })
        .collect();
    Ok(Json(json!({
        "slug": p.slug, "title": p.title, "kind": p.kind, "route": p.route,
        "status": p.status, "severity": p.severity,
        "first_seen": iso(p.first_seen), "last_seen": iso(p.last_seen),
        "updates": updates,
    })))
}

#[derive(Deserialize)]
struct PublicSignal {
    kind: String,
    route: String,
    #[serde(default)]
    severity: Option<String>,
    #[serde(default)]
    count: Option<i64>,
    #[serde(default)]
    meta: Option<serde_json::Value>,
    /// Host-vouched identity (same scheme as the widget contact). Required when the channel sets
    /// `identity_required`; otherwise optional (attributes the signal to that contact when present).
    #[serde(default)]
    identifier: Option<String>,
    #[serde(default)]
    identifier_hash: Option<String>,
}

/// `POST /api/public/v1/channels/{token}/signals` — browser-side telemetry (slow page loads, JS
/// errors, 404s) from the widget SDK. Authed by the public channel token + the same HMAC identity the
/// widget uses — never the service token. Correlates into a Problem like the authed ingest.
async fn public_ingest_signal(
    State(st): State<AppState>,
    Path(token): Path<String>,
    Json(b): Json<PublicSignal>,
) -> ApiResult<impl IntoResponse> {
    let ch = st
        .channel_by_token(&token)
        .ok_or_else(|| ApiError::not_found("channel"))?;
    let severity = b.severity.clone().unwrap_or_else(|| "warn".into());
    crate::problems::validate_kind_severity(&b.kind, &severity)?;
    if b.route.trim().is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "route is required",
        ));
    }

    // Attribution. identity_required ⇒ a valid identifier+hash is mandatory; otherwise it's optional.
    let contact_id = match (&b.identifier, &b.identifier_hash) {
        (Some(idf), Some(hash)) => {
            if !type0_auth::verify_identifier(&ch.hmac_secret, idf, hash) {
                return Err(ApiError::unauthorized());
            }
            let c = match st.store.get_contact_by_identifier(idf).await {
                Ok(c) => c,
                Err(_) => {
                    st.store
                        .create_contact(Some(idf.clone()), None, None)
                        .await?
                }
            };
            Some(c.id)
        }
        _ => {
            if ch.identity_required {
                return Err(ApiError::unauthorized());
            }
            None
        }
    };

    // Server-generated dedup key collapses a beacon flood: one signal per contact (or anon) per
    // (kind, route) per minute.
    let who = b.identifier.as_deref().unwrap_or("anon");
    let dedup_key = format!(
        "pub:{token}:{}:{}:{who}:{}",
        b.kind,
        b.route,
        crate::problems::minute_bucket()
    );
    let count = b.count.unwrap_or(1).max(1);
    let updated = crate::problems::correlate_and_record(
        &st,
        &b.kind,
        &b.route,
        &severity,
        count,
        Some("widget".into()),
        dedup_key,
        b.meta.as_ref().map(|m| m.to_string()),
        Some(token.clone()),
        contact_id,
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "id": updated.id }))))
}

/// Resolve `source_id` to its session and confirm it belongs to this channel.
async fn resolve(st: &AppState, token: &str, source_id: &str) -> ApiResult<ContactChannel> {
    if st.channel_by_token(token).is_none() {
        return Err(ApiError::not_found("channel"));
    }
    let cc = st.store.get_contact_channel(source_id).await?;
    if cc.channel_token != token {
        return Err(ApiError::not_found("session"));
    }
    Ok(cc)
}

#[derive(Deserialize)]
struct PublicNewContact {
    identifier: Option<String>,
    name: Option<String>,
    email: Option<String>,
    identifier_hash: Option<String>,
}

async fn create_contact(
    State(st): State<AppState>,
    Path(token): Path<String>,
    Json(b): Json<PublicNewContact>,
) -> ApiResult<impl IntoResponse> {
    let ch = st
        .channel_by_token(&token)
        .ok_or_else(|| ApiError::not_found("channel"))?;

    if ch.identity_required {
        let ok = match (&b.identifier, &b.identifier_hash) {
            (Some(idf), Some(hash)) => type0_auth::verify_identifier(&ch.hmac_secret, idf, hash),
            _ => false,
        };
        if !ok {
            return Err(ApiError::unauthorized());
        }
    }

    let contact = st
        .store
        .create_contact(b.identifier, b.name, b.email)
        .await?;
    let source_id = uuid::Uuid::new_v4().to_string();
    let stream_token = uuid::Uuid::new_v4().to_string();
    let cc = st
        .store
        .create_contact_channel(&source_id, &stream_token, contact.id, &token)
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "source_id": cc.source_id,
            "stream_token": cc.stream_token,
            "contact": contact,
        })),
    ))
}

async fn create_conversation(
    State(st): State<AppState>,
    Path((token, source_id)): Path<(String, String)>,
) -> ApiResult<impl IntoResponse> {
    let cc = resolve(&st, &token, &source_id).await?;
    // Stamp the conversation with the channel token it arrived on, so the unified cross-product
    // queue can tag and filter it by product (the channel's `product`).
    let conv = st
        .store
        .create_conversation(NewConversation {
            channel: token.clone(),
            contact_id: cc.contact_id,
            priority: None,
        })
        .await?;
    st.publish(
        conv.id,
        "conversation.created",
        None,
        serde_json::to_value(&conv).unwrap_or_default(),
    );
    // Route by channel/product (no message text yet).
    crate::routing::apply(&st, conv.id, None).await;
    Ok((StatusCode::CREATED, Json(json!({ "id": conv.id }))))
}

#[derive(Deserialize)]
struct PublicNewMessage {
    content: String,
}

async fn create_message(
    State(st): State<AppState>,
    Path((token, source_id, cid)): Path<(String, String, i64)>,
    Json(b): Json<PublicNewMessage>,
) -> ApiResult<impl IntoResponse> {
    let cc = resolve(&st, &token, &source_id).await?;
    let conv = st.store.get_conversation(cid).await?;
    if conv.contact_id != cc.contact_id {
        return Err(ApiError::not_found("conversation"));
    }
    let text = b.content.clone();
    let msg = st
        .store
        .create_message(
            cid,
            NewMessage {
                content: b.content,
                message_type: MessageType::Incoming,
                private: false,
            },
        )
        .await?;
    st.publish(
        cid,
        "message.created",
        Some(msg.id),
        serde_json::to_value(&msg).unwrap_or_default(),
    );
    // Triage on the incoming text (P1 keywords, team routing, auto-assign). No-op once triaged.
    crate::routing::apply(&st, cid, Some(&text)).await;
    // Suggest matching help articles (once, while still bot-owned). Loop-safe: the note is `activity`.
    crate::routing::maybe_suggest_articles(&st, cid, &text).await;
    Ok((StatusCode::CREATED, Json(msg)))
}

#[derive(Deserialize)]
struct CsatBody {
    score: i64,
    #[serde(default)]
    comment: Option<String>,
}

/// Contact submits a customer-satisfaction rating (1–5) on their own conversation (widget, post-chat).
async fn submit_csat(
    State(st): State<AppState>,
    Path((token, source_id, cid)): Path<(String, String, i64)>,
    Json(b): Json<CsatBody>,
) -> ApiResult<impl IntoResponse> {
    let cc = resolve(&st, &token, &source_id).await?;
    let conv = st.store.get_conversation(cid).await?;
    if conv.contact_id != cc.contact_id {
        return Err(ApiError::not_found("conversation"));
    }
    if !(1..=5).contains(&b.score) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "score must be 1–5",
        ));
    }
    st.store
        .set_csat(cid, b.score, b.comment.as_deref())
        .await?;
    // Reflect the rating to the agent dashboard.
    if let Ok(updated) = st.store.get_conversation(cid).await {
        st.publish(
            cid,
            "conversation.updated",
            None,
            serde_json::to_value(&updated).unwrap_or_default(),
        );
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct StreamQuery {
    stream_token: Option<String>,
}

async fn stream(
    State(st): State<AppState>,
    Path((token, source_id, cid)): Path<(String, String, i64)>,
    Query(q): Query<StreamQuery>,
    headers: HeaderMap,
) -> ApiResult<Sse<impl futures::Stream<Item = Result<Event, Infallible>>>> {
    let cc = resolve(&st, &token, &source_id).await?;
    // EventSource can't set headers, so the stream token comes as a query param.
    if q.stream_token.as_deref() != Some(cc.stream_token.as_str()) {
        return Err(ApiError::unauthorized());
    }
    let conv = st.store.get_conversation(cid).await?;
    if conv.contact_id != cc.contact_id {
        return Err(ApiError::not_found("conversation"));
    }
    let leid = crate::last_event_id(&headers);
    Ok(crate::build_conversation_stream(&st, cid, leid, false).await)
}
