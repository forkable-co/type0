# type0 — integration contract v1 (Phase-1 spec)

> Status: **draft spec** (2026-11-27). This is the provider surface type0 implements and that hosts
> (care0, others) integrate against. The schemes here were validated end-to-end against a
> Chatwoot-shaped backend; type0 keeps them compatible in spirit, with neutral names and a few
> deliberate improvements (§12). Design context: [`design.md`](design.md).

## 1. Principles

- **Backend-agnostic, host-vouched.** type0 never owns the host's user accounts. The host authenticates
  its own users and *vouches* for them to type0 via a signed identifier.
- **Everything signed, nothing guessed.** Webhooks and identity use HMAC-SHA256 with per-channel/per-
  subscription secrets. Constant-time comparison; 5-minute replay window.
- **Versioned + additive.** `/<api>/v1`; within a major version only additive changes.
- **Two DBs, one contract.** The wire contract is identical on SQLite and Postgres.

## 2. Audiences & authentication

| Audience | Who | Credential | Transport |
|---|---|---|---|
| **Client** | the embedded widget (end-user) | `channel_token` (public) + `source_id` + host-vouched `identifier_hash` | `/api/public/v1/...` |
| **Application / service** | the host backend, integrations, bots | `Authorization: Bearer <api_token>` | `/api/v1/...` |
| **Agent** | a logged-in human on the desk | `Authorization: Bearer <session_token>` (from `POST /auth/login`) | `/api/v1/...` |
| **Webhook** | type0 → host (outbound) & the triage hook | per-subscription `secret` (HMAC) | signed POST to host URL |

`channel_token` is public (ships in the page). `api_token` and every `secret` are **backend-only** —
never sent to a browser. The **same `/api/v1` surface** accepts either the service `api_token` or an
agent **session token**; handlers that act *as a person* (e.g. `GET /me`) require an agent.

### 2.1 Agent sessions

Agents are humans with an email + password (hashed server-side with **Argon2id**; the hash never
leaves the store). Login exchanges credentials for an opaque, revocable **session token**:

```
POST /auth/login     { "email": "...", "password": "..." }   → 201 { "token": "...", "agent": {…} }
POST /auth/refresh   (Bearer <session_token>)                → 201 { "token": "...", "agent": {…} }  # rotate
POST /auth/logout    (Bearer <session_token>)                → 204   # revokes the token
GET  /api/v1/me      (Bearer <session_token>)                → 200 { agent }   # 403 for the service token
```

