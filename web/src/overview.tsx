// Overview — the agent-desk metrics surface. Stat tiles for the headline
// numbers and token-driven breakdown bars for the distributions. Colour is
// @forkable-co/tokens' reserved status/priority palette (always paired with a label) plus
// the accent for plain magnitude — no invented categorical ramp.
import { useEffect, useState } from "react";
import { Select } from "@forkable-co/ui";
import type { Agent, Channel, Count, IdCount, Metrics } from "./api";
import { metrics as metricsApi } from "./api";
import { t } from "./i18n";

const WINDOW_OPTS = [
  { value: "7", label: "Last 7 days" },
  { value: "30", label: "Last 30 days" },
  { value: "90", label: "Last 90 days" },
];

const STATUS_COLOR: Record<string, string> = {
  open: "var(--status-active)",
  pending: "var(--prio-high)",
  snoozed: "var(--faint)",
  resolved: "var(--status-done)",
};
const PRIO_COLOR: Record<string, string> = {
  urgent: "var(--prio-urgent)",
  high: "var(--prio-high)",
  medium: "var(--prio-medium)",
  low: "var(--prio-low)",
  none: "var(--faint)",
};
const cap = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

function fmtDur(secs: number | null | undefined): string {
  if (secs == null) return "—";
  if (secs < 60) return "<1m";
  if (secs < 3600) return `${Math.round(secs / 60)}m`;
  if (secs < 86400) {
    const h = Math.floor(secs / 3600);
    const m = Math.round((secs % 3600) / 60);
    return m ? `${h}h ${m}m` : `${h}h`;
  }
  return `${(secs / 86400).toFixed(1)}d`;
}

function Tile({ label, value, sub, tone }: { label: string; value: string; sub?: string; tone?: "danger" | "ok" }) {
  return (
    <div className="tile">
      <div className="tile-label">{label}</div>
      <div className={`tile-value${tone ? ` tile-value--${tone}` : ""}`}>{value}</div>
      {sub && <div className="tile-sub">{sub}</div>}
    </div>
  );
}

function Breakdown({
  title,
  rows,
  colorOf,
}: {
  title: string;
  rows: { key: string; count: number }[];
  colorOf: (key: string) => string;
}) {
  const total = rows.reduce((s, r) => s + r.count, 0) || 1;
  return (
    <div className="card">
      <h3 className="card-title">{title}</h3>
      {rows.length === 0 && <div className="muted-sm">{t("No data in this window.")}</div>}
      {rows.map((r) => (
        <div key={r.key} className="bk">
          <div className="bk-row">
            <span className="bk-key">
              <span className="bk-dot" style={{ background: colorOf(r.key) }} />
              {cap(r.key)}
            </span>
            <span className="bk-count">{r.count}</span>
          </div>
          <div className="bar">
            <div className="bar-fill" style={{ width: `${(r.count / total) * 100}%`, background: colorOf(r.key) }} />
          </div>
        </div>
      ))}
    </div>
  );
}

export function Overview({
  agents,
  channels,
}: {
  agents: Record<number, Agent>;
  channels: Channel[];
}) {
  const [days, setDays] = useState("30");
  const [m, setM] = useState<Metrics | null>(null);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    setLoading(true);
    metricsApi.get(Number(days)).then((r) => {
      setLoading(false);
      if (r.ok && r.data) setM(r.data);
    });
  }, [days]);

  const csat = m?.csat_avg != null ? `${m.csat_avg.toFixed(1)}/5` : "—";
  const csatSub =
    m && m.csat_count > 0
      ? t("{satisfied}/{count} satisfied", { satisfied: m.csat_satisfied, count: m.csat_count })
      : t("no ratings");
  const slaResp = m?.sla_response_breached;
  const agentWorkload: IdCount[] = m?.open_per_agent ?? [];
  const maxWork = agentWorkload.reduce((s, a) => Math.max(s, a.count), 0) || 1;
  const channelRows: Count[] = m?.by_channel ?? [];
  const productOf = (token: string) => channels.find((c) => c.token === token)?.product || token;

  return (
    <section className="ov">
      <header className="ov-head">
        <div>
          <h1 className="ov-title">{t("Overview")}</h1>
          <p className="ov-sub">{t("Queue health and response performance")}</p>
        </div>
        <Select
          value={days}
          onChange={setDays}
          options={WINDOW_OPTS.map((o) => ({ ...o, label: t(o.label) }))}
          ariaLabel={t("Time window")}
        />
      </header>

      {loading && !m ? (
        <div className="empty">{t("Loading metrics…")}</div>
      ) : m ? (
        <div className="ov-body">
          <div className="tiles">
            <Tile label={t("Open now")} value={String(m.open)} />
            <Tile label={t("Created · {days}d", { days: m.window_days })} value={String(m.created)} />
            <Tile label={t("Resolved · {days}d", { days: m.window_days })} value={String(m.resolved)} />
            <Tile label={t("Avg first response")} value={fmtDur(m.avg_first_response_secs)} />
            <Tile label={t("Avg resolution")} value={fmtDur(m.avg_resolution_secs)} />
            <Tile label={t("CSAT")} value={csat} sub={csatSub} />
            {slaResp != null && (
              <Tile
                label={t("SLA response breached")}
                value={String(slaResp)}
                tone={slaResp > 0 ? "danger" : "ok"}
              />
            )}
          </div>

          <div className="ov-grid">
            <Breakdown title={t("By status")} rows={m.by_status} colorOf={(k) => STATUS_COLOR[k] ?? "var(--faint)"} />
            <Breakdown title={t("By priority")} rows={m.by_priority} colorOf={(k) => PRIO_COLOR[k] ?? "var(--faint)"} />
            <Breakdown
              title={t("By product")}
              rows={channelRows.map((c) => ({ key: productOf(c.key), count: c.count }))}
              colorOf={() => "var(--accent)"}
            />

            <div className="card">
              <h3 className="card-title">{t("Open per agent")}</h3>
              {agentWorkload.length === 0 && <div className="muted-sm">{t("Nothing assigned.")}</div>}
              {agentWorkload.map((a, i) => {
                const name = a.id != null ? agents[a.id]?.name ?? `#${a.id}` : t("Unassigned");
                return (
                  <div key={i} className="bk">
                    <div className="bk-row">
                      <span className="bk-key">{name}</span>
                      <span className="bk-count">{a.count}</span>
                    </div>
                    <div className="bar">
                      <div
                        className="bar-fill"
                        style={{ width: `${(a.count / maxWork) * 100}%`, background: a.id != null ? "var(--accent)" : "var(--faint)" }}
                      />
                    </div>
                  </div>
                );
              })}
            </div>

            <div className="card">
              <h3 className="card-title">{t("Messages · {days}d", { days: m.window_days })}</h3>
              <div className="msg-split">
                <div className="msg-stat">
                  <span className="msg-num">{m.messages_incoming}</span>
                  <span className="msg-lbl">{t("Incoming")}</span>
                </div>
                <div className="msg-stat">
                  <span className="msg-num">{m.messages_outgoing}</span>
                  <span className="msg-lbl">{t("Outgoing")}</span>
                </div>
              </div>
            </div>
          </div>
        </div>
      ) : (
        <div className="empty">{t("Couldn't load metrics.")}</div>
      )}
    </section>
  );
}
