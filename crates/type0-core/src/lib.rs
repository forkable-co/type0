//! type0 domain model — pure, I/O-free. Mirrors the wire vocabulary in `docs/contract.md`.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// Conversation lifecycle. A conversation *is* the ticket (contract §12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Bot / triage owns it (the default when a triage hook is configured).
    Pending,
    /// Needs a human.
    Open,
    Snoozed,
    Resolved,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Pending => "pending",
            Status::Open => "open",
            Status::Snoozed => "snoozed",
            Status::Resolved => "resolved",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pending" => Status::Pending,
            "open" => Status::Open,
            "snoozed" => Status::Snoozed,
            "resolved" => Status::Resolved,
            _ => return None,
        })
    }
}

/// Priority; `Urgent` is P1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    None,
    Low,
    Medium,
    High,
    Urgent,
}

impl Priority {
    pub fn as_str(self) -> &'static str {
        match self {
            Priority::None => "none",
            Priority::Low => "low",
            Priority::Medium => "medium",
            Priority::High => "high",
            Priority::Urgent => "urgent",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "none" => Priority::None,
            "low" => Priority::Low,
            "medium" => Priority::Medium,
            "high" => Priority::High,
            "urgent" => Priority::Urgent,
            _ => return None,
        })
    }
}

/// Who/what a message is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageType {
    /// From the contact (end user).
    Incoming,
    /// From an agent or bot.
    Outgoing,
    /// System-generated activity line.
    Activity,
}

impl MessageType {
    pub fn as_str(self) -> &'static str {
        match self {
            MessageType::Incoming => "incoming",
            MessageType::Outgoing => "outgoing",
            MessageType::Activity => "activity",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "incoming" => MessageType::Incoming,
            "outgoing" => MessageType::Outgoing,
            "activity" => MessageType::Activity,
            _ => return None,
        })
    }
}

/// A support agent (a human who works the queue). `password_hash` is never part of this type — it
/// stays inside the store and is only read during login.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    pub id: i64,
    pub email: String,
    pub name: String,
    /// `"agent"` or `"admin"`. Admins (and the service token) may provision other agents.
    pub role: String,
    pub active: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// A `(key, count)` bucket in a metrics breakdown (e.g. status → count).
#[derive(Debug, Clone, Serialize)]
pub struct Count {
    pub key: String,
    pub count: i64,
}

/// An `(id, count)` bucket where the dimension is an id (team/agent); `id` may be null (unassigned).
#[derive(Debug, Clone, Serialize)]
pub struct IdCount {
    pub id: Option<i64>,
    pub count: i64,
}

/// Desk reporting snapshot (contract §15). Counts are over all conversations; `created`/`resolved`
/// and the averages are over the trailing `window_days`. Times are in seconds and approximate.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Metrics {
    pub window_days: i64,
    /// Non-resolved conversations right now.
    pub open: i64,
    pub by_status: Vec<Count>,
    pub by_priority: Vec<Count>,
    pub by_channel: Vec<Count>,
    pub by_team: Vec<IdCount>,
    /// Non-resolved conversations per assignee (workload).
    pub open_per_agent: Vec<IdCount>,
    pub created: i64,
    pub resolved: i64,
    /// Mean time from conversation creation to the first `outgoing` (agent) message.
    pub avg_first_response_secs: Option<i64>,
    /// Mean time from creation to resolution (approximated by last activity on resolved conversations).
    pub avg_resolution_secs: Option<i64>,
    pub messages_incoming: i64,
    pub messages_outgoing: i64,
    pub messages_activity: i64,
    /// Open conversations past the first-response SLA with no reply yet (`None` if no SLA configured).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sla_response_breached: Option<i64>,
    /// Open conversations past the resolution SLA (`None` if no SLA configured).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sla_resolution_breached: Option<i64>,
    /// Conversations with a CSAT rating, the mean score (1–5), and how many were satisfied (≥4).
    pub csat_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub csat_avg: Option<f64>,
    pub csat_satisfied: i64,
}

