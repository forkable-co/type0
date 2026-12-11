// type0 agent desk — React redesign shell ("calm focus" direction).
// This slice is the app shell + the Queue surface with placeholder data, built
// on @0/ui + the type0 teal skin. Live data (REST + SSE) and the Overview / KB /
// Channels / Problems / Audit surfaces land in follow-up slices.
import { useState } from "react";
import { Select } from "@0/ui";
import type { SelectOption } from "@0/ui";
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

type NavKey = "queue" | "overview" | "kb" | "channels" | "problems" | "audit";
const NAV: { key: NavKey; label: string; Icon: () => React.ReactElement }[] = [
  { key: "queue", label: "Queue", Icon: IconQueue },
  { key: "overview", label: "Overview", Icon: IconOverview },
  { key: "kb", label: "Knowledge", Icon: IconKB },
  { key: "channels", label: "Channels", Icon: IconChannels },
  { key: "problems", label: "Problems", Icon: IconProblems },
  { key: "audit", label: "Audit", Icon: IconAudit },
];

type Prio = "P1" | "P2" | "P3";
type Convo = {
  id: string;
  title: string;
  customer: string;
  product: string;
  prio: Prio;
  status: "open" | "pending" | "resolved";
  unread: boolean;
  ago: string;
  preview: string;
};

const CONVOS: Convo[] = [
  { id: "c1", title: "Billing page won't load", customer: "Acme", product: "Billing", prio: "P1", status: "open", unread: true, ago: "2m", preview: "Our billing page is blank since the 9am deploy — is this known?" },
  { id: "c2", title: "CSV export fails at 80%", customer: "Globex", product: "Exports", prio: "P2", status: "open", unread: true, ago: "14m", preview: "Every large export stalls near the end and then errors out." },
  { id: "c3", title: "SSO login loop", customer: "Initech", product: "Auth", prio: "P2", status: "pending", unread: false, ago: "1h", preview: "After the Okta redirect it bounces back to the login screen." },
  { id: "c4", title: "Refund not received", customer: "Umbrella", product: "Billing", prio: "P3", status: "open", unread: false, ago: "2h", preview: "The refund was confirmed last week but hasn't landed." },
  { id: "c5", title: "API returning 500s", customer: "Wayne Ent.", product: "API", prio: "P1", status: "open", unread: false, ago: "3h", preview: "Intermittent 500s on /v1/charges since this morning." },
  { id: "c6", title: "Invoice PDF is blank", customer: "Stark Co.", product: "Billing", prio: "P3", status: "resolved", unread: false, ago: "5h", preview: "Downloaded invoice opens but the page is empty." },
];

const MESSAGES = [
  { dir: "in" as const, who: "Dana — Acme", ago: "2m", text: "Hi, our billing page is blank since the 9am deploy. Is this a known issue? It's blocking our finance team." },
  { dir: "out" as const, who: "You", ago: "1m", text: "Thanks for flagging — I'm reproducing now. Could you share the exact URL you land on, and whether it's every user or just some?" },
  { dir: "in" as const, who: "Dana — Acme", ago: "just now", text: "It's /billing/overview, and it's everyone on our team so far." },
];

const PRODUCT_OPTS: SelectOption[] = [
  { value: "all", label: "All products" },
  { value: "billing", label: "Billing" },
  { value: "exports", label: "Exports" },
  { value: "auth", label: "Auth" },
  { value: "api", label: "API" },
];
const STATUS_OPTS: SelectOption[] = [
  { value: "all", label: "All status" },
  { value: "open", label: "Open", dot: "var(--status-active)" },
  { value: "pending", label: "Pending", dot: "var(--prio-high)" },
  { value: "resolved", label: "Resolved", dot: "var(--status-done)" },
];
const PRIO_OPTS: SelectOption[] = [
  { value: "all", label: "Any priority" },
  { value: "P1", label: "P1 — Urgent", dot: "var(--prio-urgent)" },
  { value: "P2", label: "P2 — High", dot: "var(--prio-high)" },
  { value: "P3", label: "P3 — Normal", dot: "var(--prio-low)" },
];
const TEAM_OPTS: SelectOption[] = [
  { value: "billing", label: "Billing team" },
  { value: "platform", label: "Platform team" },
  { value: "support", label: "Front-line support" },
];

const prioColor: Record<Prio, string> = {
  P1: "var(--prio-urgent)",
  P2: "var(--prio-high)",
  P3: "var(--prio-low)",
};

function useTheme() {
  const [theme, setTheme] = useState<"light" | "dark">(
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
    setTheme(next);
  };
  return { theme, toggle };
}

export function App() {
  const [authed, setAuthed] = useState(true);
  if (!authed) return <Login onSignIn={() => setAuthed(true)} />;
  return <Desk onSignOut={() => setAuthed(false)} />;
}

function Login({ onSignIn }: { onSignIn: () => void }) {
  return (
    <div className="login">
      <form
        className="login-card"
        onSubmit={(e) => {
          e.preventDefault();
          onSignIn();
        }}
      >
        <div className="brand brand--lg">
          type0<span className="brand-dot">.</span>
        </div>
        <p className="login-sub">Sign in to the agent desk</p>
        <label className="field">
          <span>Email</span>
          <input type="email" autoComplete="username" placeholder="you@company.com" />
        </label>
        <label className="field">
          <span>Password</span>
          <input type="password" autoComplete="current-password" placeholder="••••••••" />
        </label>
        <button type="submit" className="btn btn--primary btn--block">
          Sign in
        </button>
      </form>
    </div>
  );
}

