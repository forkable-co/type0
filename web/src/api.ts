// Typed REST + SSE client for the type0 agent API. Shapes match the live
// /api/v1 responses (verified against a running server): numeric ids, a nested
// `contact` object, no conversation subject (title = contact), and `product`
// derived from the originating channel — not a field on the conversation.

export type Status = "pending" | "open" | "snoozed" | "resolved";
export type Priority = "none" | "low" | "medium" | "high" | "urgent";
export type MessageType = "incoming" | "outgoing" | "activity";

export type Agent = { id: number; email?: string; name: string; role?: string; active?: boolean };
export type Team = { id: number; name: string };
export type Channel = {
  token: string;
  label?: string | null;
  product?: string | null;
  kind?: string; // "web" | "email"
  identity_required?: boolean;
};
export type Contact = {
  id: number;
  name: string | null;
  email: string | null;
  identifier: string | null;
};

export type Conversation = {
  id: number;
  channel: string; // channel token → product via the channels map
  status: Status;
  priority: Priority;
  contact_id: number;
  contact: Contact | null;
  assignee_id: number | null;
  team_id: number | null;
  labels?: string[];
  created_at?: string;
  last_activity_at?: string;
};

export type Message = {
  id: number;
  conversation_id: number;
  type: MessageType;
  content: string;
  private?: boolean;
  created_at: string;
};

export type ApiResult<T> = { ok: boolean; status: number; data: T | null };

const TOKEN_KEY = "type0_token";

export function getToken(): string {
  try {
    return localStorage.getItem(TOKEN_KEY) || "";
  } catch {
    return "";
  }
}
export function setToken(t: string | null | undefined) {
  try {
    if (t) localStorage.setItem(TOKEN_KEY, t);
    else localStorage.removeItem(TOKEN_KEY);
  } catch {
    /* ignore */
  }
}

/**
 * Suite single-sign-on handoff. The gateway launches type0 at `/enter?token=<id0>`,
 * which validates the id0 token, mints an agent session, and redirects here with the
 * session token in the URL fragment (`#t=<token>` — a fragment, not a query, so it is
 * never sent to the server or logged). Consume it once: store it as our bearer and
 * strip it from the URL so a reload/back doesn't replay it. Idempotent (a second call
 * finds no fragment). Call before reading getToken() on boot.
 */