/// A widget channel (a product's embed tap). `token` is public (ships in the page); `hmac_secret`
/// validates host-vouched identities. Seeded from config, then managed at runtime (contract §2–§3).
fn default_channel_kind() -> String {
    "web".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Channel {
    pub token: String,
    #[serde(default)]
    pub hmac_secret: String,
    /// Intake kind: `"web"` (widget) or `"email"`. An `email` channel's outgoing agent replies are
    /// sent as email when SMTP is configured.
    #[serde(default = "default_channel_kind")]
    pub kind: String,
    /// When true, `POST /contacts` must carry a valid `identifier` + `identifier_hash`.
    #[serde(default)]
    pub identity_required: bool,
    /// Human name for this tap (shown in the agent UI). Defaults to the token.
    #[serde(default)]
    pub label: Option<String>,
    /// Product this channel belongs to (e.g. "care0", "kotahi") — the tag the unified cross-product
    /// queue groups and filters by. One product may own several channels (web, mobile, email);
    /// conversations are stamped with the channel token they arrived on.
    #[serde(default)]
    pub product: Option<String>,
}

impl Channel {
    /// Display name for this channel (label, else token).
    pub fn display_label(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.token)
    }
    /// Product grouping key (product, else label, else token).
    pub fn product_key(&self) -> &str {
        self.product
            .as_deref()
            .or(self.label.as_deref())
            .unwrap_or(&self.token)
    }
}

/// Partial update to a channel (`token` is immutable — it's embedded in host pages). Empty `label`
/// or `product` clears it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ChannelPatch {
    pub hmac_secret: Option<String>,
    pub identity_required: Option<bool>,
    pub label: Option<String>,
    pub product: Option<String>,
    pub kind: Option<String>,
}

/// A help-center article (self-serve deflection). `slug` is the stable public URL key; `published`
/// gates whether end-users see it. `body` is Markdown/plain text.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Article {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub body: String,
    pub category: Option<String>,
    pub published: bool,
    /// `"public"` (served to end-users in the widget) or `"internal"` (agent-only knowledge).
    #[serde(default = "default_visibility")]
    pub visibility: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

fn default_visibility() -> String {
    "public".into()
}

/// Filters for listing articles (contract §13). `published_only` is forced on for the public API.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ArticleFilter {
    pub published_only: bool,
    pub category: Option<String>,
    /// Case-insensitive substring over title + body.
    pub q: Option<String>,
    pub limit: Option<i64>,
    /// Restrict to one visibility (`public`/`internal`); the public API forces `public`.
    pub visibility: Option<String>,
}

/// Partial update to an article (set any subset). Empty `category` clears it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ArticlePatch {
    pub slug: Option<String>,
    pub title: Option<String>,
    pub body: Option<String>,
    pub category: Option<String>,
    pub published: Option<bool>,
    pub visibility: Option<String>,
}

