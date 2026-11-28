# Proactive outreach — Signals → Problems → outreach

> Status: design / RFC. Not yet built. Flagship of the "accountable, deflection-first desk" direction.

Today a desk is reactive: a customer notices something broke, writes in, and an agent responds. This
design inverts that. Product **telemetry and errors** (a spike of 404s, slow page loads, a failing
endpoint) flow into type0, get **grouped into a Problem**, and are **surfaced to agents** who reach out
to the affected customers — often before anyone files a ticket. The desk becomes an outbound channel,
not just an inbox.

The key reframing: this is a **detection** feature. The headline isn't "auto-blast customers" — it's
"turn the signals you already emit into proactive outreach, with a human in the loop."

## Why type0 can do this cheaply

Most of the machinery already exists:

- **Contacts + channels** with a signed-identity model (`channel_token` + `hmac_secret`, the widget's
  `identity_required` flow) — the basis for attributing an error event to a real customer.
- **SMTP sender + channels** — the reach-out path (email, or in-widget).
- **Conversation-creation API** — outreach materialises as ordinary conversations.
- **Triage planner** (agent-bot webhook) — can rank severity and draft outreach copy.
- **Public help API + Markdown renderer** — a public status page with no new rendering work.
- **SLA breach monitor** — the pattern for a background correlator/notifier.
- **Audit + access logging** — type0's *own* health signal (see "Two sources" below).
- **Semantic embeddings** — later, to cluster noisy error messages into one Problem.

The genuinely new parts are a **`Signal`** ingest path, a **`Problem`** entity to group them, and an
agent surface + status page on top.

## Concepts

- **Signal** — one telemetry/error observation: `{kind, route, severity, count, first_seen, last_seen,
  source, identity?, meta}`. Posted by the monitored product's RUM / error tracker / APM / alert rules.
  Ephemeral fuel; not shown to agents directly.
- **Problem** — an incident affecting *many* contacts, distinct from a one-customer **Conversation**.
  Signals are correlated into Problems. A Problem is what agents triage and what a status page shows.
- **Conversation** (existing) — a Problem can spawn outreach conversations (one per affected contact,
  or a broadcast). A conversation carries its `problem_id` so updates and context stay linked.

`Problem` is the keystone: it also underpins the "map of problems" view, cross-org tickets, and
per-category recurrence tracking from the broader feature list.

## Two sources (be precise about "telemetry and auditing")

1. **External product telemetry — the primary fuel.** The 404s and slow page loads live in the
   *customer's product* (e.g. care0), not in type0. That product pushes Signals into type0's ingest
   endpoint. This is where the value is.
2. **type0's own audit + access logs — secondary, narrow.** These describe *type0's* health (a 5xx
   spike on a handler, a failing channel, a webhook erroring). A lightweight internal collector can
   raise Problems *about type0 itself* and feed a status page about type0. Useful dogfood, but it does
   **not** see the customer's product errors. Keep the two scopes clearly separate.

## The pipeline

```
product telemetry ─▶ POST /signals ─▶ correlate (kind, route, window) ─▶ Problem
                                                                            │
                        agent reviews the Problems view / map ◀────────────┘
                                                                            │
                        "Reach out" (agent-gated) ─▶ conversations to affected contacts
                        "Publish status" ─────────▶ public status page
```

### 1. Ingest — `POST /api/v1/signals`
Authenticated (service token, or a dedicated ingest token). Accepts one Signal or a batch:

```json
{ "kind": "http_error", "route": "/billing", "severity": "critical",
  "count": 47, "first_seen": "…", "last_seen": "…",
  "source": "care0-web",
  "identity": { "channel_token": "ch_web", "external_id": "acct_123", "sig": "<hmac>" },
  "dedup_key": "care0-web:404:/billing",
  "meta": { "status": 404, "p95_ms": 0 } }
```

- **Idempotent** by `dedup_key`: repeated posts update `count`/`last_seen`, never duplicate.
- `kind` ∈ `http_error | slow_response | js_error | availability | custom`.
- `identity` is optional (see attribution). `meta` is free-form per kind.

### 2. Correlate into a Problem
type0 groups incoming Signals by `(kind, normalized_route)` within a rolling window into one Problem,
accumulating `affected_count`, the attributed-contact set, and a volume timeline. A **threshold**
(distinct-affected or rate) promotes a Problem from "watching" to "surfaced" so one slow endpoint is
one Problem, not 10k rows and not a storm. (Later: semantic grouping of `js_error` messages via the
existing embeddings, so "Cannot read X of undefined" variants collapse.)

