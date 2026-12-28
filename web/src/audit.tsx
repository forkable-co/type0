// Audit — the immutable record of agent/service/system actions. Read-only log.
// GET /api/v1/audit (admin).
import { useEffect, useState } from "react";
import { audit as auditApi } from "./api";
import type { AuditEntry } from "./api";
import { t } from "./i18n";

function ago(iso?: string): string {
  if (!iso) return "";
  const parsed = Date.parse(iso);
  if (Number.isNaN(parsed)) return "";
  const s = Math.max(0, (Date.now() - parsed) / 1000);
  if (s < 60) return `${Math.floor(s)}s ago`;
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ago`;
  return `${Math.floor(s / 86400)}d ago`;
}

export function Audit() {
  const [list, setList] = useState<AuditEntry[]>([]);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    auditApi.list().then((r) => {
      setLoading(false);
      if (r.ok && r.data) setList(r.data);
    });
  }, []);

  return (
    <section className="ov">
      <header className="ov-head">
        <div>
          <h1 className="ov-title">{t("Audit log")}</h1>
          <p className="ov-sub">{t("Every change, who made it, and when")}</p>
        </div>
      </header>
      {loading ? (
        <div className="empty">{t("Loading…")}</div>
      ) : list.length === 0 ? (
        <div className="empty">{t("No activity recorded yet.")}</div>
      ) : (
        <div className="audit">
          {list.map((e) => (
            <div key={e.id} className="audit-row">
              <span className="audit-when">{ago(e.at)}</span>
              <span className="audit-action">
                <code>{e.action}</code>
              </span>
              <span className="audit-entity">
                {e.entity_type}
                {e.entity_id ? ` ${e.entity_id}` : ""}
              </span>
              <span className="audit-summary">{e.summary ?? ""}</span>
              <span className={`audit-actor audit-actor--${e.actor_kind}`}>{e.actor_label}</span>
            </div>
          ))}
        </div>
      )}
    </section>
  );
}
