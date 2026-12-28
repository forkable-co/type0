// Channels — the per-product intake taps. Admin CRUD over /api/v1/channels:
// each channel is a token a product embeds (widget/email) to open conversations
// into the unified queue, tagged with its product.
import { useCallback, useEffect, useState } from "react";
import { Select } from "@forkable-co/ui";
import { refs, channelsAdmin } from "./api";
import type { Channel } from "./api";
import { t } from "./i18n";

type Form = {
  token: string;
  label: string;
  product: string;
  kind: string;
  identity_required: boolean;
  hmac_secret: string;
  isNew: boolean;
};
const BLANK: Form = {
  token: "",
  label: "",
  product: "",
  kind: "web",
  identity_required: false,
  hmac_secret: "",
  isNew: true,
};

export function Channels() {
  const [list, setList] = useState<Channel[]>([]);
  const [loading, setLoading] = useState(true);
  const [editing, setEditing] = useState(false);
  const [form, setForm] = useState<Form>(BLANK);
  const [saving, setSaving] = useState(false);
  const [confirmDel, setConfirmDel] = useState(false);
  const [err, setErr] = useState("");

  const loadList = useCallback(() => {
    setLoading(true);
    refs.channels().then((r) => {
      setLoading(false);
      if (r.ok && r.data) setList(r.data);
    });
  }, []);
  useEffect(loadList, [loadList]);

  const open = (c: Channel) => {
    setConfirmDel(false);
    setErr("");
    setForm({
      token: c.token,
      label: c.label ?? "",
      product: c.product ?? "",
      kind: c.kind ?? "web",
      identity_required: !!c.identity_required,
      hmac_secret: "",
      isNew: false,
    });
    setEditing(true);
  };
  const newChannel = () => {
    setConfirmDel(false);
    setErr("");
    setForm(BLANK);
    setEditing(true);
  };

  const save = async () => {
    if (form.isNew && !form.token.trim()) {
      setErr(t("A token is required."));
      return;
    }
    setSaving(true);
    setErr("");
    const payload = {
      label: form.label.trim() || undefined,
      product: form.product.trim() || undefined,
      kind: form.kind,
      identity_required: form.identity_required,
      ...(form.hmac_secret.trim() ? { hmac_secret: form.hmac_secret.trim() } : {}),
    };
    const r = form.isNew
      ? await channelsAdmin.create({ token: form.token.trim(), ...payload })
      : await channelsAdmin.update(form.token, payload);
    setSaving(false);
    if (r.ok && r.data) {
      setForm((f) => ({ ...f, isNew: false, hmac_secret: "" }));
      loadList();
    } else {
      setErr(r.status === 409 ? t("That token already exists.") : t("Couldn't save the channel."));
    }
  };

  const del = async () => {
    if (form.isNew) return;
    if (!confirmDel) {
      setConfirmDel(true);
      return;
    }
    await channelsAdmin.remove(form.token);
    setConfirmDel(false);
    setEditing(false);
    setForm(BLANK);
    loadList();
  };

  return (
    <div className="kb">
      <section className="list">
        <header className="list-head">
          <div className="list-title-row">
            <h1 className="list-title">{t("Channels")}</h1>
            <button className="btn btn--primary btn--sm" onClick={newChannel}>
              {t("+ New")}
            </button>
          </div>
          <p className="list-hint">{t("Intake taps — one per product surface.")}</p>
        </header>
        <div className="list-scroll">
          {loading && list.length === 0 && <div className="empty">{t("Loading…")}</div>}
          {!loading && list.length === 0 && <div className="empty">{t("No channels yet.")}</div>}
          {list.map((c) => (
            <button
              key={c.token}
              className={`row${!form.isNew && c.token === form.token ? " is-selected" : ""}`}
              onClick={() => open(c)}
            >
              <span className="row-main">
                <span className="row-top">
                  <span className="row-title">{c.label || c.token}</span>
                </span>
                <span className="row-sub mono-sm">{c.token}</span>
                <span className="row-meta">
                  {c.product && <span className="chip chip--status">{c.product}</span>}
                  <span className="chip chip--draft">{c.kind ?? "web"}</span>
                  {c.identity_required && <span className="chip chip--draft">{t("Identity")}</span>}
                </span>
              </span>
            </button>
          ))}
        </div>
      </section>

      <section className="kb-editor">
        {editing ? (
          <>
            <div className="kb-ed-head">
              <input
                className="kb-title-input"
                placeholder={t("Channel label")}
                value={form.label}
                onChange={(e) => setForm((f) => ({ ...f, label: e.target.value }))}
              />
              <div className="kb-ed-actions">
                {!form.isNew && (
                  <button className={`btn btn--ghost${confirmDel ? " btn--danger" : ""}`} onClick={del}>
                    {confirmDel ? t("Confirm delete") : t("Delete")}
                  </button>
                )}
                <button className="btn btn--primary" onClick={save} disabled={saving}>
                  {saving ? t("Saving…") : t("Save")}
                </button>
              </div>
            </div>
            <div className="kb-meta">
              <label className="kb-field">
                <span>{form.isNew ? t("Token") : t("Token (immutable)")}</span>
                <input
                  value={form.token}
                  placeholder={t("ch_acme_web")}
                  disabled={!form.isNew}
                  onChange={(e) => setForm((f) => ({ ...f, token: e.target.value }))}
                />
              </label>
              <label className="kb-field">
                <span>{t("Product")}</span>
                <input
                  value={form.product}
                  placeholder={t("e.g. Billing")}
                  onChange={(e) => setForm((f) => ({ ...f, product: e.target.value }))}
                />
              </label>
              <label className="kb-field">
                <span>{t("Kind")}</span>
                <Select
                  value={form.kind}
                  onChange={(v) => setForm((f) => ({ ...f, kind: v }))}
                  options={[
                    { value: "web", label: t("Web (widget)") },
                    { value: "email", label: t("Email") },
                  ]}
                  ariaLabel={t("Kind")}
                />
              </label>
              <label className="kb-field">
                <span>{t("Identity")}</span>
                <Select
                  value={form.identity_required ? "yes" : "no"}
                  onChange={(v) => setForm((f) => ({ ...f, identity_required: v === "yes" }))}
                  options={[
                    { value: "no", label: t("Not required") },
                    { value: "yes", label: t("Verified only") },
                  ]}
                  ariaLabel={t("Identity required")}
                />
              </label>
              <label className="kb-field">
                <span>{form.isNew ? t("HMAC secret") : t("HMAC secret (leave blank to keep)")}</span>
                <input
                  value={form.hmac_secret}
                  placeholder={t("optional")}
                  onChange={(e) => setForm((f) => ({ ...f, hmac_secret: e.target.value }))}
                />
              </label>
            </div>
            {err && <div className="ed-error">{err}</div>}
            <div className="ed-note">
              {t("Embed this tap with its token; conversations it opens are tagged")}{" "}
              <b>{form.product || t("(no product)")}</b> {t("in the queue.")}
            </div>
          </>
        ) : (
          <div className="thread-empty">{t("Select a channel, or create a new one.")}</div>
        )}
      </section>
    </div>
  );
}
