# type0 — design

> Status: **design, pre-build** (2026-11-27). Private. Originated from the care0 support-tool
> evaluation, where the integration contract below was validated end-to-end against Chatwoot.

## 1. Goals & non-goals

**Goals:** a lean, sovereign, self-hostable helpdesk the social sector can actually run and own.
One small Rust binary + one DB; offline-first; data stays local; no lock-in; portable by a stable
contract; configurable without forking.

**Non-goals (v1):** feature-parity with Chatwoot. The long tail (reporting, CSAT, SLA timers, every
channel, mobile apps) is deferred behind seams, not built upfront.

## 2. The keystone — a stable integration contract

Portability lives on the seam between the service and whatever embeds it. It is deliberately
**Chatwoot-shaped** (validated there) so existing integrations and muscle memory port cheaply. Four
parts:

1. **Widget + identity.** Framework-agnostic JS widget + server-rendered loader. The host vouches for
   the user via `setUser(identifier, { identifier_hash })`, where
   `identifier_hash = HMAC-SHA256(channel_secret, identifier)` computed host-side.
2. **REST API.** `contacts`, `conversations`, `messages`, `tickets` with `status` / `priority` /
   `assignee` / `labels`. Token-authenticated, versioned.
3. **Outbound webhooks.** `ticket.created`, `message.created`, `status.changed`, … signed
   `X-Signature: sha256=HMAC(secret, "{timestamp}.{body}")`.
4. **Inbound triage hook.** A webhook the host answers to run its own triage and reply via REST
   (pending → open handoff).

care0's `support_routes.rs` already implements the **consumer** half of all four. Phase 1 is to pin
this contract as type0's **provider** spec.

## 3. Configurable via seams (traits + one config file)

| Seam (trait) | Default | Alternatives |
|---|---|---|
| `AuthProvider` | HMAC-vouch (host signs the user) | OIDC/JWT, API key, anon-email intake |
| `TriageProvider` | off | OpenAI-compatible, Anthropic, local Ollama, or delegate-to-host hook |
| `Store` | SQLite | Postgres (+ RLS) |
| `Tenancy` | single-tenant | multi-tenant + row-level `tenant_id` |
| `Theme` | built-in | data-driven brand/logo/colors (white-label) |
| `Channel` | web widget + API | email / Telegram / … adapters (later) |
| `RoutingRules` | none | config-driven rules (priority/P1, team routing) |
| `Notifier` | none | webhook / email |

## 4. Stack decisions

- **HTTP: `axum`** (tokio / tower / hyper). Mature, middleware via tower, first-class SSE *and*
  websockets, shared idioms with care0. The right default; no serious contender for this shape.
- **Storage: `sqlx`, SQLite + Postgres both first-class.**
  - **Honest caveat:** "both first-class" is not free. sqlx's compile-time query checking is
    per-backend, and SQL dialects differ (types, `UPSERT`/`ON CONFLICT`, `RETURNING`, migrations,
    booleans/time). Keep DB access behind the **`Store` trait** with per-backend implementations, and
    keep core domain logic (`type0-core`) **I/O-free and backend-agnostic**. Use two migration sets
    (`migrations/sqlite`, `migrations/postgres`). This is the cost of the Pi-to-platform range — worth
    it, but budget for it from day one rather than retrofitting.
  - SQLite = the differentiator for tiny deployments; Postgres = multi-tenant/platform.

## 5. Real-time transport — SSE vs websockets

What actually needs pushing: **an agent's reply appearing in the visitor widget**, and **a new
message/ticket appearing in the agent dashboard**. Both are **server → client**. Client → server
(sending a message, changing status) is ordinary HTTP POST. Only *typing indicators* and *presence*
want client → server streaming.

### Server-Sent Events (SSE)
**Pros**
- Plain HTTP (`text/event-stream`) — no protocol upgrade; sails through proxies, CDNs, corporate
  firewalls and `curl`. Big deal for under-resourced/locked-down org networks.
