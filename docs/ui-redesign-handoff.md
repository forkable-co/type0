# type0 UI Redesign — Design Session Handoff

**Prepared:** 2026-11-29 · **Audience:** whoever runs the design session (designer / design tool / focused build session)
**Repo:** `forkable-co/type0` · **UI lives in:** `crates/type0-server/web/` + `crates/type0-server/assets/sdk.js`

---

## 1. What type0 is

A lean, **self-hostable helpdesk / support tool for the social sector** — "conversations-as-tickets." It runs on a tiny box (SQLite *or* Postgres, single Rust binary, no external services required). The product is built and working; this is a **UI/visual redesign**, not a product rebuild. The backend and information architecture stay as-is unless the session surfaces a reason to change them.

Positioning words to honor in the visual language: **sovereign, lean, fast, trustworthy, calm.** Users are often under-resourced orgs and non-specialist agents — clarity beats cleverness.

---

## 2. Surfaces & audiences (3 distinct UIs)

| # | Surface | Who | Where | Current theme |
|---|---------|-----|-------|---------------|
| A | **Agent dashboard** | Support agents & admins | `/app` (SPA) | Dark only |
| B | **Embeddable widget** | End-customers on a *host* app (e.g. care0) | `/widget/v1/sdk.js` injected into 3rd-party sites | Light only |
| C | **Public status page** | Anyone (public incidents) | `/status` | Dark only |

> ⚠️ **The headline problem: these three share nothing.** Three different, *hardcoded* color systems, three different visual languages, zero shared tokens. A redesign's first job is to make them feel like one product.

---

## 3. Current-state inventory

### A. Agent dashboard — `crates/type0-server/web/{index.html, app.js, styles.css}`
Single-page app, vanilla HTML/CSS/JS (no framework, no build step). 6 top-level views switched by a nav bar in the header:

1. **Queue** — two-pane master/detail: conversation list (fixed 340px) + thread/composer. Filters: product, status, priority, assignee, team. The core agent workflow.
2. **Overview** — desk metrics: stat tiles (grid) + breakdowns (by status/priority/team/channel), windowed 7/30/90 days.
3. **Help Center** — article list + editor, with a rendered reader (Markdown→HTML) and an "Updated 🕒" timestamp. Public/internal visibility, publish toggle.
4. **Channels** — widget channel (product) config: token, kind, product, label, identity-required, hmac_secret. Shows the embed snippet.
5. **Problems** — proactive-outreach incidents correlated from telemetry signals; list + detail with status, "on status page" toggle, "Reach out," affected-contacts table, and a status-update composer + timeline.
6. **Audit** — full audit trail table (when / actor / action / entity / detail).

**Shell:** top header = wordmark (`type0 agent`) + view nav + **login box sitting inline in the header** (email/password/sign-in) + connection indicator.

**Layout patterns:** most views are a fixed **340px left list + flex detail pane**. Overview and Audit are single scrolling columns. No responsive behavior; no mobile layout; panels assume a wide desktop.

### B. Embeddable widget — `crates/type0-server/assets/sdk.js` (278 lines)
A floating launcher (💬 bubble, bottom-right, `#1f6feb`) opening a **360×520 light panel**: help-article search → article reader → "Still need help? Chat" → chat thread → CSAT star rating. Signed-identity aware.

> ⚠️ **All widget styling is inline `cssText` strings inside the JS** (e.g. `"background:#1f6feb;color:#fff;…"`). It uses **no CSS variables and cannot be themed or brand-matched** by the host app. Hardcoded blue, hardcoded light. This is the least flexible surface and the one most visible to end-customers.

### C. Public status page — `crates/type0-server/web/status.html` (self-contained)
Standalone dark page: incident list → incident detail with Markdown-rendered updates timeline. Its own inline `<style>` block, its own copy of the color tokens. "All systems operational" empty state.

---

## 4. What's wrong today (grounded, not vibes)

1. **No shared design system.** Tokens are copy-pasted hex across `styles.css`, `status.html`, and (worse) inline in `sdk.js`. Changing the brand = editing 3 files by hand; the widget can't be changed at all without touching JS.
2. **Three clashing themes.** Agent dash dark, widget light, status dark — a customer who sees the widget then lands on the status page sees two different products.
3. **Dark-only agent dashboard.** No light mode. Social-sector staff often want (or are mandated) light/high-contrast. No theme toggle, no `prefers-color-scheme`.
4. **Not responsive.** Fixed 340px panels and `%`-width message bubbles; unusable on narrow/tablet. Agents on cheap laptops / small screens are the target users.
5. **Inline styles bleeding into markup.** `index.html` has `style="…"` attributes scattered through it (padding, flex-direction, textarea styling). Hard to restyle, impossible to theme cleanly.
6. **Login lives in the header bar.** The sign-in box is wedged into the top nav — awkward, and there's no real auth'd/unauth'd shell distinction.
7. **Accessibility gaps.** Emoji as functional icons (↻ refresh, 💬, 🕒, ☆); status conveyed by **color alone** (chips); no visible focus system; no ARIA; unknown contrast ratios.
8. **Visual hierarchy is flat.** Everything is the same 14px on near-black panels with hairline `#30363d` borders — the "trainwreck" feeling the dashboard had came from weak hierarchy + layout bugs, not just CSS bugs. Density is high but unstructured.
9. **No empty/loading/error states designed.** Panels start blank or with muted one-liners.

---

## 5. Goals & non-goals