Unknown email and wrong password both return `401` (no account enumeration). Agents are provisioned
by an **admin** agent or the service token (`POST /api/v1/agents`); the first admin is bootstrapped
with `TYPE0_SEED_AGENT`. The agent SSE stream accepts a session token via `?token=` (EventSource
can't set headers).

**Session lifetime.** Sessions carry an expiry (`TYPE0_SESSION_TTL_SECS`, default 7 days) and are
**sliding** — each authenticated request extends the window, so active agents stay signed in while
idle sessions lapse. An expired or deactivated-agent session resolves as `401`. `POST /auth/refresh`
rotates the token (new token + expiry, old one revoked) for clients that want to cap token lifetime;
expired sessions are swept from the store hourly.

## 3. Identity validation (HMAC-vouch)

A channel may set `identity_validation: required`. The host then proves who the user is:

```
identifier        = <stable host user id>              # e.g. "nurse.jane" or a UUID
identifier_hash   = hex(HMAC_SHA256(channel_hmac_secret, identifier))
```

Computed **server-side by the host** (never in browser JS), handed to the widget via `setUser`
(§4). type0 recomputes and rejects a mismatch. `channel_hmac_secret` is backend-only.

## 4. Widget embed (JS contract)

Host injects the loader (server-rendered, `channel_token` only):

```html
<script>
(function(d,t){
  var BASE="https://help.example.org", TOKEN="<channel_token>";
  var g=d.createElement(t),s=d.getElementsByTagName(t)[0];
  g.src=BASE+"/widget/v1/sdk.js"; g.async=true;
  s.parentNode.insertBefore(g,s);
  g.onload=function(){ window.type0.run({ channelToken: TOKEN, baseUrl: BASE }); };
})(document,"script");
</script>
```

Global API: `window.type0`
- `run({ channelToken, baseUrl })` — boot.
- `setUser(identifier, { name?, email?, identifier_hash? })` — identify (post-auth).
- `setConversationAttributes({ ... })` — attach host context (route, app version, tenant).
- `on("ready" | "message" | "unread", cb)` / `reset()`.

Event `type0:ready` fires when the widget is live (the host calls `setUser` then).

## 5. Public client API (widget ↔ type0)

Base: `/api/public/v1/channels/{channel_token}`. No bearer; identity via `identifier_hash` when
required.

**Create / upsert contact**
```
POST /contacts
{ "identifier": "nurse.jane", "name": "Jane", "email": "...", "identifier_hash": "9d36...",
  "attributes": { "tenant": "akld-central", "role": "practice_manager" } }
→ 200 { "source_id": "a1b2…", "stream_token": "st_…", "contact": { "id": 42, "identifier": "nurse.jane" } }
```
`source_id` identifies this contact-on-channel; `stream_token` authorizes the SSE stream (§5.1).

**Create conversation**
```
POST /contacts/{source_id}/conversations
→ 200 { "id": 1, "status": "pending" }
```

**Send a message (incoming, from the user)**
```
POST /contacts/{source_id}/conversations/{id}/messages
{ "content": "How do I file an ACC45 claim?" }
→ 200 { "id": 10, "type": "incoming", "created_at": "…" }
```

**Rate the conversation (CSAT, post-resolution)**
```
POST /contacts/{source_id}/conversations/{id}/csat
{ "score": 5, "comment": "super helpful" }        # score 1–5 (422 otherwise)
→ 204
```
The widget asks once when it sees the conversation resolve. The rating lands on the conversation
(`csat_score` / `csat_comment`) and feeds the CSAT metrics (§15).

### 5.1 Live updates — SSE (a notifier over a persisted store)

**The transport is never the source of truth — the database is.** Messages are persisted before they
are pushed, each carries a **monotonic, time-sortable id**, and that id is the cursor for both history
and resume. SSE only *notifies*; clients reconcile over HTTP.

```
GET /contacts/{source_id}/conversations/{id}/stream?stream_token=st_…
Accept: text/event-stream
Last-Event-ID: 11            # sent automatically by EventSource on reconnect
```
```
event: message.created
id: 12
data: {"id":12,"type":"outgoing","content":"Here's how…","created_at":"…"}
```

**Reconnect / gap handling (required of both server and client):**
1. On (re)connect the server reads `Last-Event-ID` and **replays persisted messages with `id` greater
   than it, from the DB, before going live** — so nothing is lost in the disconnect gap.
2. A fresh client (no `Last-Event-ID`) first loads history via `GET …/messages` (§6), then opens the
   stream.
3. The stream is subscribed *before* the backfill query runs, so an event can appear in both; **clients
   MUST dedupe by `id`.** Delivery is therefore at-least-once with id-based idempotency.
4. The **agent** stream additionally leads with a `conversation.updated` carrying the current
   conversation state, so status / priority / assignee / team changes that happened during the gap are
   reconciled on reconnect (message replay only covers messages). The widget stream omits this.

**Ordering** is by the monotonic `id` within a conversation. **Presence/typing** are a *separate*
concern (a client→server side-channel), out of scope for this transport and deferred — do not infer
them from stream liveness.

## 6. Application API (host backend + agents ↔ type0)

Base: `/api/v1`. `Authorization: Bearer <api_token>`. Multi-tenant deployments scope with
`X-Type0-Tenant: <id>` (omitted in single-tenant mode).

| Method | Path | Purpose |
|---|---|---|
| `GET` | `/me` | the current agent (`403` for the service token) |
| `GET` | `/agents` | agent directory — `[{id,email,name,role,active,created_at}]`, no hashes |
| `POST` | `/agents` | provision an agent (admin or service token); `409` on duplicate email |
| `GET` | `/channels` | **channel directory** — `[{token,label,product,identity_required}]`, secret-free; powers product tags + the source filter in a unified agent UI |
| `POST` | `/channels` | create a channel (`{token, kind?, hmac_secret?, identity_required?, label?, product?}`; `kind` is `web`\|`email`); admin/service; `409` on duplicate token |
| `PATCH` | `/channels/{token}` | edit `kind` / `hmac_secret` / `identity_required` / `label` / `product` (admin/service; token is immutable) |
| `DELETE` | `/channels/{token}` | remove a channel (admin/service) |
| `POST` | `/contacts` | create/upsert a contact |
| `GET` | `/contacts/{id}` | fetch |
| `POST` | `/conversations` | open a conversation (`contact_id` or `source_id`, `channel`) |
| `GET` | `/conversations/{id}` | fetch (incl. messages) |
| `GET` | `/conversations?status=&priority=&assignee_id=&label=&channel=&team_id=&limit=` | **the queue** — filter/list (each conversation carries its joined `contact`); `channel=<token>` scopes to one tap, `team_id=<id>` to one team; `limit` is clamped to 1–1000 (default 200) |
| `PATCH` | `/conversations/{id}` | set `status` / `priority` / `assignee_id` / `team_id` / `labels`. `assignee_id` and `team_id` are tri-state: **absent** = leave; `null` = **clear**; a number = **set** (self-assign with your own id; route to a team) |
| `POST` | `/conversations/{id}/messages` | post `outgoing` (agent/bot) or `private` note |
| `GET` | `/conversations/{id}/messages?since=<id>&limit=<n>` | history / reconnect backfill (cursor by message id) |
| `GET` | `/agents` · `/teams` · `/labels` | directory |

**Unified cross-product queue.** One type0 desk can serve several products (care0, kotahi, …). Each
product embeds the widget with its own **channel** `token`; a channel declares a human `label` and a
`product` grouping key (config). Every conversation is **stamped with the channel token it arrived
on** (`conversation.channel`), so the queue is one list across all products with a per-conversation
product tag. Agents filter by one tap server-side (`?channel=`); grouping several taps under one
product (e.g. care0 web + care0 mobile) is resolved from `/channels` on the client. A channel never
exposes its `hmac_secret` through `/channels`.

Channels are **persisted in the store and managed at runtime** via the CRUD endpoints above — create,
edit, or remove a product's tap with no restart. Config/env channels (`TYPE0_CHANNELS`, or the config
file) are a **seed**: on boot a configured token is inserted only if absent, after which the store is
the source of truth (so runtime edits aren't clobbered on restart).

**Reply + handoff (what a triage bot does)**
```
POST /conversations/1/messages   { "content": "Here's how…", "type": "outgoing" }
PATCH /conversations/1           { "status": "open", "assignee_id": null }      # hand to humans
```

**Message object**
```json
{ "id": 11, "conversation_id": 1, "type": "outgoing", "content": "…", "private": false,
  "sender": { "type": "agent", "id": 3, "name": "Support" }, "content_type": "text",
  "created_at": "2026-11-27T06:21:56Z" }
```

**Conversation object**
```json
{ "id": 1, "channel": "web", "status": "open", "priority": "urgent",
  "contact": { "id": 42, "identifier": "nurse.jane", "name": "Jane" },
  "assignee_id": 3, "team_id": null, "labels": ["billing"],
  "attributes": { "tenant": "akld-central", "route": "/claims/acc45", "app_version": "1.8.2" },
  "first_response_at": "…", "resolved_at": null,   // omitted when unset
  "last_activity_at": "…", "created_at": "…" }
```

## 7. Vocabulary

- **status:** `pending` (bot/triage owns it) · `open` (needs a human) · `snoozed` · `resolved`.
- **priority:** `none` · `low` · `medium` · `high` · `urgent` (P1).
- **message type:** `incoming` (contact) · `outgoing` (agent/bot) · `activity` (system). `private: true`
  marks an internal note (never shown to the contact).
- **content_type:** `text` (v1). Reserved for `markdown`, `input_select`, etc. later.

## 8. Outbound webhooks (type0 → host)

A subscription = `{ url, secret, events[], include_outgoing? }`, per channel or global. By default
`message.created` is delivered **only for `incoming`** messages (triage loop-safety); an outbound
integration (e.g. an email sender, §14) sets `include_outgoing: true` to also receive `outgoing`
agent replies.

**Events:** `conversation.created`, `conversation.updated`, `conversation.status_changed`,
`message.created`, `message.updated`.

**Envelope**
```json
{ "event": "message.created", "timestamp": 1795760516, "delivery_id": "018f…",
  "data": { /* message or conversation object, §6 */ } }
```

**Signature headers**
```
X-Type0-Signature:  sha256=<hex(HMAC_SHA256(secret, "{X-Type0-Timestamp}.{raw_body}"))>
X-Type0-Timestamp:  1795760516
X-Type0-Delivery:   018f…
```
Verify over the **raw body**, constant-time, reject timestamps older than 300 s.

**Delivery:** POST JSON; success = 2xx. Retries: 3 attempts, exponential backoff (e.g. 10 s / 1 m /
10 m); after that the delivery is dropped and logged.

**Egress (deliberate difference, §12):** type0 does **not** hard-block private/loopback targets.
Self-hosting hosts legitimately point webhooks at internal addresses. Instead, egress is governed by a
config `webhook_allow` policy (`any` for a trusted single-box deploy, or an explicit allowlist), with a
warning when `any` is set. (Chatwoot's SafeFetch block is what prevented local `host.docker.internal`
delivery in the care0 validation.)

## 9. Triage hook (bot handoff)

A channel may name a **triage endpoint** (a webhook subscribed to `message.created`). When a channel
has one, new conversations start `status: pending`. type0 posts each incoming message to it; the host
runs its own triage (e.g. an LLM) and either:
- **answers** — `POST /conversations/{id}/messages {type:"outgoing"}` (conversation stays `pending`), or
- **hands off** — `PATCH /conversations/{id} {status:"open"}` (a human takes it).

type0 only forwards `type:"incoming"` messages to the triage endpoint (never its own `outgoing`),
preventing reply loops.

### 9.1 Routing & teams (built-in triage)

Besides the external hook, type0 has a built-in, config-driven router (`TYPE0_ROUTING`). It runs
**inline** when a conversation is created and on each incoming message, as *initial triage*: it only
fills fields that are still unset, so it never overrides an agent's (or an earlier rule's) decision,
and re-running it is a no-op once triaged.

