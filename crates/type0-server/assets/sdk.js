// type0 widget SDK (contract §4). Framework-free. Served at /widget/v1/sdk.js.
// Host usage:
//   window.type0.run({ channelToken: "...", baseUrl: "https://help.example.org" });
//   window.type0.setUser("user-id", { name, email, identifier_hash });   // identity_hash from host
(function () {
  var S = { base: "", token: "", source: null, streamTok: null, conv: null, seen: {}, es: null };

  function api(path, body) {
    return fetch(S.base + path, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body || {}),
    }).then(function (r) { return r.ok ? r.json() : Promise.reject(r.status); });
  }

  function el(tag, css, text) {
    var e = document.createElement(tag);
    if (css) e.style.cssText = css;
    if (text != null) e.textContent = text;
    return e;
  }

  var panel, list, input;
  function ui() {
    var btn = el("button", "position:fixed;right:20px;bottom:20px;width:56px;height:56px;border-radius:50%;border:0;background:#1f6feb;color:#fff;font-size:24px;cursor:pointer;z-index:2147483000", "💬");
    panel = el("div", "position:fixed;right:20px;bottom:88px;width:340px;height:460px;background:#fff;border:1px solid #d0d7de;border-radius:12px;box-shadow:0 8px 32px rgba(0,0,0,.18);display:none;flex-direction:column;overflow:hidden;z-index:2147483000;font:14px system-ui");
    var head = el("div", "background:#1f6feb;color:#fff;padding:12px 14px;font-weight:600", "Support");
    list = el("div", "flex:1;overflow-y:auto;padding:12px;display:flex;flex-direction:column;gap:8px");
    var bar = el("div", "display:flex;border-top:1px solid #eee");
    input = el("input", "flex:1;border:0;padding:12px;outline:none");
    input.placeholder = "Type a message…";
    var send = el("button", "border:0;background:#1f6feb;color:#fff;padding:0 16px;cursor:pointer", "Send");
    bar.appendChild(input); bar.appendChild(send);
    panel.appendChild(head); panel.appendChild(list); panel.appendChild(bar);
    document.body.appendChild(btn); document.body.appendChild(panel);
    btn.onclick = function () { panel.style.display = panel.style.display === "none" ? "flex" : "none"; };
    send.onclick = sendMsg;
    input.onkeydown = function (e) { if (e.key === "Enter") sendMsg(); };
  }

  function render(m) {
    if (S.seen[m.id]) return; S.seen[m.id] = 1;      // dedupe by id (SSE may replay)
    var mine = m.type === "incoming";
    var row = el("div", "max-width:80%;padding:8px 10px;border-radius:10px;" +
      (mine ? "align-self:flex-end;background:#1f6feb;color:#fff" : "align-self:flex-start;background:#f1f3f5;color:#111"), m.content);
    list.appendChild(row); list.scrollTop = list.scrollHeight;
  }

  function openStream() {
    var url = S.base + "/api/public/v1/channels/" + encodeURIComponent(S.token) +
      "/contacts/" + S.source + "/conversations/" + S.conv + "/stream?stream_token=" + encodeURIComponent(S.streamTok);
    S.es = new EventSource(url);                        // auto-reconnect + Last-Event-ID resume
    S.es.addEventListener("message.created", function (ev) {
      try { render(JSON.parse(ev.data)); } catch (e) {}
    });
  }

  function sendMsg() {
    var text = (input.value || "").trim();
    if (!text || !S.conv) return;
    input.value = "";
    api("/api/public/v1/channels/" + encodeURIComponent(S.token) + "/contacts/" + S.source +
      "/conversations/" + S.conv + "/messages", { content: text })["catch"](function () {});
  }

  window.type0 = {
    run: function (cfg) {
      S.base = (cfg.baseUrl || "").replace(/\/$/, "");
      S.token = cfg.channelToken || "";
      if (document.body) ui(); else window.addEventListener("DOMContentLoaded", ui);
      window.dispatchEvent(new Event("type0:ready"));
    },
    setUser: function (identifier, attrs) {
      attrs = attrs || {};
      api("/api/public/v1/channels/" + encodeURIComponent(S.token) + "/contacts", {
        identifier: identifier, name: attrs.name, email: attrs.email, identifier_hash: attrs.identifier_hash,
      }).then(function (r) {
        S.source = r.source_id; S.streamTok = r.stream_token;
        return api("/api/public/v1/channels/" + encodeURIComponent(S.token) + "/contacts/" + S.source + "/conversations", {});
      }).then(function (c) {
        S.conv = c.id;
        openStream();
      })["catch"](function () {});
    },
  };
})();