/// A team: a named group of agents a conversation can be routed to (e.g. "Billing", "Clinical").
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Team {
    pub id: i64,
    pub name: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Contact {
    pub id: i64,
    /// Stable host-provided identifier (contract §3).
    pub identifier: Option<String>,
    pub name: Option<String>,
    pub email: Option<String>,
}

/// A contact's session on a channel (contract §5). `source_id` identifies the contact-on-channel to
/// the public API; `stream_token` authorizes its SSE stream. Both are opaque secrets held client-side.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContactChannel {
    pub source_id: String,
    pub stream_token: String,
    pub contact_id: i64,
    pub channel_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Conversation {
    pub id: i64,
    pub channel: String,
    pub status: Status,
    pub priority: Priority,
    pub contact_id: i64,
    pub assignee_id: Option<i64>,
    pub team_id: Option<i64>,
    /// The Problem this conversation was opened for (proactive outreach), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem_id: Option<i64>,
    #[serde(default)]
    pub labels: Vec<String>,
    /// The contact, denormalised onto the conversation for list/detail views (contract §6). Filled by
    /// the store via a join; `None` only if the contact row is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact: Option<Contact>,
    /// When the first `outgoing` (agent) reply was sent; `None` until then.
    #[serde(
        with = "time::serde::rfc3339::option",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub first_response_at: Option<OffsetDateTime>,
    /// When the conversation was resolved; `None` while open (cleared if reopened).
    #[serde(
        with = "time::serde::rfc3339::option",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub resolved_at: Option<OffsetDateTime>,
    /// Customer satisfaction rating (1–5) the contact gave, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub csat_score: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub csat_comment: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub last_activity_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: i64,
    pub conversation_id: i64,
    #[serde(rename = "type")]
    pub message_type: MessageType,
    pub content: String,
    #[serde(default)]
    pub private: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

// ---- inputs ----

#[derive(Debug, Clone, Deserialize)]
pub struct NewConversation {
    pub channel: String,
    pub contact_id: i64,
    #[serde(default)]
    pub priority: Option<Priority>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewMessage {
    pub content: String,
    #[serde(rename = "type", default = "default_outgoing")]
    pub message_type: MessageType,
    #[serde(default)]
    pub private: bool,
}

fn default_outgoing() -> MessageType {
    MessageType::Outgoing
}

/// Partial update to a conversation (set any subset). `assignee_id` is a *double* option so the wire
/// can distinguish three cases: absent = leave as-is; `null` = unassign; a number = assign to that
/// agent. (A plain `Option` can't tell "unassign" from "not provided".)
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ConversationPatch {
    pub status: Option<Status>,
    pub priority: Option<Priority>,
    #[serde(default, deserialize_with = "double_option")]
    pub assignee_id: Option<Option<i64>>,
    /// Tri-state like `assignee_id`: absent = leave; `null` = clear team; a number = route to that team.
    #[serde(default, deserialize_with = "double_option")]
    pub team_id: Option<Option<i64>>,
    pub labels: Option<Vec<String>>,
}

/// Deserialize a present-but-maybe-null field into `Some(inner)` (so `null` ⇒ `Some(None)`), while an
/// absent field stays `None` via `#[serde(default)]`.
fn double_option<'de, D, T>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(de).map(Some)
}

/// Filters for the queue listing (contract §6). `channel` scopes the unified cross-product queue to
/// one product's widget tap (its channel token); omit it for the all-products view.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ConversationFilter {
    pub status: Option<Status>,
    pub priority: Option<Priority>,
    pub assignee_id: Option<i64>,
    pub label: Option<String>,
    pub channel: Option<String>,
    pub team_id: Option<i64>,
    /// Max rows to return. The store clamps this to a sane range (default 200).
    pub limit: Option<i64>,
}

/// A recorded mutation, for the audit trail (contract: accountability). Every state-changing
/// Application-API call appends one of these: who did it, what they did, and to which object, so an
/// action like a deleted article is always traceable to an actor and a time.
#[derive(Debug, Clone, Serialize)]
pub struct AuditEntry {
    pub id: i64,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// `"agent"`, `"service"` (the operator/integration token), or `"system"`.
    pub actor_kind: String,
    /// Agent id when `actor_kind == "agent"`, else `None`.
    pub actor_id: Option<i64>,
    /// Human label for the actor (agent name/email, or `"service token"`).
    pub actor_label: String,
    /// Dotted action verb, e.g. `"article.delete"`, `"conversation.update"`, `"agent.create"`.
    pub action: String,
    /// The kind of object acted on, e.g. `"article"`, `"conversation"`, `"channel"`, `"agent"`.
    pub entity_type: String,
    /// The object's identifier (numeric id, slug, or token) as a string. `None` if not applicable.
    pub entity_id: Option<String>,
    /// Short human description of the change (e.g. the title/slug, or old→new status).
    pub summary: Option<String>,
    /// Best-effort client IP (from `X-Forwarded-For` / `X-Real-IP`), if known.
    pub ip: Option<String>,
}

/// A new audit record to append (the store assigns `id` and `at`).
#[derive(Debug, Clone)]
pub struct NewAudit {
    pub actor_kind: String,
    pub actor_id: Option<i64>,
    pub actor_label: String,
    pub action: String,
    pub entity_type: String,
    pub entity_id: Option<String>,
    pub summary: Option<String>,
    pub ip: Option<String>,
}

/// Filters for reading the audit trail (admin only). All optional; newest first.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AuditFilter {
    /// Restrict to one entity type (e.g. `"article"`).
    pub entity_type: Option<String>,
    /// Restrict to one action verb (e.g. `"article.delete"`).
    pub action: Option<String>,
    /// Restrict to one actor (agent id).
    pub actor_id: Option<i64>,
    /// Max rows to return (store clamps to a sane range; default 200).
    pub limit: Option<i64>,
}

