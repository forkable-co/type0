// type0 agent dashboard (thin slice): queue + conversation + reply over SSE.
(function () {
  var $ = function (id) { return document.getElementById(id); };
  var esc = function (s) { return String(s == null ? "" : s).replace(/[&<>]/g, function (c) { return { "&": "&amp;", "<": "&lt;", ">": "&gt;" }[c]; }); };
  var token = localStorage.getItem("type0_token") || "";
  var cur = null;        // current conversation id
  var es = null;         // EventSource
  var seen = {};         // message ids rendered

  function headers(json) {
    var h = {};
    if (json) h["content-type"] = "application/json";
    if (token) h["authorization"] = "Bearer " + token;
    return h;
  }
  function api(method, path, body) {
    return fetch(path, { method: method, headers: headers(!!body), body: body ? JSON.stringify(body) : undefined })
      .then(function (r) { return r.json().catch(function () { return null; }).then(function (d) { return { ok: r.ok, status: r.status, data: d }; }); });
  }
  var fmtTime = function (s) { try { return new Date(s).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }); } catch (e) { return ""; } };

  // ---- queue ----
  function loadQueue() {
    var q = [];
    var st = $("f-status").value, pr = $("f-priority").value;
    if (st) q.push("status=" + st);
    if (pr) q.push("priority=" + pr);
    api("GET", "/api/v1/conversations" + (q.length ? "?" + q.join("&") : "")).then(function (r) {
      if (!r.ok) { $("conn").textContent = r.status === 401 ? "auth required" : "error"; return; }
      $("conn").textContent = "";
      renderQueue(r.data || []);
    });
  }
  function renderQueue(rows) {
    var ul = $("list"); ul.innerHTML = "";
    rows.forEach(function (c) {
      var li = document.createElement("li");
      if (c.id === cur) li.className = "sel";
      li.innerHTML =
        '<div class="row-top"><span>#' + c.id + " · " + esc((c.contact && (c.contact.name || c.contact.identifier)) || "contact") + "</span>" +
        '<span class="chip ' + c.priority + '">' + c.priority + "</span></div>" +
        '<div class="row-sub"><span class="chip ' + c.status + '">' + c.status + "</span> " + fmtTime(c.last_activity_at) + "</div>";
      li.onclick = function () { openConversation(c.id); };
      ul.appendChild(li);
    });
  }

  // ---- conversation ----
  function renderMsg(m) {
    if (seen[m.id]) return; seen[m.id] = 1;
    var div = document.createElement("div");
    div.className = "msg " + m.type;
    div.textContent = m.content;
    $("messages").appendChild(div);
    $("messages").scrollTop = $("messages").scrollHeight;
  }
  function setHead(c) {
    $("thread-head").innerHTML =
      "<strong>#" + c.id + "</strong> " + esc((c.contact && (c.contact.name || c.contact.identifier)) || "") +
      ' <span class="chip ' + c.status + '">' + c.status + '</span> <span class="chip ' + c.priority + '">' + c.priority + "</span>";
  }
  function openConversation(id) {
    cur = id; seen = {};
    $("messages").innerHTML = ""; $("composer").hidden = false;
    api("GET", "/api/v1/conversations/" + id).then(function (r) { if (r.ok) setHead(r.data); });
    api("GET", "/api/v1/conversations/" + id + "/messages").then(function (r) { (r.data || []).forEach(renderMsg); });
    openStream(id);
    loadQueue();
  }
  function openStream(id) {
    if (es) es.close();
    var url = "/api/v1/conversations/" + id + "/stream" + (token ? "?token=" + encodeURIComponent(token) : "");
    es = new EventSource(url);
    es.onopen = function () { $("conn").textContent = "live"; };
    es.onerror = function () { $("conn").textContent = "reconnecting…"; };
    es.addEventListener("message.created", function (ev) { if (cur === id) { try { renderMsg(JSON.parse(ev.data)); } catch (e) {} } });
    es.addEventListener("conversation.updated", function (ev) { try { var c = JSON.parse(ev.data); if (cur === c.id) setHead(c); } catch (e) {} loadQueue(); });
  }
  function send() {
    var v = ($("reply").value || "").trim();
    if (!v || !cur) return;
    $("reply").value = "";
    api("POST", "/api/v1/conversations/" + cur + "/messages", { content: v, type: "outgoing" });
  }
  function patch(body) { if (cur) api("PATCH", "/api/v1/conversations/" + cur, body).then(function (r) { if (r.ok) { setHead(r.data); loadQueue(); } }); }

  // ---- wiring ----
  $("savetok").onclick = function () { token = $("token").value.trim(); localStorage.setItem("type0_token", token); loadQueue(); };
  $("token").value = token;
  $("refresh").onclick = loadQueue;
  $("f-status").onchange = loadQueue;
  $("f-priority").onchange = loadQueue;
  $("send").onclick = send;
  $("reply").addEventListener("keydown", function (e) { if (e.key === "Enter") send(); });
  Array.prototype.forEach.call(document.querySelectorAll(".statusbtns button"), function (b) {
    b.onclick = function () { b.dataset.status ? patch({ status: b.dataset.status }) : patch({ priority: b.dataset.priority }); };
  });
  loadQueue();
  setInterval(loadQueue, 5000);
})();
