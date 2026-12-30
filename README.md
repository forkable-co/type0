<p align="center">
  <img src=".github/banner.svg" alt="type0 — helpdesk" width="100%">
</p>

<p align="center">
  <img src="https://img.shields.io/badge/helpdesk-0f766e?style=flat-square&labelColor=0f766e" alt="helpdesk">&nbsp;
  <img src="https://img.shields.io/badge/license-MPL--2.0-2563eb?style=flat-square" alt="MPL-2.0">&nbsp;
  <img src="https://img.shields.io/badge/deploy-self--hosted-16a34a?style=flat-square" alt="self-hosted">&nbsp;
  <img src="https://img.shields.io/badge/stack-Rust%20·%20React-475569?style=flat-square" alt="Rust · React">&nbsp;
  <a href="https://github.com/forkable-co/suite"><img src="https://img.shields.io/badge/%E2%AC%A2%20forkable%20suite-0f766e?style=flat-square&labelColor=0b1020" alt="part of the forkable suite"></a>
</p>

A lean, sovereign, self-hostable **helpdesk / support tool for the social sector**.

> **Status: working.** Core product is built and runs on Postgres: help-center
> deflection, embeddable help-first widget, multi-product unified agent queue, rule-based routing
> (P1 detection, least-loaded auto-assign), per-agent auth with hardened sessions, teams, and a
> Docker/compose deploy. Licensed **MPL-2.0**, like the rest of the 0 suite (see `LICENSE`).

## Why

Under-resourced organisations need a support tool they can run on a tiny box, keep their data inside,
read the source of, and never hit a license wall on. Chatwoot is capable but heavy (Rails + Sidekiq +
Postgres + Redis, ~4 GB, open-core with paywalled features). type0 aims for **one small Rust binary +
one database** — Raspberry-Pi-deployable, offline-first, no lock-in.

## Shape