```jsonc
{
  "auto_assign": true,                 // assign to the least-loaded active member of the routed team
  "default_team": "tier1",             // fallback once a message arrives and no rule named a team
  "suggest_articles": true,            // suggest matching help articles on the first incoming message
  "suggest_limit": 3,                  // max suggestions (default 3)
  "rules": [                           // evaluated in order; first rule to set a field wins that field
    { "match": { "any_keyword": ["down","outage","urgent"] },
      "set":   { "priority": "urgent", "team": "tier1" } },         // P1 identification
    { "match": { "product": "care0", "any_keyword": ["billing","invoice","refund"] },
      "set":   { "team": "billing" } },
    { "match": { "channel": "ch_kotahi" }, "set": { "team": "editorial" } }
  ]
}
```

- **`match`** — all present conditions must hold: `product`, `channel` (exact), `any_keyword`
  (case-insensitive substring; a keyword rule can't match the conversation-creation event, which has
  no text). **`set`** — `team` (by name) and/or `priority`.
- **Teams** are groups of agents (`/api/v1/teams`, membership below). A conversation carries a
  `team_id`; set it by rule, or by hand with `PATCH /conversations/{id} { "team_id": <id|null> }`.
- **`auto_assign`** picks the team member with the fewest non-resolved conversations (ties by id) and
  sets `status:"open"`. A team with no active members routes but stays unassigned.
