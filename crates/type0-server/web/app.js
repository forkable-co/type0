// type0 agent dashboard (thin slice): queue + conversation + reply over SSE.
(function () {
  var $ = function (id) { return document.getElementById(id); };
  var esc = function (s) { return String(s == null ? "" : s).replace(/[&<>]/g, function (c) { return { "&": "&amp;", "<": "&lt;", ">": "&gt;" }[c]; }); };
  var token = localStorage.getItem("type0_token") || "";
  var cur = null;        // current conversation id
  var es = null;         // EventSource
  var seen = {};         // message ids rendered
  var chans = {};        // channel token -> { label, product }

  // Product a conversation belongs to, resolved from its originating channel token.
  function productOf(channel) {
    var m = chans[channel];
    return (m && m.product) || channel || "—";
  }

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

  // ---- channel directory (products this desk serves) ----
  function loadChannels() {
    return api("GET", "/api/v1/channels").then(function (r) {
      if (!r.ok || !Array.isArray(r.data)) return;
      chans = {};
      var products = {};
      r.data.forEach(function (c) {
        chans[c.token] = { label: c.label, product: c.product };
        products[c.product] = 1;
      });
      var sel = $("f-product"), keep = sel.value;
      sel.innerHTML = '<option value="">all products</option>';
      Object.keys(products).sort().forEach(function (p) {
        var o = document.createElement("option");
        o.value = p; o.textContent = p;
        sel.appendChild(o);
      });
      sel.value = keep; // preserve selection across refreshes
    });
  }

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
    // Product filter is client-side: one product may span several channel taps, so we group by the
    // resolved product rather than a single channel token. (Move server-side when paging lands.)
    var pf = $("f-product").value;
    if (pf) rows = rows.filter(function (c) { return productOf(c.channel) === pf; });
    var ul = $("list"); ul.innerHTML = "";
    rows.forEach(function (c) {
      var li = document.createElement("li");
      if (c.id === cur) li.className = "sel";
      li.innerHTML =
        '<div class="row-top"><span>#' + c.id + " · " + esc((c.contact && (c.contact.name || c.contact.identifier)) || "contact") + "</span>" +
        '<span class="chip ' + c.priority + '">' + c.priority + "</span></div>" +
        '<div class="row-sub"><span class="chip product">' + esc(productOf(c.channel)) + '</span> ' +
        '<span class="chip ' + c.status + '">' + c.status + "</span> " + fmtTime(c.last_activity_at) + "</div>";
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
      ' <span class="chip product">' + esc(productOf(c.channel)) + '</span>' +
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
  $("savetok").onclick = function () { token = $("token").value.trim(); localStorage.setItem("type0_token", token); loadChannels().then(loadQueue); };
  $("token").value = token;
  $("refresh").onclick = loadQueue;
  $("f-product").onchange = loadQueue;
  $("f-status").onchange = loadQueue;
  $("f-priority").onchange = loadQueue;
  $("send").onclick = send;
  $("reply").addEventListener("keydown", function (e) { if (e.key === "Enter") send(); });
  Array.prototype.forEach.call(document.querySelectorAll(".statusbtns button"), function (b) {
    b.onclick = function () { b.dataset.status ? patch({ status: b.dataset.status }) : patch({ priority: b.dataset.priority }); };
  });
  loadChannels().then(loadQueue);
  setInterval(loadQueue, 5000);
})();