function Desk({ onSignOut }: { onSignOut: () => void }) {
  const { theme, toggle } = useTheme();
  const [nav, setNav] = useState<NavKey>("queue");
  const [selected, setSelected] = useState("c1");
  const [product, setProduct] = useState("all");
  const [status, setStatus] = useState("all");
  const [prio, setPrio] = useState("all");
  const [team, setTeam] = useState("billing");

  const convo = CONVOS.find((c) => c.id === selected) ?? CONVOS[0];

  return (
    <div className="desk">
      {/* ── Nav rail ── */}
      <nav className="rail">
        <div className="rail-brand">
          type0<span className="brand-dot">.</span>
        </div>
        <div className="rail-nav">
          {NAV.map(({ key, label, Icon }) => (
            <button
              key={key}
              className={`rail-item${nav === key ? " is-active" : ""}`}
              onClick={() => setNav(key)}
            >
              <Icon />
              <span>{label}</span>
              {key === "queue" && <span className="rail-count">6</span>}
            </button>
          ))}
        </div>
        <div className="rail-foot">
          <button className="rail-user">
            <span className="avatar">A</span>
            <span className="rail-user-meta">
              <span className="rail-user-name">Alex Poor</span>
              <span className="rail-user-sub">Front-line support</span>
            </span>
          </button>
          <div className="rail-actions">
            <button className="icon-btn" onClick={toggle} aria-label="Toggle theme">
              {theme === "dark" ? <IconSun /> : <IconMoon />}
            </button>
            <button className="icon-btn" onClick={onSignOut} aria-label="Sign out">
              ⎋
            </button>
          </div>
        </div>
      </nav>

      {/* ── Queue list ── */}
      <section className="list">
        <header className="list-head">
          <div className="list-title-row">
            <h1 className="list-title">Queue</h1>
            <span className="list-sub">6 open</span>
            <div className="search">
              <IconSearch />
              <input placeholder="Search conversations…" />
            </div>
          </div>
          <div className="filters">
            <Select value={product} onChange={setProduct} options={PRODUCT_OPTS} variant="ghost" ariaLabel="Product" />
            <Select value={status} onChange={setStatus} options={STATUS_OPTS} variant="ghost" ariaLabel="Status" />
            <Select value={prio} onChange={setPrio} options={PRIO_OPTS} variant="ghost" ariaLabel="Priority" />
          </div>
        </header>
        <div className="list-scroll">
          {CONVOS.map((c) => (
            <button
              key={c.id}
              className={`row${c.id === selected ? " is-selected" : ""}${c.unread ? " is-unread" : ""}`}
              onClick={() => setSelected(c.id)}
            >
              <span className="row-dot" style={{ background: c.unread ? "var(--accent)" : "transparent" }} />
              <span className="row-main">
                <span className="row-top">
                  <span className="row-title">{c.title}</span>
                  <span className="row-ago">{c.ago}</span>
                </span>
                <span className="row-sub">{c.preview}</span>
                <span className="row-meta">
                  <span className="chip chip--prio" style={{ ["--c" as string]: prioColor[c.prio] }}>
                    {c.prio}
                  </span>
                  <span className="row-cust">{c.customer}</span>
                  <span className="row-prod">· {c.product}</span>
                </span>
              </span>
            </button>
          ))}
        </div>
      </section>

      {/* ── Conversation ── */}
      <section className="thread">
        <header className="thread-head">
          <div className="thread-head-main">
            <h2 className="thread-title">{convo.title}</h2>
            <div className="thread-meta">
              <span className="chip chip--prio" style={{ ["--c" as string]: prioColor[convo.prio] }}>
                {convo.prio}
              </span>
              <span className="chip chip--status">◐ Open</span>
              <span className="thread-cust">{convo.customer}</span>
              <span className="thread-prod">· {convo.product}</span>
            </div>
          </div>
          <div className="thread-actions">
            <button className="btn btn--ghost">Assign me</button>
            <button className="btn btn--ghost">Resolve</button>
          </div>
        </header>

        <div className="messages">
          {MESSAGES.map((m, i) => (
            <div key={i} className={`bubble-row bubble-row--${m.dir}`}>
              <div className={`bubble bubble--${m.dir}`}>
                <div className="bubble-who">
                  {m.who} <span className="bubble-ago">· {m.ago}</span>
                </div>
                <div className="bubble-text">{m.text}</div>
              </div>
            </div>
          ))}
        </div>

        <div className="composer">
          <div className="composer-bar">
            <Select value={team} onChange={setTeam} options={TEAM_OPTS} ariaLabel="Route to team" />
            <span className="composer-hint">Reply goes to {convo.customer}</span>
          </div>
          <div className="composer-input">
            <textarea placeholder="Write a reply…" rows={3} />
            <button className="btn btn--primary btn--send">
              <IconSend /> Send
            </button>
          </div>
        </div>
      </section>
    </div>
  );
}