- Trivial in axum (`Sse<impl Stream>`); trivial on the client (`EventSource`) with **built-in
  auto-reconnect + `Last-Event-ID`** resume.
- Cheap on the server: one-way streams, no per-socket read loop; plays nicely with load balancers.
- Auth is just a normal request (cookie/bearer) — no bespoke upgrade-time auth.

**Cons**
- One-way only; client → server still needs a separate POST (fine for our shape).
- Each stream is an HTTP connection; over **HTTP/1.1** browsers cap ~6 per origin — mostly a non-issue
  with one stream per tab and **HTTP/2** (Caddy gives us that) multiplexing lifts it.
- No native binary frames (we're sending JSON/text anyway).
- Typing/presence need a side-channel (periodic POST), slightly clunkier.

### WebSockets
**Pros**
- Full-duplex, low-latency both directions — the clean fit for typing indicators, presence, and future
  interactive/real-time features.
- One connection carries everything; binary frames available (attachments streaming later).

**Cons**
- Protocol upgrade: more prone to being broken by proxies/old corporate gateways — exactly the
  environments social-sector orgs run in.
- You own the hard parts: reconnect/backoff, heartbeats/ping-pong, resume-after-drop, and
  **upgrade-time auth** (can't rely on normal cookies cleanly) — all hand-rolled.
- Heavier server model (stateful read loop per socket); trickier behind some load balancers.
- More moving parts to get right for a product whose whole pitch is "simple to run."

### Recommendation
**SSE for v1** (server→client push) + ordinary POST for client→server, including a lightweight
`POST /typing` if we want typing indicators early. It matches our actual data flow, survives hostile
networks, and is the least oper/client code. **Revisit websockets** only when real-duplex features
(live presence, collaborative agent view) justify the complexity — and the `Channel`/transport layer
should be abstracted so that swap is localized, not a rewrite.

## 6. Architecture

Cargo workspace (thin-binary-over-lib, mirroring care0's conventions):
- `type0-core` — pure domain: tickets, messages, routing-rule evaluation, state machine. **No I/O.**
- `type0-server` — axum host (thin `main.rs` over `run()`): REST, widget loader, SSE, webhook dispatch.
- `type0-store` — `Store` trait + SQLite and Postgres impls (sqlx), per-backend migrations.
- `type0-auth` — `AuthProvider` adapters.
- `type0-ai` — `TriageProvider` trait + impls (optional cargo feature).
- `widget/` — embeddable JS widget + loader (no framework).
- `web/` — agent dashboard SPA (the product-making UI).

Config: one typed struct (serde + figment) from file + env; sane single-tenant SQLite defaults.

## 7. Honest hard parts

- **The agent dashboard SPA** is the real product and the biggest lift — it can't borrow a host's UI.
- **Dual-backend storage** roughly doubles the DB test surface (§4 caveat).
- **i18n + accessibility** are day-one commitments (global, multilingual sector), not retrofits.
- **Open-sourcing is a standing commitment** — governance, security, releases, community.
- **Scope discipline** — ship seams, defer the long tail.

## 8. Roadmap (each phase independently useful)

1. **Contract spec** — pin the widget + REST + signed-webhook + identity provider surface. Cheapest,
   highest-leverage; care0's adapter already consumes it.
2. **Headless core service** — tickets/messages/REST/webhooks/widget-loader/HMAC-identity/config,
   SQLite + Postgres, SSE push. No agent UI yet; a host (care0) can drive it.
3. **Agent dashboard SPA** + KB + rules engine + i18n.
4. **Channels (email), reporting, polish, public release** — license, docs, demo, Chatwoot importer.

## 9. Open questions

- **License / governance:** deferred until the non-profit / forkable model is decided (repo stays
  private meanwhile). Apache-2.0 vs MIT when the time comes.
- **Multi-tenant model:** per-tenant isolation vs. shared tables + `tenant_id` + RLS (Postgres).
- **KB storage:** dedicated articles store vs. rendering external Markdown.
- **Widget distribution:** bundled JS served by `type0-server` vs. a published npm package.