- **`suggest_articles`** — on a conversation's first incoming message **before any reply exists** (no
  `outgoing`/`activity` message yet, so it fires at most once — and independently of whether routing
  auto-assigned a human; a `resolved` conversation is skipped), type0 keyword-searches **published**
  help articles (§13), ranks by keyword hits, and posts an `activity` note (history + agents) *and*
  emits an SSE event `articles.suggested` (`{ conversation_id, articles: [{slug,title,category}] }`)
  so the widget can render clickable suggestions. Loop-safe: the note is `activity`, never `incoming`.

**Team endpoints** (mutations require an admin agent or the service token):

| Method | Path | Purpose |
|---|---|---|
| `GET`/`POST` | `/api/v1/teams` | list / create (`{name}`, `409` on duplicate) |
| `GET`/`POST` | `/api/v1/teams/{id}/members` | list members / add (`{agent_id}`) |
| `DELETE` | `/api/v1/teams/{id}/members/{agent_id}` | remove a member |

## 10. Errors

```json
{ "error": { "code": "invalid_signature", "message": "signature mismatch" } }
```
`400` validation · `401` bad/absent credential · `403` forbidden · `404` not found · `409` conflict ·
`422` unprocessable · `429` rate-limited · `5xx` server. Webhook receivers return `401` on signature
failure, `2xx` on accept.