**Goals**
- One coherent visual identity across all three surfaces.
- A **single, documented token set** (color, type, space, radius, elevation) that all three consume — including the widget.
- Light **and** dark themes for the agent dashboard; `prefers-color-scheme` + manual toggle.
- A responsive agent dashboard (works down to tablet; graceful on mobile for triage).
- Clear visual hierarchy and calmer density in the Queue (the screen agents live in).
- A **brandable widget** so host apps (care0, etc.) can match their own colors.
- Designed empty / loading / error / focus states.
- Accessibility: WCAG AA contrast, non-color status cues, real focus rings, icons with labels.

**Non-goals (keep out of scope)**
- No change to the backend, API, or data model.
- No change to the 6-view IA unless clearly justified (the nav structure is fine).
- No new product features (outreach, CSAT, SLA, etc. are built — just restyle them).
- No rename / re-logo unless the session explicitly takes that on.

---

## 6. Hard constraints (read before proposing a stack)

- **Zero-build, vanilla stack.** UI is plain HTML/CSS/JS served via Rust `include_str!` — **no bundler, no npm, no framework at runtime.** A redesign may introduce a build step **only** if it compiles to **static, dependency-free assets** (plain `.css`/`.js`) that drop into `crates/type0-server/web/`. Do **not** assume React/Vue/Tailwind-runtime.
- **Self-hostable on a tiny box.** No CDN, no external fonts/analytics/calls. Everything ships in the binary. Use `system-ui` or a self-hosted font — no Google Fonts fetch.
- **Single static bundle per surface.** Agent dash = `index.html` + `app.js` + `styles.css`. Status = one file. Widget = one injectable JS. Keep it that shape.
- **The widget runs inside other people's pages** → must be namespaced/isolated (Shadow DOM is worth considering), can't leak styles, can't collide with host CSS. Currently it's raw inline styles on body-appended nodes.
- **Preserve the `[hidden] { display:none !important }` contract** — JS toggles views via the `hidden` attribute; the redesign's CSS must keep that authoritative (this was a real past bug).

---

## 7. Current design tokens (starting point to evolve, not keep)

Agent dashboard & status page (GitHub-dark lineage):
```
--bg:     #0d1117   (app background)
--panel:  #161b22   (cards, header, composer)
--line:   #30363d   (hairline borders)
--fg:     #e6edf3   (text)
--muted:  #8b949e   (secondary text)
--accent: #1f6feb   (primary / buttons)  [status page uses #58a6ff for links]
--ok:     #2ea043   (resolved / success)
--warn:   #d29922   (pending / warning)
--bad:    #da3633   (urgent / danger)
```
Accent chips also use ad-hoc hues: product `#d2a8ff`, team `#7ee787`, CSAT `#e3b341`.
Type: `14px/1.4 system-ui`. Radius: 6px (controls) / 10–12px (cards). Widget: hardcoded `#1f6feb` on `#fff`, `#f1f3f5` incoming bubbles, `#656d76` muted.

**Ask of the session:** replace this with a real scale — a neutral ramp, one brand hue + semantic colors, a type scale, a 4/8px spacing scale, elevation tokens — expressed once as CSS custom properties that **all three surfaces import**, with light + dark values.

---

## 8. Scope & priority

1. **P0 — Token system + agent dashboard Queue + shell.** The token layer is the unlock; the Queue is where agents live. Nail these first (incl. light/dark, responsive, hierarchy, the login/shell rework).
2. **P1 — Rest of the agent dashboard** (Overview, Help Center reader+editor, Channels, Problems, Audit) restyled on the new tokens.
3. **P1 — Embeddable widget** rebuilt on the tokens, brandable per channel, isolated from host CSS.
4. **P2 — Public status page** aligned to the system.

---

## 9. Deliverables wanted from the session

- A **token sheet** (color incl. light+dark, type, space, radius, elevation) as CSS custom properties — the canonical artifact.
- **Component specs**: buttons, inputs/selects, chips/badges (with non-color status cues), list rows, cards/tiles, tables, two-pane layout, composer, modals/empty states, focus states.
- **Key screens**, light + dark: Queue (list + thread + composer), Overview, Help Center reader, Problems detail, the widget (launcher + help + chat + CSAT), status page.
- **Responsive rules** for the agent dashboard (breakpoints, what collapses).
- Redlines / enough spec that the vanilla CSS can be written to match with **no framework**.

## 10. Open questions (with recommendations)

1. **Visual direction** — keep the dark "developer/sovereign" feel, or go lighter & friendlier for non-technical social-sector staff? → *Recommend:* neutral, calm, **light-default with first-class dark**; keep a restrained single brand hue. Decide early — it drives everything.
2. **Brand hue** — stay on the blue (`#1f6feb`), or pick a type0-owned color? → *Recommend:* pick one owned hue so type0 ≠ "generic GitHub clone," but keep it calm/accessible.
3. **Widget theming model** — CSS-var API the host sets, vs. per-channel config from the server? → *Recommend:* Shadow DOM + a small set of CSS custom properties the host can override (`--type0-accent`, etc.), defaulting from channel config.
4. **Font** — stay on `system-ui`, or self-host one typeface? → *Recommend:* `system-ui` default (zero-weight, offline-safe); only self-host if the brand really needs it.
5. **Density** — agents may want compact (more rows) vs. comfortable. → *Recommend:* design comfortable, add a compact toggle later (not P0).

---

### Reference: files to open
- `crates/type0-server/web/index.html` — agent dashboard markup & IA
- `crates/type0-server/web/styles.css` — current tokens + all dashboard styles
- `crates/type0-server/web/app.js` — view switching, rendering (behavior; restyle shouldn't need to change it much)
- `crates/type0-server/web/status.html` — public status page (self-contained)
- `crates/type0-server/assets/sdk.js` — embeddable widget (styles are inline JS strings)
