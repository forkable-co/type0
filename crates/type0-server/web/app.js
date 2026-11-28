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
    var csat = c.csat_score != null ? ' <span class="chip csat">★ ' + c.csat_score + "/5</span>" : "";
    $("thread-head").innerHTML =
      "<strong>#" + c.id + "</strong> " + esc((c.contact && (c.contact.name || c.contact.identifier)) || "") +
      ' <span class="chip product">' + esc(productOf(c.channel)) + '</span>' + team +
      ' <span class="chip ' + c.status + '">' + c.status + '</span> <span class="chip ' + c.priority + '">' + c.priority + "</span> " + who + csat;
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

  // ---- help center (KB admin) ----
  var kbCur = null; // id being edited, or null for a new article

  function showView(name) {
    ["queue", "overview", "kb", "channels", "problems", "audit"].forEach(function (v) {
      $("view-" + v).hidden = name !== v;
      $("nav-" + v).className = name === v ? "active" : "";
    });
    if (name === "kb") loadArticles();
    if (name === "channels") loadChannelsAdmin();
    if (name === "overview") loadOverview();
    if (name === "audit") loadAudit();
    if (name === "problems") loadProblems();
  }

  // ---- overview (desk metrics) ----
  function fmtDur(secs) {
    if (secs == null) return "—";
    secs = Math.round(secs);
    if (secs < 60) return secs + "s";
    var m = Math.round(secs / 60);
    if (m < 60) return m + "m";
    return Math.floor(m / 60) + "h " + (m % 60) + "m";
  }
  function tile(label, val) {
    return '<div class="tile"><div class="tv">' + esc(val) + '</div><div class="tl">' + esc(label) + "</div></div>";
  }
  function breakdown(title, rows) {
    var items = rows.map(function (r) {
      return '<div class="bd-row"><span>' + esc(r.label) + '</span><span class="bd-n">' + r.count + "</span></div>";
    }).join("");
    return '<div class="bd"><h3>' + esc(title) + "</h3>" + (items || '<div class="muted">none</div>') + "</div>";
  }
  function loadOverview() {
    api("GET", "/api/v1/metrics?days=" + $("ov-days").value).then(function (r) {
      if (!r.ok) { $("ov-tiles").innerHTML = '<div class="muted">' + (r.status === 401 ? "sign in" : "error") + "</div>"; $("ov-breakdowns").innerHTML = ""; return; }
      var m = r.data;
      var tiles =
        tile("Open", m.open) +
        tile("Created (" + m.window_days + "d)", m.created) +
        tile("Resolved (" + m.window_days + "d)", m.resolved) +
        tile("Avg first response", fmtDur(m.avg_first_response_secs)) +
        tile("Avg resolution", fmtDur(m.avg_resolution_secs)) +
        tile("Messages in / out", (m.messages_incoming || 0) + " / " + (m.messages_outgoing || 0));
      if (m.sla_response_breached != null) {
        tiles += tile("SLA response breached", m.sla_response_breached) +
          tile("SLA resolution breached", m.sla_resolution_breached);
      }
      if (m.csat_count) {
        var pct = Math.round((m.csat_satisfied / m.csat_count) * 100);
        tiles += tile("CSAT avg", (m.csat_avg != null ? m.csat_avg.toFixed(1) : "—") + " /5") +
          tile("CSAT satisfied", pct + "% (" + m.csat_count + ")");
      }
      $("ov-tiles").innerHTML = tiles;
      var byProduct = {};
      (m.by_channel || []).forEach(function (c) { var p = productOf(c.key); byProduct[p] = (byProduct[p] || 0) + c.count; });
      $("ov-breakdowns").innerHTML =
        breakdown("By status", (m.by_status || []).map(function (c) { return { label: c.key, count: c.count }; })) +
        breakdown("By priority", (m.by_priority || []).map(function (c) { return { label: c.key, count: c.count }; })) +
        breakdown("By product", Object.keys(byProduct).map(function (k) { return { label: k, count: byProduct[k] }; })) +
        breakdown("By team", (m.by_team || []).map(function (c) { return { label: c.id == null ? "— no team" : teamName(c.id), count: c.count }; })) +
        breakdown("Open per agent", (m.open_per_agent || []).map(function (c) { return { label: nameOf(c.id), count: c.count }; }));
    });
  }

  // ---- channels admin (runtime-managed widget taps) ----
  var chCur = null; // token being edited, or null for a new channel
  function loadChannelsAdmin() {
    api("GET", "/api/v1/channels").then(function (r) {
      var ul = $("ch-items"); ul.innerHTML = "";
      if (!r.ok) { ul.appendChild(Object.assign(document.createElement("li"), { textContent: r.status === 401 ? "sign in" : "error" })); return; }
      (r.data || []).forEach(function (c) {
        var li = document.createElement("li");
        if (c.token === chCur) li.className = "sel";
        li.innerHTML = '<div class="row-top"><span>' + esc(c.token) + '</span>' +
          '<span class="chip ' + (c.kind === "email" ? "team" : "product") + '">' + esc(c.kind || "web") + "</span></div>" +
          '<div class="row-sub">' + esc(c.product) + (c.label ? " · " + esc(c.label) : "") + (c.identity_required ? ' · <span class="who">identity</span>' : "") + "</div>";
        li.onclick = function () { openChannel(c); };
        ul.appendChild(li);
      });
    });
  }
  function fillChannel(c) {
    $("ch-empty").hidden = true; $("ch-form").hidden = false;
    var editing = !!(c && c.token);
    chCur = editing ? c.token : null;
    $("ch-token").value = c.token || "";
    $("ch-token").disabled = editing; // token is immutable
    $("ch-kind").value = c.kind || "web";
    $("ch-product").value = c.product || "";
    $("ch-label").value = c.label || "";
    $("ch-identity").checked = !!c.identity_required;
    $("ch-secret").value = "";
    $("ch-secret").placeholder = editing ? "hmac_secret (leave blank to keep)" : "hmac_secret (required if identity)";
    $("ch-delete").hidden = !editing;
    $("ch-status").textContent = "";
  }
  function openChannel(c) { fillChannel(c); loadChannelsAdmin(); }
  function newChannel() { fillChannel({}); loadChannelsAdmin(); $("ch-token").focus(); }
  function saveChannel() {
    var secret = $("ch-secret").value;
    var common = { product: $("ch-product").value.trim(), label: $("ch-label").value.trim(), identity_required: $("ch-identity").checked, kind: $("ch-kind").value };
    $("ch-status").textContent = "saving…";
    if (chCur) {
      var patch = Object.assign({}, common);
      if (secret) patch.hmac_secret = secret; // only change the secret when provided
      api("PATCH", "/api/v1/channels/" + encodeURIComponent(chCur), patch).then(function (r) {
        $("ch-status").textContent = r.ok ? "saved" : (r.data && r.data.error && r.data.error.message) || "error";
        if (r.ok) { fillChannel(r.data); loadChannelsAdmin(); }
      });
    } else {
      var token = $("ch-token").value.trim();
      if (!token) { $("ch-status").textContent = "token required"; return; }
      api("POST", "/api/v1/channels", Object.assign({ token: token, hmac_secret: secret }, common)).then(function (r) {
        if (r.ok) { fillChannel(r.data); loadChannelsAdmin(); $("ch-status").textContent = "created"; }
        else { $("ch-status").textContent = (r.data && r.data.error && r.data.error.message) || "error"; }
      });
    }
  }
  function deleteChannel() {
    if (!chCur) return;
    api("DELETE", "/api/v1/channels/" + encodeURIComponent(chCur)).then(function (r) {
      if (r.ok) { chCur = null; $("ch-form").hidden = true; $("ch-empty").hidden = false; loadChannelsAdmin(); }
      else { $("ch-status").textContent = r.status === 403 ? "admin only" : "error"; }
    });
  }
  function loadArticles() {
    var q = ($("kb-search").value || "").trim();
    api("GET", "/api/v1/articles?include_drafts=true&limit=200" + (q ? "&q=" + encodeURIComponent(q) : "")).then(function (r) {
      var ul = $("kb-items"); ul.innerHTML = "";
      if (!r.ok) { ul.appendChild(Object.assign(document.createElement("li"), { textContent: r.status === 401 ? "sign in" : "error" })); return; }
      (r.data || []).forEach(function (a) {
        var li = document.createElement("li");
        if (a.id === kbCur) li.className = "sel";
        var vis = a.visibility === "internal" ? ' <span class="chip csat">internal</span>' : "";
        li.innerHTML = '<div class="row-top"><span>' + esc(a.title) + '</span>' +
          '<span class="chip ' + (a.published ? "open" : "snoozed") + '">' + (a.published ? "live" : "draft") + "</span></div>" +
          '<div class="row-sub">' + esc(a.slug) + (a.category ? " · " + esc(a.category) : "") + vis + "</div>";
        li.onclick = function () { openArticle(a.id); };
        ul.appendChild(li);
      });
    });
  }
  var kbCurData = null; // the article currently open (for the Edit toggle)
  // Rendered, readable view — this is what you see when you pick an article. `body_html` is
  // sanitised server-side (same renderer as the public widget), so assigning it is safe.
  function showRead(a) {
    kbCurData = a;
    $("kb-empty").hidden = true; $("kb-form").hidden = true; $("kb-read").hidden = false;
    $("kb-read-title").textContent = a.title || "(untitled)";
    var bits = [];
    if (a.slug) bits.push(a.slug);
    if (a.category) bits.push(a.category);
    bits.push(a.visibility === "internal" ? "internal" : "public");
    bits.push(a.published ? "live" : "draft");
    $("kb-read-sub").textContent = bits.join(" · ");
    // How current the page is — bumped on every edit (and every kariz re-publish).
    var up = $("kb-read-updated");
    if (a.updated_at) {
      var d = new Date(a.updated_at);
      up.textContent = "Updated " + d.toLocaleString() + " (" + relTime(d) + ")";
      up.title = "Last edited " + d.toString();
      up.hidden = false;
    } else {
      up.hidden = true;
    }
    $("kb-read-body").innerHTML = a.body_html || "<p class='muted'>(empty)</p>";
  }
  // Compact "x ago" / "in x" relative time from a Date.
  function relTime(d) {
    var s = Math.round((Date.now() - d.getTime()) / 1000);
    var fut = s < 0; s = Math.abs(s);
    var u = [["year", 31536000], ["month", 2592000], ["day", 86400], ["hour", 3600], ["minute", 60]];
    for (var i = 0; i < u.length; i++) {
      var n = Math.floor(s / u[i][1]);
      if (n >= 1) { var t = n + " " + u[i][0] + (n > 1 ? "s" : ""); return fut ? "in " + t : t + " ago"; }
    }
    return "just now";
  }
  function fillForm(a) {
    $("kb-empty").hidden = true; $("kb-read").hidden = true; $("kb-form").hidden = false;
    $("kb-title").value = a.title || "";
    $("kb-slug").value = a.slug || "";
    $("kb-category").value = a.category || "";
    $("kb-visibility").value = a.visibility || "public";
    $("kb-published").checked = !!a.published;
    $("kb-body").value = a.body || "";
    $("kb-delete").hidden = !a.id;
    $("kb-status").textContent = "";
  }
  function openArticle(id) {
    kbCur = id;
    api("GET", "/api/v1/articles/" + id).then(function (r) { if (r.ok) { showRead(r.data); loadArticles(); } });
  }
  function newArticle() {
    kbCur = null;
    kbCurData = null;
    fillForm({});
    loadArticles();
    $("kb-title").focus();
  }
  function saveArticle() {
    var body = {
      title: $("kb-title").value.trim(),
      slug: $("kb-slug").value.trim(),
      category: $("kb-category").value.trim(),
      published: $("kb-published").checked,
      visibility: $("kb-visibility").value,
      body: $("kb-body").value,
    };
    if (!body.title) { $("kb-status").textContent = "title required"; return; }
    $("kb-status").textContent = "saving…";
    if (kbCur) {
      api("PATCH", "/api/v1/articles/" + kbCur, body).then(function (r) {
        $("kb-status").textContent = r.ok ? "saved" : (r.data && r.data.error && r.data.error.message) || "error";
        if (r.ok) { openArticle(kbCur); } // re-fetch for rendered HTML, back to read view
      });
    } else {
      api("POST", "/api/v1/articles", body).then(function (r) {
        if (r.ok) { kbCur = r.data.id; openArticle(r.data.id); loadArticles(); }
        else { $("kb-status").textContent = (r.data && r.data.error && r.data.error.message) || "error"; }
      });
    }
  }
  function deleteArticle() {
    if (!kbCur) return;
    api("DELETE", "/api/v1/articles/" + kbCur).then(function (r) {
      if (r.ok) { kbCur = null; kbCurData = null; $("kb-form").hidden = true; $("kb-read").hidden = true; $("kb-empty").hidden = false; loadArticles(); }
      else { $("kb-status").textContent = r.status === 403 ? "admin only" : "error"; }
    });
  }

  // ---- audit trail ----
  function loadAudit() {
    var body = $("audit-rows");
    body.innerHTML = '<tr><td colspan="5" class="muted" style="padding:10px">loading…</td></tr>';
    api("GET", "/api/v1/audit?limit=200").then(function (r) {
      if (!r.ok) {
        var msg = r.status === 403 ? "admin or service token required" : (r.status === 401 ? "sign in" : "error");
        body.innerHTML = '<tr><td colspan="5" class="muted" style="padding:10px">' + msg + "</td></tr>";
        return;
      }
      var rows = r.data || [];
      if (!rows.length) { body.innerHTML = '<tr><td colspan="5" class="muted" style="padding:10px">no audit entries yet</td></tr>'; return; }
      body.innerHTML = "";
      rows.forEach(function (e) {
        var tr = document.createElement("tr");
        var when = new Date(e.at).toLocaleString();
        var entity = esc(e.entity_type) + (e.entity_id ? " #" + esc(e.entity_id) : "");
        tr.innerHTML =
          '<td class="nowrap">' + esc(when) + "</td>" +
          '<td>' + esc(e.actor_label) + '<div class="muted" style="font-size:11px">' + esc(e.actor_kind) + (e.ip ? " · " + esc(e.ip) : "") + "</div></td>" +
          '<td><span class="chip ' + (/delete/.test(e.action) ? "urgent" : "open") + '">' + esc(e.action) + "</span></td>" +
          "<td>" + entity + "</td>" +
          '<td class="muted">' + esc(e.summary || "") + "</td>";
        body.appendChild(tr);
      });
    });
  }

  // ---- problems (proactive outreach) ----
  var probCur = null;
  function probAge(iso) { return relTime(new Date(iso)); }
  function loadProblems() {
    var ul = $("prob-items"); ul.innerHTML = "";
    api("GET", "/api/v1/problems?limit=200").then(function (r) {
      if (!r.ok) { ul.appendChild(Object.assign(document.createElement("li"), { textContent: r.status === 401 ? "sign in" : "error" })); return; }
      var rows = r.data || [];
      if (!rows.length) { ul.appendChild(Object.assign(document.createElement("li"), { className: "muted", textContent: "no open problems" })); return; }
      rows.forEach(function (p) {
        var li = document.createElement("li");
        if (p.id === probCur) li.className = "sel";
        var sevChip = p.severity === "critical" ? "urgent" : (p.severity === "warn" ? "high" : "snoozed");
        li.innerHTML = '<div class="row-top"><span>' + esc(p.title) + '</span>' +
          '<span class="chip ' + sevChip + '">' + esc(p.severity) + "</span></div>" +
          '<div class="row-sub">' + esc(p.route) + ' · ' + p.affected_count + ' affected · ' + p.occurrences + ' hits · ' + esc(probAge(p.last_seen)) + "</div>";
        li.onclick = function () { openProblem(p.id); };
        ul.appendChild(li);
      });
    });
  }
  function openProblem(id) {
    probCur = id;
    api("GET", "/api/v1/problems/" + id).then(function (r) {
      if (!r.ok) return;
      var p = r.data.problem, affected = r.data.affected || [], updates = r.data.updates || [];
      $("prob-empty").hidden = true; $("prob-view").hidden = false;
      $("prob-title").textContent = p.title;
      $("prob-sub").textContent = [p.route, p.severity, p.status, p.affected_count + " affected", p.occurrences + " occurrences"].join(" · ");
      $("prob-status").value = p.status;
      $("prob-public").checked = !!p.public;
      var up = $("prob-updates");
      up.innerHTML = updates.length ? ('<h3 style="font-size:13px;color:var(--muted);text-transform:uppercase;margin:1em 0 .3em">Status updates</h3>' + updates.map(function (u) {
        return '<div style="border-bottom:1px solid var(--line);padding:6px 0"><div class="muted" style="font-size:12px">' + esc(new Date(u.created_at).toLocaleString()) + (u.author ? " · " + esc(u.author) : "") + "</div>" + esc(u.body) + "</div>";
      }).join("")) : "";
      var pending = affected.filter(function (a) { return !a.outreach_conversation_id; }).length;
      $("prob-reach").textContent = pending ? ("Reach out to " + pending) : "All reached";
      $("prob-reach").disabled = pending === 0;
      $("prob-reach-status").textContent = "";
      var body = $("prob-affected"); body.innerHTML = "";
      if (!affected.length) { body.innerHTML = '<tr><td colspan="3" class="muted" style="padding:10px">No attributed contacts yet (signals arrived without a verified identity).</td></tr>'; }
      affected.forEach(function (a) {
        var tr = document.createElement("tr");
        var reached = a.outreach_conversation_id ? ('<span class="chip open">#' + a.outreach_conversation_id + "</span>") : '<span class="muted">—</span>';
        tr.innerHTML = "<td>" + esc(a.name || a.identifier || ("contact " + a.id)) + "</td><td class='muted'>" + esc(a.identifier || "") + "</td><td>" + reached + "</td>";
        body.appendChild(tr);
      });
      loadProblems();
    });
  }
  function reachOut() {
    if (!probCur) return;
    $("prob-reach-status").textContent = "opening conversations…";
    api("POST", "/api/v1/problems/" + probCur + "/reach-out", {}).then(function (r) {
      if (r.ok) { $("prob-reach-status").textContent = "opened " + r.data.opened + " conversation(s)"; openProblem(probCur); }
      else { $("prob-reach-status").textContent = r.status === 401 ? "sign in" : "error"; }
    });
  }

  // ---- wiring ----
  $("nav-queue").onclick = function () { showView("queue"); };
  $("nav-overview").onclick = function () { showView("overview"); };
  $("nav-kb").onclick = function () { showView("kb"); };
  $("nav-channels").onclick = function () { showView("channels"); };
  $("nav-audit").onclick = function () { showView("audit"); };
  $("audit-refresh").onclick = loadAudit;
  $("nav-problems").onclick = function () { showView("problems"); };
  $("prob-refresh").onclick = loadProblems;
  $("prob-reach").onclick = reachOut;
  $("prob-status").onchange = function () {
    if (!probCur) return;
    api("PATCH", "/api/v1/problems/" + probCur, { status: $("prob-status").value }).then(function (r) {
      if (r.ok) openProblem(probCur);
    });
  };
  $("prob-public").onchange = function () {
    if (!probCur) return;
    api("PATCH", "/api/v1/problems/" + probCur, { public: $("prob-public").checked }).then(function (r) {
      if (!r.ok) $("prob-public").checked = !$("prob-public").checked;
    });
  };
  $("prob-post-update").onclick = function () {
    if (!probCur) return;
    var body = $("prob-update").value.trim();
    if (!body) { $("prob-update-status").textContent = "write something first"; return; }
    $("prob-update-status").textContent = "posting…";
    api("POST", "/api/v1/problems/" + probCur + "/updates", { body: body, broadcast: $("prob-broadcast").checked }).then(function (r) {
      if (r.ok) { $("prob-update").value = ""; $("prob-update-status").textContent = "posted" + (r.data.broadcast_to ? (" · broadcast to " + r.data.broadcast_to) : ""); openProblem(probCur); }
      else { $("prob-update-status").textContent = r.status === 401 ? "sign in" : "error"; }
    });
  };
  $("ov-days").onchange = loadOverview;
  $("ch-new").onclick = newChannel;
  $("ch-save").onclick = saveChannel;
  $("ch-delete").onclick = deleteChannel;
  $("kb-new").onclick = newArticle;
  $("kb-edit").onclick = function () { if (kbCurData) fillForm(kbCurData); };
  $("kb-save").onclick = saveArticle;
  $("kb-delete").onclick = deleteArticle;
  (function () { var t; $("kb-search").oninput = function () { clearTimeout(t); t = setTimeout(loadArticles, 200); }; })();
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

  // Show a dismissable banner when search has silently degraded to keyword-only (embeddings
  // configured but the provider is down/misconfigured), so operators aren't left guessing.
  function loadStatus() {
    return api("GET", "/api/v1/status").then(function (r) {
      var s = r && r.ok && r.data && r.data.search;
      var banner = $("search-degraded");
      if (!s || !s.degraded) { if (banner) banner.remove(); return; }
      if (!banner) {
        banner = document.createElement("div");
        banner.id = "search-degraded";
        banner.style.cssText = "background:#fff3cd;color:#664d03;border-bottom:1px solid #ffe69c;padding:8px 14px;font-size:13px";
        var hdr = document.querySelector("header");
        hdr.parentNode.insertBefore(banner, hdr.nextSibling);
      }
      banner.textContent = "⚠ Search degraded: semantic search is configured but unavailable — results are keyword-only." + (s.note ? " (" + s.note + ")" : "");
    })["catch"](function () {});
  }

  // Load identity + directories, then the queue. Re-run after sign-in.
  function start() {
    loadMe().then(loadAgents).then(loadTeams).then(loadChannels).then(loadStatus).then(loadQueue);
  }
  renderWhoami();
  start();
  setInterval(loadQueue, 5000);
})();
