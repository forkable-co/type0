// type0 agent desk — "calm focus" redesign. The Queue surface, wired to the
// live agent API (REST + per-conversation SSE). Overview / KB / Channels /
// Problems / Audit are placeholders pending their own slices.
//
// Data model note: conversations have no subject — the title is the contact,
// and `product` is derived from the originating channel (a product spans
// several channel taps), matching the legacy dashboard.
//
// i18n: user-facing strings go through t(). The label fields on the module-level
// NAV/PRIO_META/STATUS_META/*_OPTS tables are English *keys*, translated at the
// render site (the LocaleProvider remounts on locale change, so t() re-runs).
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Select, SuiteHeader } from "@forkable-co/ui";
import type { SelectOption, SuiteApp } from "@forkable-co/ui";
import {
  auth,
  refs,
  conversations as convApi,
  streamConversation,
  getToken,
  setToken,
} from "./api";
import type { Agent, Channel, Conversation, Message, Priority, Status, Team } from "./api";
import {
  IconQueue,
  IconOverview,
  IconKB,
  IconChannels,
  IconProblems,
  IconAudit,
  IconSearch,
  IconSun,
  IconMoon,
  IconSend,
} from "./icons";
import { Overview } from "./overview";
import { KB } from "./kb";
import { Channels } from "./channels";
import { Problems } from "./problems";
import { Audit } from "./audit";
import { t, LocalePicker } from "./i18n";

// The products this deployment can reach, for the suite launcher. Standalone,
// type0 is the only entitled app; an umbrella/suite deploy populates the siblings
// from id0 entitlements (a follow-up — see the platform identity docs). type0's
// SPA is served under /app/.
const APPS: SuiteApp[] = [{ key: "type0", name: "type0", href: "/app/" }];

// When type0 runs inside the suite shell (the gateway renders it in an iframe), the
// shell already provides the suite header + app switcher + account menu; rendering
// our own would stack a second header (the "janky double shell"). Detect embedding
// and suppress ours. Standalone type0 (its own login, no shell) still shows it.
const EMBEDDED = (() => {
  try {
    return window.self !== window.top;
  } catch {
    // Cross-origin access to window.top throws — that only happens when embedded.
    return true;
  }
})();

// The house wordmark: the product name with a trailing dot in the accent, matching
// the login/rail brand (reuses type0's .brand / .brand-dot styling).
function Wordmark() {
  return (
    <span className="brand">
      type0{/* i18n-ignore: brand wordmark */}
      <span className="brand-dot" aria-hidden>
        .
      </span>
    </span>
  );
}

type NavKey = "queue" | "overview" | "kb" | "channels" | "problems" | "audit";
const NAV: { key: NavKey; label: string; Icon: () => React.ReactElement }[] = [
  { key: "queue", label: "Queue", Icon: IconQueue },
  { key: "overview", label: "Overview", Icon: IconOverview },
  { key: "kb", label: "Knowledge", Icon: IconKB },
  { key: "channels", label: "Channels", Icon: IconChannels },
  { key: "problems", label: "Problems", Icon: IconProblems },
  { key: "audit", label: "Audit", Icon: IconAudit },
];

const PRIO_META: Record<Priority, { label: string; color: string }> = {
  urgent: { label: "Urgent", color: "var(--prio-urgent)" },
  high: { label: "High", color: "var(--prio-high)" },
  medium: { label: "Medium", color: "var(--prio-medium)" },
  low: { label: "Low", color: "var(--prio-low)" },
  none: { label: "—", color: "var(--faint)" },
};
const STATUS_META: Record<Status, { label: string; glyph: string }> = {
  open: { label: "Open", glyph: "◐" },
  pending: { label: "Pending", glyph: "◔" },
  snoozed: { label: "Snoozed", glyph: "☾" },
  resolved: { label: "Resolved", glyph: "✓" },
};

