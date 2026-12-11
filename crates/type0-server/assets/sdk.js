// type0 widget SDK (contract §4). Framework-free. Served at /widget/v1/sdk.js.
// Help-first: opens to a searchable help center (self-serve deflection); chat is the fallback.
//
// Rendered inside a Shadow DOM so host-page CSS can't leak in or out. All colour, type and
// shape come from CSS custom properties (the --type0-* API) that default to the type0 teal
// system (light + dark via prefers-color-scheme) and can be brand-matched by the host.
//
// Host usage:
//   window.type0.run({ channelToken: "...", baseUrl: "https://help.example.org" });
//   window.type0.setUser("user-id", { name, email, identifier_hash });   // identity_hash from host
//   // options:
//   //   run({ ..., help: false })                 → open straight to chat
//   //   run({ ..., theme: "light" | "dark" })     → force a theme (default: follow prefers-color-scheme)
//   //   run({ ..., accent: "#7c3aed", accentFg: "#fff", surface, fg, muted, line, radius, font })
//   //                                             → brand the widget (any subset). Host CSS may also
//   //                                                set these as --type0-* on the .type0-widget host.
//   //   telemetry: run({ ..., telemetry: true | { slowMs: 3000 } })  → report slow loads, JS errors and
//   //     failed resource loads (404s) to type0 as signals (proactive outreach). Attributed when setUser ran.
//   window.type0.report("http_error", "/billing", "critical", { status: 404 });  // manual signal
(function () {
  var S = { base: "", token: "", source: null, streamTok: null, conv: null, seen: {}, es: null, help: true, theme: null, brand: null };

  function req(method, path, body) {
    return fetch(S.base + path, {
      method: method,
      headers: body ? { "content-type": "application/json" } : {},
      body: body ? JSON.stringify(body) : undefined,
    }).then(function (r) { return r.ok ? r.json() : Promise.reject(r.status); });
  }
  var get = function (p) { return req("GET", p); };
  var post = function (p, b) { return req("POST", p, b || {}); };
  var churl = function (suffix) {
    return "/api/public/v1/channels/" + encodeURIComponent(S.token) + "/contacts" + (suffix || "");
  };

  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  }

  // Map run() branding options → inline --type0-* custom properties on the host element.
  // Inline host props override the :host defaults; unset keys fall through to the token defaults.
  var BRAND_KEYS = {
    accent: "--type0-accent", accentFg: "--type0-accent-fg", surface: "--type0-surface",
    surface2: "--type0-surface-2", fg: "--type0-fg", muted: "--type0-muted",
    line: "--type0-line", radius: "--type0-radius", font: "--type0-font",
  };
  function brandFrom(cfg) {
    var b = null;
    for (var k in BRAND_KEYS) {
      if (cfg[k] != null) { b = b || {}; b[BRAND_KEYS[k]] = String(cfg[k]); }
    }
    return b;
  }
  function applyBrand(host, brand) {
    if (!brand) return;
    for (var name in brand) host.style.setProperty(name, brand[name]);
  }

  // Shadow-DOM stylesheet. The :host block is a SCOPED, baked-in projection of
  // type0's @0/tokens skin, exposed as the --type0-* public theming API — light
  // default + dark via prefers-color-scheme, or a forced [data-theme]. The widget
  // runs inside third-party pages, so it cannot read @0/tokens' :root variables;
  // the skin values are snapshotted here and must be re-synced when type0's skin
  // changes. Value <-> @0/tokens: accent=--accent, accent-fg=--on-accent,
  // surface=--surface, surface-2=--surface-2, fg=--ink, muted=--muted, line=--line.
  // Deliberate widget-chrome deviations (a floating launcher/panel, not an in-app
  // card): a rounder --type0-radius (16px vs --r 12px) and a punchier overlay
  // --type0-shadow. Host sites override any of these via run({...}) or by setting
  // --type0-* on the .type0-widget host element.
  var STYLES =
    ':host{all:initial;' +
    '--type0-accent:#0f766e;--type0-accent-fg:#ffffff;' +   // --accent / --on-accent (teal-700: AA on white)
    '--type0-surface:#ffffff;--type0-surface-2:#eef3f3;' +
    '--type0-fg:#19231f;--type0-muted:#5c686c;--type0-line:#e1e9ea;' +
    '--type0-radius:16px;--type0-font:system-ui,-apple-system,"Segoe UI",Roboto,sans-serif;' +
    '--type0-shadow:0 8px 32px rgba(16,32,30,.18);' +
    'font-family:var(--type0-font);line-height:1.45;}' +
    '@media (prefers-color-scheme:dark){:host(:not([data-theme="light"])){' +
    '--type0-surface:#141b1f;--type0-surface-2:#1b2429;--type0-fg:#e6edf0;--type0-muted:#99a6ad;' +
    '--type0-line:#273036;--type0-accent:#2dd4bf;--type0-accent-fg:#06201d;' +
    '--type0-shadow:0 10px 36px rgba(0,0,0,.5);}}' +
    ':host([data-theme="dark"]){' +
    '--type0-surface:#141b1f;--type0-surface-2:#1b2429;--type0-fg:#e6edf0;--type0-muted:#99a6ad;' +
    '--type0-line:#273036;--type0-accent:#2dd4bf;--type0-accent-fg:#06201d;' +
    '--type0-shadow:0 10px 36px rgba(0,0,0,.5);}' +
    '*{box-sizing:border-box;}[hidden]{display:none!important;}' +
    'button{font:inherit;}' +
    '.t0-launch{position:fixed;right:20px;bottom:20px;width:56px;height:56px;border-radius:50%;border:0;' +
    'background:var(--type0-accent);color:var(--type0-accent-fg);cursor:pointer;z-index:2147483000;' +
    'box-shadow:var(--type0-shadow);display:grid;place-items:center;transition:transform .12s ease,filter .12s ease;}' +
    '.t0-launch:hover{filter:brightness(1.06);transform:translateY(-1px);}' +
    '.t0-launch svg{width:25px;height:25px;}' +
    '.t0-panel{position:fixed;right:20px;bottom:88px;width:360px;max-width:calc(100vw - 32px);' +
    'height:520px;max-height:calc(100vh - 108px);background:var(--type0-surface);border:1px solid var(--type0-line);' +
    'border-radius:var(--type0-radius);box-shadow:var(--type0-shadow);display:flex;flex-direction:column;' +
    'overflow:hidden;z-index:2147483000;color:var(--type0-fg);font-size:14px;}' +
    '.t0-head{background:var(--type0-accent);color:var(--type0-accent-fg);padding:13px 14px;font-weight:700;' +
    'display:flex;align-items:center;gap:8px;}' +
    '.t0-iconbtn{background:transparent;border:0;color:inherit;cursor:pointer;font-size:17px;line-height:1;' +
    'padding:2px 5px;border-radius:7px;opacity:.9;}' +
    '.t0-iconbtn:hover{opacity:1;background:rgba(255,255,255,.16);}' +
    '.t0-title{flex:1;font-size:14px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}' +
    '.t0-help,.t0-chat{flex:1;display:flex;flex-direction:column;min-height:0;}' +
    '.t0-search-box{padding:12px;border-bottom:1px solid var(--type0-line);}' +
    '.t0-search,.t0-input{font:inherit;background:var(--type0-surface);color:var(--type0-fg);}' +
    '.t0-search{width:100%;border:1px solid var(--type0-line);border-radius:10px;padding:10px 12px;outline:none;}' +
    '.t0-search:focus{border-color:var(--type0-accent);box-shadow:0 0 0 3px color-mix(in srgb,var(--type0-accent) 20%,transparent);}' +
    '.t0-results{flex:1;overflow-y:auto;padding:10px 12px;display:flex;flex-direction:column;gap:8px;}' +
    '.t0-art{padding:11px 12px;border:1px solid var(--type0-line);border-radius:10px;cursor:pointer;' +
    'background:var(--type0-surface);transition:border-color .1s ease,background .1s ease;}' +
    '.t0-art:hover{border-color:var(--type0-accent);background:var(--type0-surface-2);}' +
    '.t0-art-title{font-weight:600;}.t0-art-cat{color:var(--type0-muted);font-size:12px;margin-top:2px;}' +
    '.t0-note{color:var(--type0-muted);padding:8px;font-size:13px;}' +
    '.t0-article{line-height:1.55;padding:4px 2px;overflow-wrap:anywhere;}.t0-article img{max-width:100%;height:auto;}' +
    '.t0-cta{margin:10px 12px;border:0;background:var(--type0-accent);color:var(--type0-accent-fg);border-radius:10px;' +
    'padding:11px;cursor:pointer;font-weight:600;}.t0-cta:hover{filter:brightness(1.06);}' +
    '.t0-list{flex:1;overflow-y:auto;padding:12px;display:flex;flex-direction:column;gap:8px;}' +
    '.t0-bar{display:flex;border-top:1px solid var(--type0-line);}' +
    '.t0-input{flex:1;border:0;padding:12px;outline:none;min-width:0;}' +
    '.t0-send{border:0;background:var(--type0-accent);color:var(--type0-accent-fg);padding:0 16px;cursor:pointer;font-weight:600;}' +
    '.t0-send:hover{filter:brightness(1.06);}' +
    '.t0-bub{max-width:80%;padding:9px 12px;border-radius:14px;white-space:pre-wrap;overflow-wrap:anywhere;}' +
    '.t0-bub.in{align-self:flex-start;background:var(--type0-surface-2);color:var(--type0-fg);border-bottom-left-radius:4px;}' +
    '.t0-bub.out{align-self:flex-end;background:var(--type0-accent);color:var(--type0-accent-fg);border-bottom-right-radius:4px;}' +
    '.t0-sug,.t0-csat{align-self:flex-start;max-width:85%;display:flex;flex-direction:column;gap:6px;}' +
    '.t0-sug-label,.t0-csat-label{color:var(--type0-muted);font-size:12px;}' +
    '.t0-chip{text-align:left;border:1px solid var(--type0-line);background:var(--type0-surface-2);color:var(--type0-fg);' +
    'border-radius:10px;padding:8px 10px;cursor:pointer;font:inherit;}.t0-chip:hover{border-color:var(--type0-accent);}' +
    '.t0-stars{display:flex;gap:4px;}' +
    '.t0-star{border:0;background:transparent;cursor:pointer;font-size:23px;line-height:1;padding:0;color:var(--type0-muted);}';

  var CHAT_SVG = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" ' +
    'stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' +
    '<path d="M21 11.5a8.5 8.5 0 0 1-12.2 7.7L3 21l1.9-5.7A8.5 8.5 0 1 1 21 11.5z"/></svg>';

  var host, panel, headTitle, backBtn, helpView, sbox, results, search, chatView, list, input;

  function ui() {
    host = document.createElement("div");
    host.className = "type0-widget";
    if (S.theme) host.setAttribute("data-theme", S.theme);
    var root = host.attachShadow({ mode: "open" });

    var style = document.createElement("style");
    style.textContent = STYLES;
    root.appendChild(style);
    applyBrand(host, S.brand);

    var btn = el("button", "t0-launch");
    btn.setAttribute("aria-label", "Open help and chat");
    btn.innerHTML = CHAT_SVG;

    panel = el("div", "t0-panel");
    panel.hidden = true;
    panel.setAttribute("role", "dialog");
    panel.setAttribute("aria-label", "Help and chat");

    var head = el("div", "t0-head");
    backBtn = el("button", "t0-iconbtn", "‹");       // ‹
    backBtn.setAttribute("aria-label", "Back");
    backBtn.hidden = true;
    headTitle = el("span", "t0-title", "Help");
    var closeBtn = el("button", "t0-iconbtn", "✕");  // ✕
    closeBtn.setAttribute("aria-label", "Close");
    head.appendChild(backBtn); head.appendChild(headTitle); head.appendChild(closeBtn);

    // ----- help view -----
    helpView = el("div", "t0-help");
    sbox = el("div", "t0-search-box");
    search = el("input", "t0-search");
    search.placeholder = "Search for help…";
    search.setAttribute("aria-label", "Search for help");
    sbox.appendChild(search);
    results = el("div", "t0-results");
    var chatCta = el("button", "t0-cta", "Still need help? Chat with us");
    helpView.appendChild(sbox); helpView.appendChild(results); helpView.appendChild(chatCta);

    // ----- chat view -----
    chatView = el("div", "t0-chat");
    chatView.hidden = true;
    list = el("div", "t0-list");
    var bar = el("div", "t0-bar");
    input = el("input", "t0-input");
    input.placeholder = "Type a message…";
    input.setAttribute("aria-label", "Message");
    var send = el("button", "t0-send", "Send");
    bar.appendChild(input); bar.appendChild(send);
    chatView.appendChild(list); chatView.appendChild(bar);

    panel.appendChild(head); panel.appendChild(helpView); panel.appendChild(chatView);
    root.appendChild(btn); root.appendChild(panel);
    document.body.appendChild(host);

    btn.onclick = function () {
      var open = panel.hidden;
      panel.hidden = !open;
      if (open) { S.help ? showHelp() : startChat(); }
    };
    closeBtn.onclick = function () { panel.hidden = true; };
    backBtn.onclick = showHelp;
    chatCta.onclick = startChat;
    send.onclick = sendMsg;
    input.onkeydown = function (e) { if (e.key === "Enter") sendMsg(); };
    var t;
    search.oninput = function () { clearTimeout(t); t = setTimeout(function () { searchHelp(search.value); }, 200); };
  }

  // ----- help -----
  function showHelp() {
    chatView.hidden = true;
    helpView.hidden = false;
    sbox.hidden = false;
    backBtn.hidden = true;
    headTitle.textContent = "Help";
    searchHelp(search.value);
  }
  function searchHelp(q) {
    get("/api/public/v1/help/articles?limit=20" + (q ? "&q=" + encodeURIComponent(q) : "")).then(function (rows) {
      results.innerHTML = "";
      if (!rows || !rows.length) {
        results.appendChild(el("div", "t0-note", q ? "No articles match your search." : "No help articles yet."));
        return;
      }
      rows.forEach(function (a) {
        var item = el("div", "t0-art");
        item.appendChild(el("div", "t0-art-title", a.title));
        if (a.category) item.appendChild(el("div", "t0-art-cat", a.category));
        item.onclick = function () { openArticle(a.slug); };
        results.appendChild(item);
      });
    })["catch"](function () {
      results.innerHTML = "";
      results.appendChild(el("div", "t0-note", "Couldn't load help right now."));
    });
  }
  function openArticle(slug) {
    get("/api/public/v1/help/articles/" + encodeURIComponent(slug)).then(function (a) {
      helpView.hidden = false;
      chatView.hidden = true;
      backBtn.hidden = false;
      headTitle.textContent = a.title;
      results.innerHTML = "";
      sbox.hidden = true;
      var body = el("div", "t0-article");
      if (a.body_html) {
        body.innerHTML = a.body_html;        // sanitised server-side (no raw HTML, safe URLs only)
      } else {
        body.textContent = a.body || "";
      }
      results.appendChild(body);             // images are kept in bounds by .t0-article img { max-width:100% }
    })["catch"](function () {});
  }

  // ----- chat -----
  function render(m) {
    if (S.seen[m.id]) return; S.seen[m.id] = 1;          // dedupe by id (SSE may replay)
    if (m.type === "activity") return;                   // system notes aren't shown to end-users
    var mine = m.type === "incoming";
    var row = el("div", "t0-bub " + (mine ? "out" : "in"), m.content);
    list.appendChild(row); list.scrollTop = list.scrollHeight;
  }
  // Bot-suggested help articles, shown as clickable chips inside the chat (deflection mid-chat).
  function renderSuggestions(articles) {
    if (!articles || !articles.length) return;
    var wrap = el("div", "t0-sug");
    wrap.appendChild(el("div", "t0-sug-label", "Articles that might help:"));
    articles.forEach(function (a) {
      var chip = el("button", "t0-chip", a.title);
      chip.onclick = function () { openArticle(a.slug); };
      wrap.appendChild(chip);
    });
    list.appendChild(wrap); list.scrollTop = list.scrollHeight;
  }
  function openStream() {
    var url = S.base + churl("/" + S.source + "/conversations/" + S.conv + "/stream?stream_token=" + encodeURIComponent(S.streamTok));
    S.es = new EventSource(url);                           // auto-reconnect + Last-Event-ID resume
    S.es.addEventListener("message.created", function (ev) {
      try { render(JSON.parse(ev.data)); } catch (e) {}
    });
    S.es.addEventListener("articles.suggested", function (ev) {
      try { renderSuggestions(JSON.parse(ev.data).articles); } catch (e) {}
    });
    S.es.addEventListener("conversation.updated", function (ev) {
      try { if (JSON.parse(ev.data).status === "resolved") askCsat(); } catch (e) {}
    });
  }
  // After resolution, invite a 1–5 rating (once).
  function askCsat() {
    if (S.rated || !S.conv) return;
    S.rated = true;
    var wrap = el("div", "t0-csat");
    wrap.appendChild(el("div", "t0-csat-label", "How did we do?"));
    var stars = el("div", "t0-stars");
    for (var i = 1; i <= 5; i++) {
      (function (score) {
        var b = el("button", "t0-star", "☆");        // ☆
        b.setAttribute("aria-label", score + " star" + (score > 1 ? "s" : ""));
        b.onmouseover = function () { paintStars(stars, score); };
        b.onclick = function () {
          post(churl("/" + S.source + "/conversations/" + S.conv + "/csat"), { score: score })["catch"](function () {});
          wrap.innerHTML = ""; wrap.appendChild(el("div", "t0-csat-label", "Thanks for your feedback!"));
        };
        stars.appendChild(b);
      })(i);
    }
    stars.onmouseout = function () { paintStars(stars, 0); };
    wrap.appendChild(stars);
    list.appendChild(wrap); list.scrollTop = list.scrollHeight;
  }
  function paintStars(container, upto) {
    Array.prototype.forEach.call(container.children, function (b, idx) {
      b.textContent = idx < upto ? "★" : "☆";   // ★ / ☆
      b.style.color = idx < upto ? "#e3b341" : "var(--type0-muted)";
    });
  }
  // Establish a chat session on demand (anonymous when the host hasn't called setUser and the
  // channel allows it). Resolves once S.conv is ready.
  function ensureChat() {
    if (S.conv) return Promise.resolve();
    return post(churl(), {}).then(function (r) {
      S.source = r.source_id; S.streamTok = r.stream_token;
      return post(churl("/" + S.source + "/conversations"), {});
    }).then(function (c) { S.conv = c.id; openStream(); });
  }
  function startChat() {
    sbox.hidden = false;
    ensureChat().then(function () {
      helpView.hidden = true;
      chatView.hidden = false;
      backBtn.hidden = false;
      headTitle.textContent = "Chat";
    })["catch"](function () {
      results.innerHTML = "";
      results.appendChild(el("div", "t0-note", "Please sign in on this site to start a chat."));
    });
  }
  function sendMsg() {
    var text = (input.value || "").trim();
    if (!text || !S.conv) return;
    input.value = "";
    post(churl("/" + S.source + "/conversations/" + S.conv + "/messages"), { content: text })["catch"](function () {});
  }

  // --- telemetry beacon (opt-in: run({ telemetry: true | { slowMs } })) ---
  // Reports what the browser sees — slow page loads, JS errors, failed resource loads (likely 404s) —
  // to the channel-scoped public signals endpoint. Attributed to the signed-in user when setUser ran.
  function signal(kind, route, severity, meta) {
    if (!S.telemetry || !S.token) return;
    var body = { kind: kind, route: route || location.pathname, severity: severity || "warn" };
    if (meta) body.meta = meta;
    if (S.identifier && S.identifierHash) { body.identifier = S.identifier; body.identifier_hash = S.identifierHash; }
    post("/api/public/v1/channels/" + encodeURIComponent(S.token) + "/signals", body)["catch"](function () {});
  }
  function telemetry(cfg) {
    S.telemetry = true;
    var slowMs = (cfg && typeof cfg === "object" && cfg.slowMs) || 3000;
    window.addEventListener("load", function () {
      setTimeout(function () {
        try {
          var nav = performance.getEntriesByType("navigation")[0];
          var ms = nav ? Math.round(nav.duration) : 0;
          if (ms > slowMs) signal("slow_response", location.pathname, "warn", { ms: ms });
        } catch (e) {}
      }, 0);
    });
    window.addEventListener("error", function (e) {
      try {
        if (e && e.target && e.target !== window && (e.target.src || e.target.href)) {
          signal("http_error", location.pathname, "warn", { resource: String(e.target.src || e.target.href).slice(0, 300) });
        } else if (e && e.message) {
          signal("js_error", location.pathname, "warn", { message: String(e.message).slice(0, 200) });
        }
      } catch (err) {}
    }, true); // capture phase so resource-load failures are seen
  }

  window.type0 = {
    run: function (cfg) {
      S.base = (cfg.baseUrl || "").replace(/\/$/, "");
      S.token = cfg.channelToken || "";
      if (cfg.help === false) S.help = false;
      if (cfg.theme === "light" || cfg.theme === "dark") S.theme = cfg.theme;
      S.brand = brandFrom(cfg);
      if (cfg.telemetry) telemetry(cfg.telemetry);
      if (document.body) ui(); else window.addEventListener("DOMContentLoaded", ui);
      window.dispatchEvent(new Event("type0:ready"));
    },
    // Report a signal manually (e.g. a 404 your app's router caught). kind ∈ http_error |
    // slow_response | js_error | availability | custom.
    report: function (kind, route, severity, meta) { signal(kind, route, severity, meta); },
    setUser: function (identifier, attrs) {
      attrs = attrs || {};
      S.identifier = identifier;
      S.identifierHash = attrs.identifier_hash;
      post(churl(), {
        identifier: identifier, name: attrs.name, email: attrs.email, identifier_hash: attrs.identifier_hash,
      }).then(function (r) {
        S.source = r.source_id; S.streamTok = r.stream_token;
        return post(churl("/" + S.source + "/conversations"), {});
      }).then(function (c) {
        S.conv = c.id;
        openStream();
      })["catch"](function () {});
    },
  };
})();
