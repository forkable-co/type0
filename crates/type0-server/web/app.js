// type0 agent dashboard: login → unified queue → conversation → reply/assign, live over SSE.
(function () {
  var $ = function (id) { return document.getElementById(id); };
  var esc = function (s) { return String(s == null ? "" : s).replace(/[&<>]/g, function (c) { return { "&": "&amp;", "<": "&lt;", ">": "&gt;" }[c]; }); };
  var token = localStorage.getItem("type0_token") || "";
  var me = null;         // the signed-in agent (null = service token / anonymous dev)
  var agents = {};       // agent id -> agent (for assignee names)
  var teams = {};        // team id -> team (for team names)
  var cur = null;        // current conversation id
  var es = null;         // EventSource
  var seen = {};         // message ids rendered
  var chans = {};        // channel token -> { label, product }

  // Product a conversation belongs to, resolved from its originating channel token.
  function productOf(channel) {
    var m = chans[channel];
    return (m && m.product) || channel || "—";
  }
  function nameOf(agentId) {
    if (agentId == null) return "";
    var a = agents[agentId];
    return a ? a.name : "#" + agentId;
  }
  function teamName(teamId) {
    if (teamId == null) return "";
    var t = teams[teamId];
    return t ? t.name : "#" + teamId;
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

  // ---- auth ----
  function setToken(t) {
    token = t || "";
    if (t) localStorage.setItem("type0_token", t); else localStorage.removeItem("type0_token");
  }
  function renderWhoami() {
    var signedIn = !!token;
    $("login").hidden = signedIn;
    $("signout").hidden = !signedIn;
    $("whoami").hidden = !signedIn;
    $("whoami").textContent = signedIn ? (me ? ("Signed in as " + me.name + (me.role === "admin" ? " · admin" : "")) : "service token") : "";
    $("assignme").disabled = !me;
  }
  function signin() {
    var email = $("email").value.trim(), password = $("password").value;
    if (!email || !password) return;
    api("POST", "/auth/login", { email: email, password: password }).then(function (r) {
      if (!r.ok) { $("conn").textContent = "sign-in failed"; return; }
      $("conn").textContent = "";
      setToken(r.data && r.data.token); me = r.data && r.data.agent;
      $("password").value = "";
      renderWhoami(); start();
    });
  }
  function signout() {
    api("POST", "/auth/logout").then(function () {
      setToken(null); me = null; agents = {}; renderWhoami();
      $("list").innerHTML = ""; $("messages").innerHTML = ""; $("composer").hidden = true;
    });
  }
  function loadMe() {
    if (!token) { me = null; return Promise.resolve(); }
    return api("GET", "/api/v1/me").then(function (r) { me = r.ok ? r.data : null; renderWhoami(); });
  }
  function loadAgents() {
    return api("GET", "/api/v1/agents").then(function (r) {
      agents = {};
      if (r.ok && Array.isArray(r.data)) r.data.forEach(function (a) { agents[a.id] = a; });
    });
  }
  function loadTeams() {
    return api("GET", "/api/v1/teams").then(function (r) {
      teams = {};
      var list = (r.ok && Array.isArray(r.data)) ? r.data : [];
      list.forEach(function (t) { teams[t.id] = t; });
      // Queue filter dropdown.
      var ft = $("f-team"), keepF = ft.value;
      ft.innerHTML = '<option value="">all teams</option>';
      // Composer routing selector.
      var ts = $("team-select"), keepT = ts.value;
      ts.innerHTML = '<option value="">no team</option>';
      list.forEach(function (t) {
        var o1 = document.createElement("option"); o1.value = t.id; o1.textContent = t.name; ft.appendChild(o1);
        var o2 = document.createElement("option"); o2.value = t.id; o2.textContent = t.name; ts.appendChild(o2);
      });
      ft.value = keepF; ts.value = keepT;
    });
  }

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
    var st = $("f-status").value, pr = $("f-priority").value, tm = $("f-team").value;
    if (st) q.push("status=" + st);
    if (pr) q.push("priority=" + pr);
    if (tm) q.push("team_id=" + tm);
    api("GET", "/api/v1/conversations" + (q.length ? "?" + q.join("&") : "")).then(function (r) {
      if (!r.ok) { $("conn").textContent = r.status === 401 ? "sign in to view the queue" : "error"; return; }
      if (!token || me || r.status === 200) $("conn").textContent = $("conn").textContent === "error" ? "" : $("conn").textContent;
      renderQueue(r.data || []);
    });
  }
  function renderQueue(rows) {
    // Product + assignee filters are client-side: a product may span several channel taps, and the
    // assignee filter ("mine"/"unassigned") can't be a single server param. (Move server-side with paging.)
    var pf = $("f-product").value, af = $("f-assignee").value;
    if (pf) rows = rows.filter(function (c) { return productOf(c.channel) === pf; });
    if (af === "mine" && me) rows = rows.filter(function (c) { return c.assignee_id === me.id; });
    else if (af === "unassigned") rows = rows.filter(function (c) { return c.assignee_id == null; });
    var ul = $("list"); ul.innerHTML = "";
    rows.forEach(function (c) {
      var li = document.createElement("li");
      if (c.id === cur) li.className = "sel";
      var who = c.assignee_id != null ? ' <span class="who">@' + esc(nameOf(c.assignee_id)) + "</span>" : "";
      var team = c.team_id != null ? ' <span class="chip team">' + esc(teamName(c.team_id)) + "</span>" : "";
      li.innerHTML =
        '<div class="row-top"><span>#' + c.id + " · " + esc((c.contact && (c.contact.name || c.contact.identifier)) || "contact") + "</span>" +
        '<span class="chip ' + c.priority + '">' + c.priority + "</span></div>" +
        '<div class="row-sub"><span class="chip product">' + esc(productOf(c.channel)) + '</span>' + team + ' ' +
        '<span class="chip ' + c.status + '">' + c.status + "</span>" + who + " " + fmtTime(c.last_activity_at) + "</div>";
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
    var who = c.assignee_id != null ? '<span class="who">@' + esc(nameOf(c.assignee_id)) + "</span>" : '<span class="muted">unassigned</span>';
    var team = c.team_id != null ? ' <span class="chip team">' + esc(teamName(c.team_id)) + "</span>" : "";
    $("thread-head").innerHTML =
      "<strong>#" + c.id + "</strong> " + esc((c.contact && (c.contact.name || c.contact.identifier)) || "") +
      ' <span class="chip product">' + esc(productOf(c.channel)) + '</span>' + team +
      ' <span class="chip ' + c.status + '">' + c.status + '</span> <span class="chip ' + c.priority + '">' + c.priority + "</span> " + who;
    $("team-select").value = c.team_id != null ? String(c.team_id) : "";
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
  $("signin").onclick = signin;
  $("signout").onclick = signout;
  $("password").addEventListener("keydown", function (e) { if (e.key === "Enter") signin(); });
  $("refresh").onclick = loadQueue;
  $("f-product").onchange = loadQueue;
  $("f-status").onchange = loadQueue;
  $("f-priority").onchange = loadQueue;
  $("f-assignee").onchange = loadQueue;
  $("f-team").onchange = loadQueue;
  $("team-select").onchange = function () {
    var v = $("team-select").value;
    patch({ team_id: v ? parseInt(v, 10) : null });
  };
  $("send").onclick = send;
  $("reply").addEventListener("keydown", function (e) { if (e.key === "Enter") send(); });
  $("assignme").onclick = function () { if (me) patch({ assignee_id: me.id }); };
  $("unassign").onclick = function () { patch({ assignee_id: null }); };
  Array.prototype.forEach.call(document.querySelectorAll(".statusbtns button"), function (b) {
    b.onclick = function () { b.dataset.status ? patch({ status: b.dataset.status }) : patch({ priority: b.dataset.priority }); };
  });

  // Load identity + directories, then the queue. Re-run after sign-in.
  function start() {
    loadMe().then(loadAgents).then(loadTeams).then(loadChannels).then(loadQueue);
  }
  renderWhoami();
  start();
  setInterval(loadQueue, 5000);
})();