export function consumeSsoHash() {
  try {
    const m = /[#&]t=([^&]+)/.exec(window.location.hash);
    if (!m) return;
    setToken(decodeURIComponent(m[1]));
    const url = window.location.pathname + window.location.search;
    window.history.replaceState(null, "", url);
  } catch {
    /* ignore */
  }
}

export async function api<T = unknown>(
  method: string,
  path: string,
  body?: unknown,
): Promise<ApiResult<T>> {
  const headers: Record<string, string> = {};
  if (body) headers["content-type"] = "application/json";
  const token = getToken();
  if (token) headers["authorization"] = "Bearer " + token;
  try {
    const r = await fetch(path, {
      method,
      headers,
      body: body ? JSON.stringify(body) : undefined,
    });
    let data: T | null = null;
    if (r.status !== 204) {
      try {
        data = (await r.json()) as T;
      } catch {
        data = null;
      }
    }
    return { ok: r.ok, status: r.status, data };
  } catch {
    return { ok: false, status: 0, data: null };
  }
}

// ── Endpoints ──────────────────────────────────────────────────────────────
export const auth = {
  login: (email: string, password: string) =>
    api<{ token: string; agent: Agent }>("POST", "/auth/login", { email, password }),
  logout: () => api("POST", "/auth/logout"),
  me: () => api<Agent>("GET", "/api/v1/me"),
};

export const refs = {
  agents: () => api<Agent[]>("GET", "/api/v1/agents"),
  teams: () => api<Team[]>("GET", "/api/v1/teams"),
  channels: () => api<Channel[]>("GET", "/api/v1/channels"),
};

export type Count = { key: string; count: number };
export type IdCount = { id: number | null; count: number };
export type Metrics = {
  window_days: number;
  open: number;
  by_status: Count[];
  by_priority: Count[];
  by_channel: Count[];
  by_team: IdCount[];
  open_per_agent: IdCount[];
  created: number;
  resolved: number;
  avg_first_response_secs: number | null;
  avg_resolution_secs: number | null;
  messages_incoming: number;
  messages_outgoing: number;
  messages_activity: number;
  sla_response_breached?: number;
  sla_resolution_breached?: number;
  csat_count: number;
  csat_avg?: number;
  csat_satisfied: number;
};

export const metrics = {
  get: (days: number) => api<Metrics>("GET", `/api/v1/metrics?days=${days}`),
};

export type Article = {
  id: number;
  slug: string;
  title: string;
  body: string;
  body_html?: string;
  category: string | null;
  published: boolean;
  visibility: "public" | "internal";
  created_at?: string;
  updated_at?: string;
};
export type ArticleInput = {
  title: string;
  body: string;
  category?: string | null;
  slug?: string;
  published?: boolean;
  visibility?: "public" | "internal";
};

export const articles = {
  list: (opts: { q?: string; includeDrafts?: boolean } = {}) => {
    const params: string[] = ["limit=200"];
    if (opts.includeDrafts) params.push("include_drafts=true");
    if (opts.q) params.push("q=" + encodeURIComponent(opts.q));
    return api<Article[]>("GET", "/api/v1/articles?" + params.join("&"));
  },
  get: (id: number) => api<Article>("GET", `/api/v1/articles/${id}`),
  create: (body: ArticleInput) => api<Article>("POST", "/api/v1/articles", body),
  update: (id: number, body: Partial<ArticleInput>) =>
    api<Article>("PATCH", `/api/v1/articles/${id}`, body),
  remove: (id: number) => api("DELETE", `/api/v1/articles/${id}`),
};

// ── Channels (admin CRUD) ───────────────────────────────────────────────────
export type ChannelInput = {
  token?: string;
  label?: string;
  product?: string;
  kind?: string;
  identity_required?: boolean;
  hmac_secret?: string;
};
export const channelsAdmin = {
  create: (b: ChannelInput) => api<Channel>("POST", "/api/v1/channels", b),
  update: (token: string, b: Partial<ChannelInput>) =>
    api<Channel>("PATCH", `/api/v1/channels/${encodeURIComponent(token)}`, b),
  remove: (token: string) => api("DELETE", `/api/v1/channels/${encodeURIComponent(token)}`),
};

// ── Problems (detected from signals; read-only here) ────────────────────────
export type Problem = {
  id: number;
  slug: string;
  title: string;
  kind: string; // http_error | slow_response | js_error | availability | custom
  route: string;
  status: string; // watching | open | mitigating | resolved
  severity: string; // info | warn | critical
  affected_count: number;
  occurrences: number;
  public: boolean;
  updated_at?: string;
};
export const problems = {
  list: () => api<Problem[]>("GET", "/api/v1/problems"),
};

// ── Audit log (read-only; admin) ────────────────────────────────────────────
export type AuditEntry = {
  id: number;
  at: string;
  actor_kind: string; // agent | service | system
  actor_id?: number | null;
  actor_label: string;
  action: string; // dotted verb, e.g. article.delete
  entity_type: string;
  entity_id?: string | null;
  summary?: string | null;
};
export const audit = {
  list: () => api<AuditEntry[]>("GET", "/api/v1/audit?limit=200"),
};

/** Server-side filters. Product + assignee are applied client-side (a product
 * spans several channel taps; assignee uses "mine"/"unassigned"). */
export type ConvQuery = { status?: string; priority?: string };

export type ConvPatch = Partial<{
  status: Status;
  priority: Priority;
  assignee_id: number | null;
  team_id: number | null;
}>;

export const conversations = {
  list: (q: ConvQuery = {}) => {
    const params = Object.entries(q)
      .filter(([, v]) => v && v !== "all")
      .map(([k, v]) => `${k}=${encodeURIComponent(v as string)}`);
    return api<Conversation[]>(
      "GET",
      "/api/v1/conversations" + (params.length ? "?" + params.join("&") : ""),
    );
  },
  get: (id: number) => api<Conversation>("GET", `/api/v1/conversations/${id}`),
  messages: (id: number) => api<Message[]>("GET", `/api/v1/conversations/${id}/messages`),
  reply: (id: number, content: string) =>
    api<Message>("POST", `/api/v1/conversations/${id}/messages`, { content, type: "outgoing" }),
  patch: (id: number, body: ConvPatch) =>
    api<Conversation>("PATCH", `/api/v1/conversations/${id}`, body),
};

/** Open an SSE stream for a conversation. `onMessage` fires on each new message. */
export function streamConversation(id: number, onMessage: (m: Message) => void): EventSource {
  const token = getToken();
  const url =
    `/api/v1/conversations/${id}/stream` + (token ? `?token=${encodeURIComponent(token)}` : "");
  const es = new EventSource(url);
  es.addEventListener("message.created", (ev) => {
    try {
      onMessage(JSON.parse((ev as MessageEvent).data) as Message);
    } catch {
      /* ignore malformed */
    }
  });
  return es;
}
