// Knowledge — the help-article surface. A list + an editor: agents write the
// articles the widget serves (public) and the internal playbook (internal).
// CRUD against /api/v1/articles. Markdown body in a plain textarea (parity with
// the legacy desk); rendering is the widget's job.
import { useCallback, useEffect, useState } from "react";
import { Select } from "@forkable-co/ui";
import { articles as kbApi } from "./api";
import type { Article } from "./api";
import { IconSearch } from "./icons";

type Form = {
  id?: number;
  title: string;
  body: string;
  category: string;
  visibility: "public" | "internal";
  published: boolean;
};
const BLANK: Form = { title: "", body: "", category: "", visibility: "public", published: false };

export function KB() {
  const [list, setList] = useState<Article[]>([]);
  const [q, setQ] = useState("");
  const [drafts, setDrafts] = useState(true);
  const [loading, setLoading] = useState(true);

  const [editing, setEditing] = useState(false);
  const [form, setForm] = useState<Form>(BLANK);
  const [saving, setSaving] = useState(false);
  const [confirmDel, setConfirmDel] = useState(false);

  const loadList = useCallback(() => {
    setLoading(true);
    kbApi.list({ q, includeDrafts: drafts }).then((r) => {
      setLoading(false);
      if (r.ok && r.data) setList(r.data);
    });
  }, [q, drafts]);

  useEffect(() => {
    const t = setTimeout(loadList, q ? 200 : 0);
    return () => clearTimeout(t);
  }, [loadList, q]);

  const open = (a: Article) => {
    setConfirmDel(false);
    kbApi.get(a.id).then((r) => {
      const art = r.ok && r.data ? r.data : a;
      setForm({
        id: art.id,
        title: art.title,
        body: art.body ?? "",
        category: art.category ?? "",
        visibility: art.visibility,
        published: art.published,
      });
      setEditing(true);
    });
  };
  const newArticle = () => {
    setConfirmDel(false);
    setForm(BLANK);
    setEditing(true);
  };

  const save = async () => {
    if (!form.title.trim()) return;
    setSaving(true);
    const payload = {
      title: form.title,
      body: form.body,
      category: form.category.trim() || null,
      visibility: form.visibility,
      published: form.published,
    };
    const r = form.id ? await kbApi.update(form.id, payload) : await kbApi.create(payload);
    setSaving(false);
    if (r.ok && r.data) {
      setForm((f) => ({ ...f, id: r.data!.id }));
      loadList();
    }
  };

  const del = async () => {
    if (!form.id) return;
    if (!confirmDel) {
      setConfirmDel(true);
      return;
    }
    await kbApi.remove(form.id);
    setConfirmDel(false);
    setEditing(false);
    setForm(BLANK);
    loadList();
  };

  return (
    <div className="kb">
      {/* Article list */}
      <section className="list">
        <header className="list-head">
          <div className="list-title-row">
            <h1 className="list-title">Knowledge</h1>
            <button className="btn btn--primary btn--sm" onClick={newArticle}>
              + New
            </button>
          </div>
          <div className="search kb-search">
            <IconSearch />
            <input placeholder="Search articles…" value={q} onChange={(e) => setQ(e.target.value)} />
          </div>
          <label className="kb-drafts">
            <input type="checkbox" checked={drafts} onChange={(e) => setDrafts(e.target.checked)} />
            Include drafts
          </label>
        </header>
        <div className="list-scroll">
          {loading && list.length === 0 && <div className="empty">Loading…</div>}
          {!loading && list.length === 0 && <div className="empty">No articles yet.</div>}
          {list.map((a) => (
            <button
              key={a.id}
              className={`row${a.id === form.id ? " is-selected" : ""}`}
              onClick={() => open(a)}
            >
              <span className="row-main">
                <span className="row-top">
                  <span className="row-title">{a.title || "(untitled)"}</span>
                </span>
                <span className="row-meta">
                  <span className={`chip ${a.published ? "chip--status" : "chip--draft"}`}>
                    {a.published ? "Published" : "Draft"}
                  </span>
                  {a.visibility === "internal" && <span className="chip chip--draft">Internal</span>}
                  {a.category && <span className="row-prod">{a.category}</span>}
                </span>
              </span>
            </button>
          ))}
        </div>
      </section>

      {/* Editor */}
      <section className="kb-editor">
        {editing ? (
          <>
            <div className="kb-ed-head">
              <input
                className="kb-title-input"
                placeholder="Article title"
                value={form.title}
                onChange={(e) => setForm((f) => ({ ...f, title: e.target.value }))}
              />
              <div className="kb-ed-actions">
                {form.id && (
                  <button className={`btn btn--ghost${confirmDel ? " btn--danger" : ""}`} onClick={del}>
                    {confirmDel ? "Confirm delete" : "Delete"}
                  </button>
                )}
                <button className="btn btn--primary" onClick={save} disabled={saving || !form.title.trim()}>
                  {saving ? "Saving…" : "Save"}
                </button>
              </div>
            </div>
            <div className="kb-meta">
              <label className="kb-field">
                <span>Category</span>
                <input
                  value={form.category}
                  placeholder="e.g. Billing"
                  onChange={(e) => setForm((f) => ({ ...f, category: e.target.value }))}
                />
              </label>
              <label className="kb-field">
                <span>Visibility</span>
                <Select
                  value={form.visibility}
                  onChange={(v) => setForm((f) => ({ ...f, visibility: v as "public" | "internal" }))}
                  options={[
                    { value: "public", label: "Public (widget)" },
                    { value: "internal", label: "Internal (agents)" },
                  ]}
                  ariaLabel="Visibility"
                />
              </label>
              <label className="kb-field">
                <span>Status</span>
                <Select
                  value={form.published ? "published" : "draft"}
                  onChange={(v) => setForm((f) => ({ ...f, published: v === "published" }))}
                  options={[
                    { value: "draft", label: "Draft", dot: "var(--faint)" },
                    { value: "published", label: "Published", dot: "var(--status-done)" },
                  ]}
                  ariaLabel="Status"
                />
              </label>
            </div>
            <textarea
              className="kb-body"
              placeholder="Write the article in Markdown…"
              value={form.body}
              onChange={(e) => setForm((f) => ({ ...f, body: e.target.value }))}
            />
          </>
        ) : (
          <div className="thread-empty">Select an article, or create a new one.</div>
        )}
      </section>
    </div>
  );
}