- **Standalone service.** Not welded to any host app. [care0](https://github.com/alex-poor/care-platform)
  is the first integrator and reference adapter, not the owner.
- **Portable by contract.** A stable, documented integration surface (embeddable widget + REST +
  HMAC-signed webhooks + host-vouched identity) is the spine — hosts integrate the same way regardless
  of internals.
- **Configurable via seams, not forks.** Auth, AI triage, storage, tenancy, channels, routing and
  branding are pluggable traits resolved from one config file.

## Stack (decided)

- **HTTP:** `axum` (tokio / tower / hyper).
- **Storage:** `sqlx` on **Postgres** — one enforced backend behind the `Store` trait.
- **AI triage:** optional, bring-your-own provider (OpenAI-compatible / Anthropic / local / off).
- **Real-time:** transport TBD (SSE vs websockets — see `docs/design.md`).

## Run (dev)

```sh
cargo run -p type0-server      # serves on :4000; set TYPE0_DATABASE_URL to a postgres:// URL
```

Agent dashboard: open `http://localhost:4000/app` (queue → conversation → reply, live over SSE).
Postgres instead of SQLite: `TYPE0_DATABASE_URL=postgres://user:pass@host/db`.

**One desk, many products.** A single type0 instance serves several products at once (care0, kotahi,
…) — each embeds the widget with its own channel token, every conversation is stamped with the channel
it arrived on, and the dashboard shows **one unified queue with a product tag per conversation** plus a
product filter. Channels are **managed at runtime** (dashboard → *Channels* tab, or `POST/PATCH/DELETE
/api/v1/channels`) — add or edit a product's tap with no restart. Config/env channels are a seed
(inserted on boot only if absent; the store is the source of truth thereafter). Give each channel a
`label` and `product`:

```jsonc
TYPE0_CHANNELS='[
  {"token":"ch_care0","product":"care0","label":"care0 web","hmac_secret":"…","identity_required":true},
  {"token":"ch_kotahi","product":"kotahi","label":"kotahi web","hmac_secret":"…"}
]'
```

**Agents sign in** (per-agent auth). Each human has an email + password (hashed with Argon2id); the
dashboard logs in for a revocable session token. Bootstrap the first admin, then others are created
in-app (admin or service token) via `POST /api/v1/agents`:

```sh
TYPE0_SEED_AGENT="admin@example.org:choose-a-password:Alex Admin" cargo run -p type0-server
```

The `/api/v1` surface accepts either the service `TYPE0_API_TOKEN` (host backends, integrations) or an
agent session token. Sessions are **sliding** (default 7-day TTL, `TYPE0_SESSION_TTL_SECS`, extended on
use; expired ones swept hourly) and can be rotated with `POST /auth/refresh`. Conversations are
assigned via `PATCH /conversations/{id}` with `assignee_id` (a number to assign, `null` to unassign);
the dashboard has **Assign to me** and a **Mine** filter.

**Teams + routing.** Group agents into **teams** (`/api/v1/teams`) and let type0 triage automatically:
`TYPE0_ROUTING` is an ordered ruleset that routes a conversation to a team, raises its priority (P1
keyword detection), and — with `auto_assign` — hands it to the **least-loaded** member of that team.
Rules match on product / channel / keywords and run as initial triage (only fill unset fields):

```jsonc
TYPE0_ROUTING='{
  "auto_assign": true,
  "default_team": "tier1",
  "suggest_articles": true,
  "rules": [
    {"match": {"any_keyword": ["down","outage","urgent"]}, "set": {"priority":"urgent","team":"tier1"}},
    {"match": {"product":"care0","any_keyword":["billing","invoice","refund"]}, "set": {"team":"billing"}},
    {"match": {"channel":"ch_kotahi"}, "set": {"team":"editorial"}}
  ]
}'
```

The dashboard shows a team chip per conversation, a team filter, and a per-conversation team selector.

**Reporting.** `GET /api/v1/metrics?days=30` returns a desk snapshot — open/created/resolved volumes,
breakdowns by status / priority / product / team, open-per-agent workload, message counts, and
exact average first-response and resolution times (from per-conversation `first_response_at` /
`resolved_at` timestamps). Set `TYPE0_SLA={"response_mins":60,"resolution_mins":480,"check_secs":60}` to add SLA breach counts and
a background monitor that fires an **`sla.breached`** webhook/SSE event (once per conversation per kind)
the moment a conversation crosses its target. The dashboard's **Overview** tab renders the counts.

**CSAT.** After a conversation is resolved, the widget asks the contact for a 1–5 star rating
(`POST …/conversations/{id}/csat`). It lands on the conversation and rolls up in the metrics
(`csat_count`, `csat_avg`, `csat_satisfied`) and the Overview tab.

**Email / async intake.** Tickets can arrive by more than the widget. type0 owns no SMTP — a host's
email provider (SendGrid, Mailgun, Postmark, SES, …) is received by the host's glue, which POSTs a
normalized message to `POST /api/v1/intake/email` (`{channel, from, subject?, text}`). It becomes an
`incoming` message — threaded onto the sender's recent open conversation or a new one — and is routed
and triaged exactly like a widget chat. Create the channel with `kind: "email"`. Agent replies go back
out either via **native SMTP** (set `TYPE0_SMTP`, below — type0 sends the email itself) or, without
SMTP, via a webhook (`include_outgoing: true`) the host turns into an email.

Each article has a **visibility**: `public` (served to end-users in the widget) or `internal`
(agent-only knowledge — searchable in the dashboard, never shown to end-users). Internal is intended
for things like an auto-generated code/design wiki that helps agents but isn't customer-facing.

**Help center (self-serve deflection).** Staff author **articles** (dashboard → *Help Center* tab, or
`POST /api/v1/articles`); the embedded widget opens to a searchable help center and offers chat only as
the fallback, so a published article can answer a question before it becomes a ticket. With routing's
`suggest_articles` on, the bot also **suggests matching articles mid-chat** on the first incoming
message. Public read API returns **published** articles only:

```
GET /api/public/v1/help/articles?q=password       # case-insensitive search, published only
GET /api/public/v1/help/articles/<slug>           # 404 for drafts
```

**Config file (optional).** Instead of packing structure into env vars, drop a `type0.toml` next to the
binary (or point `TYPE0_CONFIG` at one) — see [`type0.toml.example`](type0.toml.example). Channels,
routing and webhooks are native TOML there. Any `TYPE0_*` env var still **overrides** the file, so
secrets can stay in the environment while structure lives in the file.

Config (env): `TYPE0_CONFIG` (path to a TOML config file), `TYPE0_BIND_ADDR`, `TYPE0_DATABASE_URL`, `TYPE0_API_TOKEN` (service Bearer for the
Application API; unset = open, dev only), `TYPE0_SEED_AGENT` (`"email:password:Name"`, first admin),
`TYPE0_SESSION_TTL_SECS` (agent session lifetime, default 604800),
`TYPE0_SMTP` (`{host, port, username?, password?, from, from_name?, tls}` — outbound email on email channels),
`TYPE0_SLA` (`{response_mins, resolution_mins}` — SLA breach metrics),
`TYPE0_CHANNELS` (`[{"token","hmac_secret","identity_required","label","product"}]`),
`TYPE0_ROUTING` (`{auto_assign, default_team, rules:[{match,set}]}`),
`TYPE0_WEBHOOKS` (`[{"url","secret","events":[...]}]`).

Embed the widget in a host page:

```html
<script src="https://help.example.org/widget/v1/sdk.js"></script>
<script>
  window.type0.run({ channelToken: "ch_web", baseUrl: "https://help.example.org" });
  // after the host authenticates the user (identifier_hash computed server-side):
  window.type0.setUser("user-123", { name: "Jane", identifier_hash: "<hmac>" });
</script>
```

## Deploy

One small binary + one database. The image embeds all web/widget assets, so it's the only thing to ship.

```sh
cp deploy.env.example .env      # set TYPE0_API_TOKEN and TYPE0_SEED_AGENT at minimum
docker compose up -d --build    # single box: SQLite on a named volume (type0-data)
```

type0 is then on `http://<host>:4000` — agent dashboard at `/app`, widget SDK at `/widget/v1/sdk.js`.
Put it behind a reverse proxy (Caddy/nginx/Traefik) for TLS; the widget needs HTTPS in production.

Postgres instead of SQLite (multi-tenant / larger installs):

```sh
# in .env: TYPE0_DATABASE_URL=postgres://type0:<pw>@postgres/type0  and POSTGRES_PASSWORD=<pw>
docker compose --profile postgres up -d --build
```

Local semantic / hybrid search (no cloud key) — full-text (BM25) search works out of the box; this
adds the semantic tier via a bundled Ollama running `qwen3-embedding:0.6b`:

```sh
docker compose --profile embed up -d --build
docker compose exec ollama ollama pull qwen3-embedding:0.6b   # once
# in .env: TYPE0_EMBEDDINGS={"provider":"ollama","model":"qwen3-embedding:0.6b","base_url":"http://ollama:11434/v1"}
docker compose --profile embed up -d                          # restart type0 to pick up the var
```

The connector is OpenAI-compatible, so you can point `TYPE0_EMBEDDINGS` at your own vLLM / LM Studio /
gateway instead. If the embedder is unset or unreachable, search degrades to BM25 and the dashboard
shows a banner — it never breaks.

**Schema migrations** run automatically on boot: an append-only, versioned migrator (tracked in a
`_type0_migrations` table) applies any unapplied steps inside a transaction, on both SQLite and
Postgres — so upgrading the image safely evolves an existing database. Data lives in the `type0-data`
(SQLite) or `pg-data` (Postgres) volume; back those up.

> Image note: the runtime is `debian-slim` running as a non-root user. A static-musl / multi-arch
> (arm64 for Raspberry Pi) image is a planned size optimisation.

## Docs

- [`docs/design.md`](docs/design.md) — full design: contract, seams, architecture, roadmap, open
  questions.
- [`docs/contract.md`](docs/contract.md) — the Phase-1 integration contract (provider API: widget,
  REST, webhooks, identity + signature schemes).

## Layout (planned)

```
type0-core      pure domain (tickets, messages, routing rules, state machine) — no I/O
type0-server    axum HTTP host (thin binary over lib): REST, widget loader, webhook dispatch
type0-store     Store trait + SQLite and Postgres impls (sqlx)
type0-auth      AuthProvider adapters (HMAC-vouch, OIDC, API key, anon)
type0-ai        TriageProvider trait + impls (optional)
widget/         embeddable JS widget + loader (no framework)
web/            agent dashboard SPA
```

## Part of the forkable suite

`type0` is one piece of the **[forkable suite](https://github.com/forkable-co/suite)** — a self-hostable alternative to Microsoft&nbsp;365 / Google&nbsp;Workspace, built for NGOs and the social sector. One sign-in (Keycloak), one content plane (file0), your server.

[suite](https://github.com/forkable-co/suite) · [gateway](https://github.com/forkable-co/gateway) · [id0](https://github.com/forkable-co/id0) · [file0](https://github.com/forkable-co/file0) · [word0](https://github.com/forkable-co/word0) · [grid0](https://github.com/forkable-co/grid0) · [pdf0](https://github.com/forkable-co/pdf0) · [plan0](https://github.com/forkable-co/plan0)
