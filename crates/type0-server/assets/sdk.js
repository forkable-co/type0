// type0 widget SDK (contract §4). Framework-free. Served at /widget/v1/sdk.js.
// Help-first: opens to a searchable help center (self-serve deflection); chat is the fallback.
// Host usage:
//   window.type0.run({ channelToken: "...", baseUrl: "https://help.example.org" });
//   window.type0.setUser("user-id", { name, email, identifier_hash });   // identity_hash from host
//   // options: run({ ..., help: false })  → open straight to chat
//   // telemetry: run({ ..., telemetry: true | { slowMs: 3000 } })  → report slow loads, JS errors and
//   //   failed resource loads (404s) to type0 as signals (proactive outreach). Attributed when setUser ran.
//   window.type0.report("http_error", "/billing", "critical", { status: 404 });  // manual signal
(function () {
  var S = { base: "", token: "", source: null, streamTok: null, conv: null, seen: {}, es: null, help: true };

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

  function el(tag, css, text) {
    var e = document.createElement(tag);
    if (css) e.style.cssText = css;
    if (text != null) e.textContent = text;
    return e;
  }

  var panel, headTitle, backBtn, helpView, results, search, chatView, list, input;

  function ui() {
    var btn = el("button", "position:fixed;right:20px;bottom:20px;width:56px;height:56px;border-radius:50%;border:0;background:#1f6feb;color:#fff;font-size:24px;cursor:pointer;z-index:2147483000", "💬");
    panel = el("div", "position:fixed;right:20px;bottom:88px;width:360px;height:520px;background:#fff;border:1px solid #d0d7de;border-radius:12px;box-shadow:0 8px 32px rgba(0,0,0,.18);display:none;flex-direction:column;overflow:hidden;z-index:2147483000;font:14px system-ui;color:#111");

    var head = el("div", "background:#1f6feb;color:#fff;padding:12px 14px;font-weight:600;display:flex;align-items:center;gap:8px");
    backBtn = el("span", "cursor:pointer;display:none", "‹ Back");
    headTitle = el("span", "flex:1", "Help");
    head.appendChild(backBtn); head.appendChild(headTitle);

    // ----- help view -----
    helpView = el("div", "flex:1;display:flex;flex-direction:column;min-height:0");
    var sbox = el("div", "padding:12px;border-bottom:1px solid #eee");
    search = el("input", "width:100%;box-sizing:border-box;border:1px solid #d0d7de;border-radius:8px;padding:9px 11px;outline:none");
    search.placeholder = "Search for help…";
    sbox.appendChild(search);
    results = el("div", "flex:1;overflow-y:auto;padding:8px 12px");
    var chatCta = el("button", "margin:10px 12px;border:0;background:#1f6feb;color:#fff;border-radius:8px;padding:10px;cursor:pointer;font:inherit", "Still need help? Chat with us");
    helpView.appendChild(sbox); helpView.appendChild(results); helpView.appendChild(chatCta);

    // ----- chat view -----
    chatView = el("div", "flex:1;display:none;flex-direction:column;min-height:0");
    list = el("div", "flex:1;overflow-y:auto;padding:12px;display:flex;flex-direction:column;gap:8px");
    var bar = el("div", "display:flex;border-top:1px solid #eee");
    input = el("input", "flex:1;border:0;padding:12px;outline:none;font:inherit");
    input.placeholder = "Type a message…";
    var send = el("button", "border:0;background:#1f6feb;color:#fff;padding:0 16px;cursor:pointer;font:inherit", "Send");
    bar.appendChild(input); bar.appendChild(send);
    chatView.appendChild(list); chatView.appendChild(bar);

    panel.appendChild(head); panel.appendChild(helpView); panel.appendChild(chatView);
    document.body.appendChild(btn); document.body.appendChild(panel);

    btn.onclick = function () {
      var open = panel.style.display === "none";
      panel.style.display = open ? "flex" : "none";
      if (open) { S.help ? showHelp() : startChat(); }
    };
    backBtn.onclick = showHelp;
    chatCta.onclick = startChat;
    send.onclick = sendMsg;
    input.onkeydown = function (e) { if (e.key === "Enter") sendMsg(); };
    var t;
    search.oninput = function () { clearTimeout(t); t = setTimeout(function () { searchHelp(search.value); }, 200); };
  }

  // ----- help -----
  function showHelp() {
    chatView.style.display = "none";
    helpView.style.display = "flex";
    backBtn.style.display = "none";
    headTitle.textContent = "Help";
    searchHelp(search.value);
  }
  function searchHelp(q) {
    get("/api/public/v1/help/articles?limit=20" + (q ? "&q=" + encodeURIComponent(q) : "")).then(function (rows) {
      results.innerHTML = "";
      if (!rows || !rows.length) {
        results.appendChild(el("div", "color:#656d76;padding:8px", q ? "No articles match your search." : "No help articles yet."));
        return;
      }
      rows.forEach(function (a) {
        var item = el("div", "padding:10px;border:1px solid #eee;border-radius:8px;margin-bottom:8px;cursor:pointer");
        item.appendChild(el("div", "font-weight:600", a.title));
        if (a.category) item.appendChild(el("div", "color:#656d76;font-size:12px;margin-top:2px", a.category));
        item.onclick = function () { openArticle(a.slug); };
        results.appendChild(item);
      });
    })["catch"](function () {
      results.innerHTML = "";
      results.appendChild(el("div", "color:#656d76;padding:8px", "Couldn't load help right now."));
    });
  }
  function openArticle(slug) {
    get("/api/public/v1/help/articles/" + encodeURIComponent(slug)).then(function (a) {
      helpView.style.display = "flex";
      chatView.style.display = "none";
      backBtn.style.display = "inline";
      headTitle.textContent = a.title;
      results.innerHTML = "";
      search.parentNode.style.display = "none";
      var body = el("div", "line-height:1.5;padding:4px 2px");
      if (a.body_html) {
        body.innerHTML = a.body_html;        // sanitised server-side (no raw HTML, safe URLs only)
        var imgs = body.querySelectorAll("img"); // keep rendered diagrams within the widget
        for (var i = 0; i < imgs.length; i++) { imgs[i].style.maxWidth = "100%"; imgs[i].style.height = "auto"; }
      } else {
        body.style.whiteSpace = "pre-wrap";
        body.textContent = a.body || "";
      }
      results.appendChild(body);
    })["catch"](function () {});
  }

  // ----- chat -----
  function render(m) {
    if (S.seen[m.id]) return; S.seen[m.id] = 1;          // dedupe by id (SSE may replay)
    if (m.type === "activity") return;                   // system notes aren't shown to end-users
    var mine = m.type === "incoming";
    var row = el("div", "max-width:80%;padding:8px 10px;border-radius:10px;" +
      (mine ? "align-self:flex-end;background:#1f6feb;color:#fff" : "align-self:flex-start;background:#f1f3f5;color:#111"), m.content);
    list.appendChild(row); list.scrollTop = list.scrollHeight;
  }
  // Bot-suggested help articles, shown as clickable chips inside the chat (deflection mid-chat).
  function renderSuggestions(articles) {
    if (!articles || !articles.length) return;
    var wrap = el("div", "align-self:flex-start;max-width:85%;display:flex;flex-direction:column;gap:6px");
    wrap.appendChild(el("div", "color:#656d76;font-size:12px", "Articles that might help:"));
    articles.forEach(function (a) {
      var chip = el("button", "text-align:left;border:1px solid #d0d7de;background:#f6f8fa;color:#111;border-radius:8px;padding:8px 10px;cursor:pointer;font:inherit", a.title);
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
    var wrap = el("div", "align-self:flex-start;max-width:85%;display:flex;flex-direction:column;gap:6px");
    wrap.appendChild(el("div", "color:#656d76;font-size:12px", "How did we do?"));
    var stars = el("div", "display:flex;gap:4px");
    for (var i = 1; i <= 5; i++) {
      (function (score) {
        var b = el("button", "border:0;background:transparent;cursor:pointer;font-size:22px;line-height:1;padding:0", "☆");
        b.onmouseover = function () { paintStars(stars, score); };
        b.onclick = function () {
          post(churl("/" + S.source + "/conversations/" + S.conv + "/csat"), { score: score })["catch"](function () {});
          wrap.innerHTML = ""; wrap.appendChild(el("div", "color:#656d76;font-size:12px", "Thanks for your feedback!"));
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
      b.textContent = idx < upto ? "★" : "☆";
      b.style.color = idx < upto ? "#e3b341" : "#8b949e";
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
    search.parentNode.style.display = "";
    ensureChat().then(function () {
      helpView.style.display = "none";
      chatView.style.display = "flex";
      backBtn.style.display = "inline";
      headTitle.textContent = "Chat";
    })["catch"](function () {
      results.innerHTML = "";
      results.appendChild(el("div", "color:#656d76;padding:8px", "Please sign in on this site to start a chat."));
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