const STATUS_OPTS: SelectOption[] = [
  { value: "all", label: "All status" },
  { value: "open", label: "Open", dot: "var(--status-active)" },
  { value: "pending", label: "Pending", dot: "var(--prio-high)" },
  { value: "snoozed", label: "Snoozed", dot: "var(--faint)" },
  { value: "resolved", label: "Resolved", dot: "var(--status-done)" },
];
const PRIO_OPTS: SelectOption[] = [
  { value: "all", label: "Any priority" },
  { value: "urgent", label: "Urgent", dot: "var(--prio-urgent)" },
  { value: "high", label: "High", dot: "var(--prio-high)" },
  { value: "medium", label: "Medium", dot: "var(--prio-medium)" },
  { value: "low", label: "Low", dot: "var(--prio-low)" },
];

/** Options with their English `label` keys translated for display. */
const tOpts = (opts: SelectOption[]): SelectOption[] =>
  opts.map((o) => ({ ...o, label: typeof o.label === "string" ? t(o.label) : o.label }));

const contactName = (c: Conversation) =>
  c.contact?.name || c.contact?.identifier || c.contact?.email || t("Contact");

function ago(iso?: string): string {
  if (!iso) return "";
  const parsed = Date.parse(iso);
  if (Number.isNaN(parsed)) return "";
  const s = Math.max(0, (Date.now() - parsed) / 1000);
  if (s < 60) return `${Math.floor(s)}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h`;
  return `${Math.floor(s / 86400)}d`;
}

function useTheme() {
  const [theme, setThemeState] = useState<"light" | "dark">(
    () => (document.documentElement.getAttribute("data-theme") as "light" | "dark") || "light",
  );
  const toggle = () => {
    const next = theme === "dark" ? "light" : "dark";
    document.documentElement.setAttribute("data-theme", next);
    try {
      localStorage.setItem("type0_theme", next);
    } catch {
      /* ignore */
    }
    setThemeState(next);
  };
  return { theme, toggle };
}

export function App() {
  const [authed, setAuthed] = useState(() => !!getToken());
  const [checking, setChecking] = useState(() => !!getToken());
  const [me, setMe] = useState<Agent | null>(null);

  useEffect(() => {
    if (!getToken()) return;
    let live = true;
    auth.me().then((r) => {
      if (!live) return;
      if (r.ok && r.data) {
        setMe(r.data);
        setAuthed(true);
      } else {
        setToken(null);
        setAuthed(false);
      }
      setChecking(false);
    });
    return () => {
      live = false;
    };
  }, []);

  if (checking) return <div className="boot">{t("Loading…")}</div>;
  if (!authed)
    return (
      <Login
        onSignedIn={(agent) => {
          setMe(agent);
          setAuthed(true);
        }}
      />
    );
  return (
    <Desk
      me={me}
      onSignOut={() => {
        auth.logout();
        setToken(null);
        setMe(null);
        setAuthed(false);
      }}
    />
  );
}

function Login({ onSignedIn }: { onSignedIn: (a: Agent | null) => void }) {
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError("");
    const r = await auth.login(email, password);
    setBusy(false);
    if (r.ok && r.data?.token) {
      setToken(r.data.token);
      onSignedIn(r.data.agent ?? null);
    } else {
      setError(
        r.status === 0 ? t("Can't reach the server.") : t("Invalid email or password."),
      );
    }
  };

  return (
    <div className="login">
      <form className="login-card" onSubmit={submit}>
        <div className="brand brand--lg">
          type0<span className="brand-dot">.</span> {/* i18n-ignore: brand wordmark */}
        </div>
        <p className="login-sub">{t("Sign in to the agent desk")}</p>
        <label className="field">
          <span>{t("Email")}</span>
          <input
            type="email"
            autoComplete="username"
            placeholder={t("you@company.com")}
            value={email}
            onChange={(e) => setEmail(e.target.value)}
          />
        </label>
        <label className="field">
          <span>{t("Password")}</span>
          <input
            type="password"
            autoComplete="current-password"
            placeholder="••••••••"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
          />
        </label>
        {error && <div className="login-error">{error}</div>}
        <button type="submit" className="btn btn--primary btn--block" disabled={busy}>
          {busy ? t("Signing in…") : t("Sign in")}
        </button>
      </form>
    </div>
  );
}