### 3. Surface to agents
A **Problems view** (or the treemap map): open Problems ranked by `affected_count × recency`, each
showing route, severity, a volume sparkline, age, and the attributed affected contacts (with how many
are *this agent's* accounts). Triage by the shape of the trouble, not row-by-row.

### 4. Outreach — **agent-gated by default**
From a Problem, an agent clicks **Reach out** → type0 opens a conversation per affected contact (or a
single broadcast), **pre-drafted by the planner**, referencing the Problem ("We noticed `/billing` was
failing for your account between 09:12–09:40; here's status"). The agent reviews and sends.
- **Idempotent per `(problem, contact)`** — never message the same contact twice for one Problem.
- **Auto-notify** (skip the human) is config-gated, `severity = critical` + confirmed only, with a rate
  cap, and **off by default**. Auto-blasting on a noisy signal is how you email 5,000 people about a
  false alarm.

### 5. Public status page
`GET /api/public/v1/status` (+ `/status/{problem_slug}`): the **public** Problems with current state and
a timeline of updates, rendered through the Markdown renderer, no auth. type0 becomes the outbound
status channel as well as the inbox. A Problem update can also broadcast to all affected contacts.

## Attribution — the make-or-break

A raw 404 is an *event*; "reach out to them" needs to know *which contact* hit it.

**Default (recommended): reuse the widget's signed identity.** Telemetry events carry
`{channel_token, external_id, sig}`, where `sig` is the same HMAC (over `external_id` with the
channel's `hmac_secret`) the widget already uses for `identity_required`. type0 verifies it and
find-or-creates the contact. This reuses an existing, audited mechanism and means no new trust model.

- **Attributed signals → targeted outreach** to the real affected contacts.
- **Unattributed signals** still form a Problem (anonymous) that powers the **status page** and
  aggregate counts — you just can't DM the three affected accounts. Graceful degradation, not failure.

This one decision shapes the build, so it's called out as the primary open question below.

## Data model (sketch)

```
signals:  id, kind, route, severity, count, first_seen, last_seen, source,
          contact_id (nullable, from verified identity), problem_id, dedup_key (unique), meta(json)
problems: id, slug, title, kind, route, status(watching|open|mitigating|resolved),
          severity, affected_count, first_seen, last_seen, product/channel, public(bool),
          summary(markdown), team_id (nullable), created_at, updated_at
problem_contacts: problem_id, contact_id, first_seen, outreach_conversation_id (nullable)
```

Conversations gain a nullable `problem_id`. Migration adds `signals`, `problems`, `problem_contacts`
(SQLite + Postgres, append-only migrator — same as everything else).

## Safety / degradation

- **Agent-gated outreach** is the default guard against false-alarm blasts.
- **Dedup + thresholds** keep a telemetry storm from becoming a Problem storm.
- **Outreach idempotency** per `(problem, contact)` prevents double-messaging.
- **Attribution failure** degrades to an anonymous Problem; the status page still works.
- **SMTP/channel down** fails visibly and the outreach is retryable (reuse existing send semantics).

## Phasing

- **v1** (shipped) — `Signal` ingest + `Problem` correlation + the Problems view + **agent-gated
  outreach** (opens conversations) + **signed-identity attribution**. care0's monitoring is the first
  caller.
- **v2** (shipped) — **public status page** (`/status`, no auth, served + `GET /api/public/v1/status`)
  + Problem **publish toggle** + agent-authored **update timeline** with optional **broadcast** to the
  affected contacts' outreach conversations.
- **v3** (self-health shipped) — the **type0 self-health collector**: the access-log middleware turns
  type0's own 5xx responses and any response slower than `slow_ms` into internal Problems
  (`source = "type0"`, no customer attribution), config-gated by `TYPE0_SELF_HEALTH` and deduped per
  `(kind, route)` per minute. Still to do: gated auto-notify for critical confirmed Problems; semantic
  grouping of `js_error`s via embeddings; the treemap map; per-category recurrence budget.

## Non-goals
- type0 **consumes** signals; it is not a monitoring/APM/RUM system and won't collect telemetry itself.
- No co-browse / WebRTC.
- The conversation model is not replaced — outreach *is* a conversation, linked to its Problem.

## Open decisions
1. **Attribution mechanism** — confirm reuse of the widget's signed identity (recommended) vs an
   account→contact mapping table vs both.
2. **Dedup key ownership** — caller-supplied `dedup_key` (recommended) vs type0-derived from
   `(source, kind, route)`.
3. **Outreach shape** — N per-contact conversations (recommended; each is independently workable) vs a
   single broadcast object with per-recipient state.