// ---- proactive outreach: signals → problems → outreach (docs/proactive-outreach.md) ----

/// An incident affecting many contacts, correlated from telemetry Signals — distinct from a
/// one-customer [`Conversation`]. Agents triage Problems and reach out to the affected contacts.
#[derive(Debug, Clone, Serialize)]
pub struct Problem {
    pub id: i64,
    pub slug: String,
    pub title: String,
    /// `http_error` | `slow_response` | `js_error` | `availability` | `custom`.
    pub kind: String,
    /// The affected route/resource the signals share (e.g. `/billing`).
    pub route: String,
    /// `watching` | `open` | `mitigating` | `resolved`.
    pub status: String,
    /// `info` | `warn` | `critical` (highest severity seen).
    pub severity: String,
    /// Distinct attributed contacts known to be affected.
    pub affected_count: i64,
    /// Total occurrences reported across signals.
    pub occurrences: i64,
    /// Whether this Problem is shown on the public status page.
    pub public: bool,
    /// The product/channel token the signals came from, if any.
    pub product: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub first_seen: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub last_seen: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// Filters for listing Problems (newest activity first).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ProblemFilter {
    /// Restrict to one status; omit for all non-resolved.
    pub status: Option<String>,
    pub kind: Option<String>,
    pub limit: Option<i64>,
}

/// A telemetry observation posted to the ingest endpoint. `contact_id` is filled by the server after
/// verifying the optional signed identity; the store never attributes on its own.
#[derive(Debug, Clone)]
pub struct NewSignal {
    pub kind: String,
    pub route: String,
    pub severity: String,
    /// Occurrences in this report (the caller aggregates; type0 does not count raw events).
    pub count: i64,
    pub source: Option<String>,
    /// Caller-supplied idempotency key; re-posting the same key updates rather than duplicates.
    pub dedup_key: String,
    /// Free-form JSON (as text) per kind, e.g. `{"status":404,"p95_ms":2300}`.
    pub meta: Option<String>,
    /// Resolved affected contact, if the signal carried a verified identity.
    pub contact_id: Option<i64>,
}

/// A contact known to be affected by a Problem, plus the outreach conversation opened to them (if any).
#[derive(Debug, Clone, Serialize)]
pub struct AffectedContact {
    #[serde(flatten)]
    pub contact: Contact,
    pub outreach_conversation_id: Option<i64>,
}

/// A timeline entry on a Problem — an agent-authored status update, shown on the public status page
/// and optionally broadcast to the affected contacts' outreach conversations.
#[derive(Debug, Clone, Serialize)]
pub struct ProblemUpdate {
    pub id: i64,
    pub problem_id: i64,
    /// Markdown body (rendered to safe HTML for the public page).
    pub body: String,
    pub author: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}