function Desk({ me, onSignOut }: { me: Agent | null; onSignOut: () => void }) {
  const { theme, toggle } = useTheme();
  const [nav, setNav] = useState<NavKey>("queue");

  const [agents, setAgents] = useState<Record<number, Agent>>({});
  const [teams, setTeams] = useState<Team[]>([]);
  const [channels, setChannels] = useState<Channel[]>([]);

  const [filters, setFilters] = useState({ product: "all", status: "all", priority: "all" });
  const [list, setList] = useState<Conversation[]>([]);
  const [loadingList, setLoadingList] = useState(true);

  const [selId, setSelId] = useState<number | null>(null);
  const [head, setHead] = useState<Conversation | null>(null);
  const [messages, setMessages] = useState<Message[]>([]);
  const [reply, setReply] = useState("");
  const esRef = useRef<EventSource | null>(null);
  const seenRef = useRef<Set<number>>(new Set());
  const msgEndRef = useRef<HTMLDivElement | null>(null);

  const productOf = useCallback(
    (token: string) => channels.find((c) => c.token === token)?.product || token,
    [channels],
  );

  useEffect(() => {
    refs.agents().then((r) => {
      if (r.ok && r.data) {
        const map: Record<number, Agent> = {};
        r.data.forEach((a) => (map[a.id] = a));
        setAgents(map);
      }
    });
    refs.teams().then((r) => r.ok && r.data && setTeams(r.data));
    refs.channels().then((r) => r.ok && r.data && setChannels(r.data));
  }, []);

  const loadList = useCallback(() => {
    setLoadingList(true);
    convApi.list({ status: filters.status, priority: filters.priority }).then((r) => {
      setLoadingList(false);
      if (r.ok && r.data) {
        const data = r.data;
        setList(data);
        setSelId((cur) => cur ?? data[0]?.id ?? null);
      }
    });
  }, [filters.status, filters.priority]);

  useEffect(() => {
    loadList();
  }, [loadList]);

  // Load a conversation + open its live stream.
  useEffect(() => {
    esRef.current?.close();
    esRef.current = null;
    if (selId == null) {
      setHead(null);
      setMessages([]);
      return;
    }
    let live = true;
    seenRef.current = new Set();
    convApi.get(selId).then((r) => {
      if (live && r.ok && r.data) setHead(r.data);
    });
    convApi.messages(selId).then((r) => {
      if (!live) return;
      const msgs = r.data ?? [];
      msgs.forEach((m) => seenRef.current.add(m.id));
      setMessages(msgs);
    });
    esRef.current = streamConversation(selId, (m) => {
      if (seenRef.current.has(m.id)) return;
      seenRef.current.add(m.id);
      setMessages((prev) => [...prev, m]);
    });
    return () => {
      live = false;
      esRef.current?.close();
      esRef.current = null;
    };
  }, [selId]);

  useEffect(() => {
    msgEndRef.current?.scrollIntoView({ block: "end" });
  }, [messages]);

  // Product filter is client-side (a product spans several channel taps).
  const visible = useMemo(
    () => list.filter((c) => filters.product === "all" || productOf(c.channel) === filters.product),
    [list, filters.product, productOf],
  );
  const sel = head ?? visible.find((c) => c.id === selId) ?? null;
  const productOpts: SelectOption[] = useMemo(() => {
    const prods = [...new Set(channels.map((c) => c.product).filter(Boolean) as string[])];
    return [
      { value: "all", label: t("All products") },
      ...prods.map((p) => ({ value: p, label: p })),
    ];
  }, [channels]);

  const send = async () => {
    const text = reply.trim();
    if (!text || selId == null) return;
    setReply("");
    const r = await convApi.reply(selId, text);
    if (r.ok && r.data && !seenRef.current.has(r.data.id)) {
      seenRef.current.add(r.data.id);
      const created = r.data;
      setMessages((prev) => [...prev, created]);
    }
  };

  const patchSel = (body: Parameters<typeof convApi.patch>[1]) => {
    if (selId == null) return;
    convApi.patch(selId, body).then((r) => {
      if (r.ok && r.data) {
        setHead(r.data);
        loadList();
      }
    });
  };

  const openCount = visible.filter((c) => c.status === "open").length;

  return (
    <div className="app-shell">
      {/* Shared suite chrome — brand, app launcher, account menu. Suppressed when
          embedded in the gateway shell, which already provides it. */}
      {!EMBEDDED && (
        <SuiteHeader
          product=""
          brand={<Wordmark />}
          apps={APPS}
          current="type0"
          user={{ name: me?.name ?? t("Service token"), email: me?.email }}
          onSignOut={onSignOut}
        />
      )}
      <div className="locale-bar" style={{ display: "flex", justifyContent: "flex-end", padding: "4px 8px" }}>
        <LocalePicker className="locale-picker" />
      </div>
      <div className="desk">
        {/* Nav rail */}
        <nav className="rail">
          <div className="rail-nav">
          {NAV.map(({ key, label, Icon }) => (
            <button
              key={key}
              className={`rail-item${nav === key ? " is-active" : ""}`}
              onClick={() => setNav(key)}
            >
              <Icon />
              <span>{t(label)}</span>
              {key === "queue" && visible.length > 0 && (
                <span className="rail-count">{visible.length}</span>
              )}
            </button>
          ))}
        </div>
        <div className="rail-foot">
          <button className="rail-user">
            <span className="avatar">{(me?.name ?? "?").slice(0, 1).toUpperCase()}</span>
            <span className="rail-user-meta">
              <span className="rail-user-name">{me?.name ?? t("Service token")}</span>
              <span className="rail-user-sub">{me?.role ?? t("agent")}</span>
            </span>
          </button>
          <div className="rail-actions">
            <button className="icon-btn" onClick={toggle} aria-label={t("Toggle theme")}>
              {theme === "dark" ? <IconSun /> : <IconMoon />}
            </button>
            <button className="icon-btn" onClick={onSignOut} aria-label={t("Sign out")}>
              ⎋
            </button>
          </div>
        </div>
      </nav>

      {nav === "queue" ? (
        <>
          {/* Queue list */}
          <section className="list">
            <header className="list-head">
              <div className="list-title-row">
                <h1 className="list-title">{t("Queue")}</h1>
                <span className="list-sub">{t("{count} open", { count: openCount })}</span>
                <div className="search">
                  <IconSearch />
                  <input placeholder={t("Search…")} />
                </div>
              </div>
              <div className="filters">
                <Select value={filters.product} onChange={(v) => setFilters((f) => ({ ...f, product: v }))} options={productOpts} variant="ghost" ariaLabel={t("Product")} />
                <Select value={filters.status} onChange={(v) => setFilters((f) => ({ ...f, status: v }))} options={tOpts(STATUS_OPTS)} variant="ghost" ariaLabel={t("Status")} />
                <Select value={filters.priority} onChange={(v) => setFilters((f) => ({ ...f, priority: v }))} options={tOpts(PRIO_OPTS)} variant="ghost" ariaLabel={t("Priority")} />
              </div>
            </header>
            <div className="list-scroll">
              {loadingList && visible.length === 0 && <div className="empty">{t("Loading conversations…")}</div>}
              {!loadingList && visible.length === 0 && <div className="empty">{t("No conversations match these filters.")}</div>}
              {visible.map((c) => {
                const pm = PRIO_META[c.priority] ?? PRIO_META.none;
                return (
                  <button
                    key={c.id}
                    className={`row${c.id === selId ? " is-selected" : ""}`}
                    onClick={() => setSelId(c.id)}
                  >
                    <span className="row-dot" style={{ background: c.status === "open" ? "var(--accent)" : "transparent" }} />
                    <span className="row-main">
                      <span className="row-top">
                        <span className="row-title">{contactName(c)}</span>
                        <span className="row-ago">{ago(c.last_activity_at)}</span>
                      </span>
                      <span className="row-sub">
                        {productOf(c.channel)} · #{c.id}
                      </span>
                      <span className="row-meta">
                        {c.priority !== "none" && (
                          <span className="chip chip--prio" style={{ "--c": pm.color } as React.CSSProperties}>
                            {t(pm.label)}
                          </span>
                        )}
                        <span className="chip chip--status">
                          {STATUS_META[c.status].glyph} {t(STATUS_META[c.status].label)}
                        </span>
                        {c.assignee_id != null && agents[c.assignee_id] && (
                          <span className="row-prod">@{agents[c.assignee_id].name}</span>
                        )}
                      </span>
                    </span>
                  </button>
                );
              })}
            </div>
          </section>

          {/* Conversation */}
          <section className="thread">
            {sel ? (
              <>
                <header className="thread-head">
                  <div className="thread-head-main">
                    <h2 className="thread-title">{contactName(sel)}</h2>
                    <div className="thread-meta">
                      {sel.priority !== "none" && (
                        <span className="chip chip--prio" style={{ "--c": (PRIO_META[sel.priority] ?? PRIO_META.none).color } as React.CSSProperties}>
                          {t((PRIO_META[sel.priority] ?? PRIO_META.none).label)}
                        </span>
                      )}
                      <span className="chip chip--status">
                        {STATUS_META[sel.status].glyph} {t(STATUS_META[sel.status].label)}
                      </span>
                      <span className="thread-prod">{productOf(sel.channel)} · #{sel.id}</span>
                      {sel.assignee_id != null && agents[sel.assignee_id] && (
                        <span className="thread-prod">· @{agents[sel.assignee_id].name}</span>
                      )}
                    </div>
                  </div>
                  <div className="thread-actions">
                    {me && sel.assignee_id !== me.id && (
                      <button className="btn btn--ghost" onClick={() => patchSel({ assignee_id: me.id })}>
                        {t("Assign me")}
                      </button>
                    )}
                    {sel.status !== "resolved" ? (
                      <button className="btn btn--ghost" onClick={() => patchSel({ status: "resolved" })}>
                        {t("Resolve")}
                      </button>
                    ) : (
                      <button className="btn btn--ghost" onClick={() => patchSel({ status: "open" })}>
                        {t("Reopen")}
                      </button>
                    )}
                  </div>
                </header>

                <div className="messages">
                  {messages.map((m) =>
                    m.type === "activity" ? (
                      <div key={m.id} className="activity">
                        {m.content} <span className="bubble-ago">· {ago(m.created_at)}</span>
                      </div>
                    ) : (
                      <div key={m.id} className={`bubble-row bubble-row--${m.type === "outgoing" ? "out" : "in"}`}>
                        <div className={`bubble bubble--${m.type === "outgoing" ? "out" : "in"}`}>
                          <div className="bubble-who">
                            {m.type === "outgoing" ? me?.name ?? t("Agent") : contactName(sel)}
                            <span className="bubble-ago"> · {ago(m.created_at)}</span>
                          </div>
                          <div className="bubble-text">{m.content}</div>
                        </div>
                      </div>
                    ),
                  )}
                  <div ref={msgEndRef} />
                </div>

                <div className="composer">
                  <div className="composer-bar">
                    <Select
                      value={sel.team_id != null ? String(sel.team_id) : ""}
                      onChange={(v) => patchSel({ team_id: v ? Number(v) : null })}
                      options={[{ value: "", label: t("Unrouted") }, ...teams.map((tm) => ({ value: String(tm.id), label: tm.name }))]}
                      ariaLabel={t("Route to team")}
                    />
                    <span className="composer-hint">
                      {sel.contact?.name ? t("Reply to {name}", { name: sel.contact.name }) : t("Reply")}
                    </span>
                  </div>
                  <div className="composer-input">
                    <textarea
                      placeholder={t("Write a reply…  (⌘/Ctrl + Enter to send)")}
                      rows={3}
                      value={reply}
                      onChange={(e) => setReply(e.target.value)}
                      onKeyDown={(e) => {
                        if ((e.metaKey || e.ctrlKey) && e.key === "Enter") send();
                      }}
                    />
                    <button className="btn btn--primary btn--send" onClick={send} disabled={!reply.trim()}>
                      <IconSend /> {t("Send")}
                    </button>
                  </div>
                </div>
              </>
            ) : (
              <div className="thread-empty">{t("Select a conversation")}</div>
            )}
          </section>
        </>
      ) : nav === "overview" ? (
        <Overview agents={agents} channels={channels} />
      ) : nav === "kb" ? (
        <KB />
      ) : nav === "channels" ? (
        <Channels />
      ) : nav === "problems" ? (
        <Problems />
      ) : (
        <Audit />
      )}
      </div>
    </div>
  );
}