## 11. Versioning

`/api/v1` and `/api/public/v1`. Within v1: additive fields only; clients must ignore unknown fields.
Breaking changes ⇒ `/v2`, with v1 supported through a published deprecation window.

## 12. Deliberate differences from Chatwoot (and care0 adapter mapping)

Kept compatible in shape (so care0's validated `support_routes.rs` ports with small deltas):
- **Identity:** same `HMAC_SHA256(secret, identifier)` hex — **unchanged**.
- **Webhook signature:** same `sha256=HMAC(secret, "{ts}.{body}")` — **header renamed**
  `X-Chatwoot-Signature` → `X-Type0-Signature` (and `-Timestamp`/`-Delivery`).
- **Triage loop / handoff:** same `pending → open` semantics — **unchanged**.

Deliberately different:
- **Auth:** standard `Authorization: Bearer` instead of the `api_access_token` header.
- **Push:** **SSE** instead of ActionCable websockets (design.md §5).
- **Egress:** configurable `webhook_allow` instead of a hard private-IP block (§8).
- **Model:** a **conversation is the ticket** (status/priority/assignee/labels on it) — no separate
  ticket entity.

**care0 adapter deltas** (from the current Chatwoot-targeted code): rename the three verified headers,
switch the outbound token header to `Bearer`, and point `*_BASE_URL` at type0. The widget loader,
`/support/identity` HMAC, and `/support/webhook` verify/triage logic are otherwise unchanged.

## 13. Help center (self-serve deflection)

A knowledge base of **articles** staff author and end-users search before opening a conversation —
the cheapest ticket is the one a published article answers. An article is
`{ id, slug, title, body, category?, published, created_at, updated_at }`; `body` is Markdown/plain.

**Admin API** (`/api/v1`, authenticated; `delete` requires an admin):

| Method | Path | Purpose |
|---|---|---|
| `GET` | `/articles?q=&category=&include_drafts=` | list/search (drafts only with `include_drafts=true`) |
| `GET` | `/articles?...&visibility=` | …also filter by `visibility` (`public`/`internal`) |
| `POST` | `/articles` | create (`{title, body?, slug?, category?, published?, visibility?}`); slug auto-derived from title, `409` on duplicate |
| `GET`/`PATCH` | `/articles/{id}` | fetch / edit (any subset; empty `category` clears) |
| `DELETE` | `/articles/{id}` | delete (admin only) |

**Visibility.** Each article is `public` (default — served to end-users in the widget) or `internal`
(agent-only knowledge, e.g. an auto-generated code/design wiki). Internal articles are searchable by
agents through the Application API but are **never** returned by the public API or suggested to
end-users by triage.

**Public API** (no auth — only **published, public** articles are ever returned; a draft or internal
article is `404`):

```
GET /api/public/v1/help/articles?q=<text>&category=<c>&limit=<n>   → [ article … ]   # published only
GET /api/public/v1/help/articles/{slug}                           → article          # 404 if draft
```

Search is a case-insensitive substring over title + body (SQLite `LIKE` / Postgres `ILIKE`). The
embedded widget opens to this help center and offers chat as the fallback (`run({ help: false })`
opens straight to chat). Full-text ranking and per-product/locale scoping are future work.

## 14. Intake channels (email / async)

Tickets can arrive by more than the widget. type0 stays **provider-agnostic**: it owns no SMTP/IMAP.
A host's email provider (SendGrid Inbound Parse, Mailgun, Postmark, SES→SNS, …) is received by the
host's glue, which POSTs a **normalized** message to the intake API with the service token.

```
POST /api/v1/intake/email        (Bearer service token / admin)
{ "channel": "ch_support", "from": "jane@clinic.org", "from_name": "Jane",
  "subject": "Wrong invoice", "text": "My invoice is wrong…" }
→ 201 { "conversation_id", "message_id", "contact_id", "new_conversation" }
```

- The sender becomes a **contact** (found-or-created by email).
- The message threads onto the contact's **most recent non-resolved conversation on that channel**,
  or starts a new one (recency threading; the subject is kept as the opening line). Header-based
  threading (`Message-ID` / `In-Reply-To`) is a future refinement.
- The message is `incoming` and runs the **same routing + triage** as the widget (team / P1 /
  article suggestions).

A channel declares a `kind`: `"web"` (widget) or `"email"`. Email intake targets an `email` channel.

**Outbound (agent reply → email).** Two options:
- **Native SMTP** (`TYPE0_SMTP`): when configured, an agent's `outgoing` message on an **email-kind**
  channel is sent to the contact directly (subject `Re: your support request (#id)`), closing the loop
  with no host glue. Config: `{ host, port=587, username?, password?, from, from_name?, tls }` where
  `tls` is `starttls` (default), `tls`, or `none` (plaintext, dev only).
- **Webhook** (§8): without SMTP, a host email-sender subscribes with `include_outgoing: true`,
  receives the `outgoing` message, fetches `conversation.contact.email`, and sends it itself.

## 15. Reporting / metrics

`GET /api/v1/metrics?days=<n>` (any authenticated caller; `days` clamped 1–365, default 30) returns a
desk snapshot. Breakdown counts (`by_*`, `open`, message totals) are over **all** conversations;
`created` / `resolved` and the averages are over the trailing `days` window.

```jsonc
{
  "window_days": 30,
  "open": 42,                         // non-resolved right now
  "by_status":   [{ "key": "open", "count": 30 }, …],
  "by_priority": [{ "key": "urgent", "count": 3 }, …],
  "by_channel":  [{ "key": "ch_web", "count": 120 }, …],   // key = channel token
  "by_team":        [{ "id": 2, "count": 18 }, { "id": null, "count": 5 }],   // id null = no team
  "open_per_agent": [{ "id": 3, "count": 7 }, …],          // workload
  "created": 86, "resolved": 71,
  "avg_first_response_secs": 540,     // creation → first_response_at; null if none
  "avg_resolution_secs": 10800,       // creation → resolved_at; null if none
  "messages_incoming": 310, "messages_outgoing": 240, "messages_activity": 55,
  "sla_response_breached": 4,          // only present when TYPE0_SLA is set
  "sla_resolution_breached": 1,
  "csat_count": 62, "csat_avg": 4.3, "csat_satisfied": 55   // ratings, mean score, #≥4
}
```

Times are exact, from the `conversation.first_response_at` (stamped on the first agent reply) and
`resolved_at` (stamped on resolve, cleared on reopen) timestamps.

**SLA.** With `TYPE0_SLA = { "response_mins": 60, "resolution_mins": 480, "check_secs": 60 }`, the
metrics add `sla_response_breached` (open conversations older than the response target with **no**
reply yet) and `sla_resolution_breached` (open conversations older than the resolution target).

A background **breach monitor** (every `check_secs`, default 60) also fires an **`sla.breached`** event
— once per conversation per kind — delivered over SSE and to webhooks (§8):

```json
{ "event": "sla.breached",
  "data": { "conversation_id": 7, "kind": "response", "conversation": { … } } }
```

A subscription receives it by listing `sla.breached` in `events` (or an empty `events` = all). Breaches
are de-duplicated server-side, so a conversation is alerted at most once per kind (even across restarts).
Per-priority targets, medians (vs. means), and a true deflection rate are future refinements.

## 16. Audit trail & request logging

Every **state-changing** Application-API call appends one immutable `audit_log` row: `at`, actor
(`actor_kind` ∈ `agent`/`service`/`system`, `actor_id`, `actor_label`), `action` (a dotted verb like
`article.delete`), `entity_type` + `entity_id`, a human `summary`, and best-effort client `ip` (from
`X-Forwarded-For`/`X-Real-IP`). Covered actions: `article.{create,update,delete}`,
`channel.{create,update,delete}`, `conversation.{create,update}`, `team.{create,member_add,member_remove}`,
`agent.create`. (Message bodies are already persisted verbatim in `messages`, so per-message replies are
not re-audited.) Writes are best-effort — an audit failure is logged but never fails the request.

```
GET /api/v1/audit?entity_type=&action=&actor_id=&limit=   (admin / service token; newest first)
  → [ { id, at, actor_kind, actor_id, actor_label, action, entity_type, entity_id, summary, ip } ]
```

Separately, the server emits one INFO **access-log** line per HTTP request (target `type0::access`):
method, path, status, latency-ms, and client ip.
