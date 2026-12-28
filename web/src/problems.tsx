// Problems — incidents auto-detected from widget signals (errors, slow loads,
// outages), grouped by affected route. Read-only here: triage/escalation is a
// later slice. GET /api/v1/problems.
import { useEffect, useState } from "react";
import { problems as problemsApi } from "./api";
import type { Problem } from "./api";
import { t } from "./i18n";

const SEVERITY: Record<string, { label: string; color: string }> = {
  info: { label: "Info", color: "var(--status-active)" },
  warn: { label: "Warning", color: "var(--prio-high)" },
  critical: { label: "Critical", color: "var(--danger)" },
};
const STATUS: Record<string, string> = {
  watching: "var(--faint)",
  open: "var(--status-active)",
  mitigating: "var(--prio-high)",
  resolved: "var(--status-done)",
};
const cap = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

export function Problems() {
  const [list, setList] = useState<Problem[]>([]);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    problemsApi.list().then((r) => {
      setLoading(false);
      if (r.ok && r.data) setList(r.data);
    });
  }, []);

  return (
    <section className="ov">
      <header className="ov-head">
        <div>
          <h1 className="ov-title">{t("Problems")}</h1>
          <p className="ov-sub">{t("Incidents detected from widget signals, grouped by route")}</p>
        </div>
      </header>
      {loading ? (
        <div className="empty">{t("Loading…")}</div>
      ) : list.length === 0 ? (
        <div className="empty">{t("No problems detected — all clear.")}</div>
      ) : (
        <div className="prob-list">
          {list.map((p) => {
            const sev = SEVERITY[p.severity] ?? SEVERITY.info;
            return (
              <div key={p.id} className="card prob">
                <div className="prob-main">
                  <div className="prob-top">
                    <span className="chip chip--prio" style={{ "--c": sev.color } as React.CSSProperties}>
                      {t(sev.label)}
                    </span>
                    <span className="prob-title">{p.title}</span>
                  </div>
                  <div className="prob-sub">
                    <code className="prob-route">{p.route}</code>
                    <span className="prob-kind">{p.kind.replace(/_/g, " ")}</span>
                  </div>
                </div>
                <div className="prob-stats">
                  <div className="prob-stat">
                    <span className="prob-num">{p.affected_count}</span>
                    <span className="prob-lbl">{t("affected")}</span>
                  </div>
                  <div className="prob-stat">
                    <span className="prob-num">{p.occurrences}</span>
                    <span className="prob-lbl">{t("events")}</span>
                  </div>
                  <span className="chip chip--status" style={{ color: STATUS[p.status] }}>
                    {cap(p.status)}
                  </span>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
