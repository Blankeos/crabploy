// Crabploy dashboard prototype: vanilla JS, hash routes, fake data. No build step.
(() => {
  const D = window.DATA, I = window.ICONS;
  const $ = (s, el = document) => el.querySelector(s);
  const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
  const ic = (n, cls = "") => `<span class="ic ${cls}" aria-hidden="true"><svg viewBox="0 0 24 24">${I[n] || ""}</svg></span>`;
  const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;

  // ---------- prototype state ----------
  const state = {
    role: localStorage.getItem("proto.role") || "Owner",
    theme: localStorage.getItem("proto.theme") || (matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light"),
    signedIn: localStorage.getItem("proto.in") !== "0",
    filter: "all", q: "", envTab: "production", revealed: new Set(), follow: true, logQ: "", svc: "web",
  };
  const can = {
    destroy: () => state.role !== "Developer",
    envValues: () => state.role !== "Developer",
    envEdit: () => state.role !== "Developer",
    people: () => state.role !== "Developer",
    backups: () => state.role === "Owner",
    update: () => state.role === "Owner",
  };
  const applyTheme = () => { document.documentElement.dataset.theme = state.theme; };
  applyTheme();

  const toast = (msg, icon = "check") => {
    document.querySelectorAll(".toast").forEach((t) => t.remove());
    const t = document.createElement("div");
    t.className = "toast"; t.setAttribute("role", "status");
    t.innerHTML = `${ic(icon, "sm")}<span>${esc(msg)}</span>`;
    document.body.appendChild(t); setTimeout(() => t.remove(), 2600);
  };

  // ---------- sheet (confirm pattern) ----------
  const sheet = $("#sheet");
  function openSheet({ title, body, confirm, danger, typeToConfirm, onConfirm, fields }) {
    sheet.innerHTML = `<div class="grab" aria-hidden="true"></div><form method="dialog" class="body">
      <h2 id="sheet-title">${esc(title)}</h2><p>${body}</p>
      ${fields || ""}
      ${typeToConfirm ? `<div class="field"><label for="ttc">Type <b class="mono">${esc(typeToConfirm)}</b> to confirm</label><input id="ttc" autocomplete="off" autocapitalize="off" spellcheck="false"></div>` : ""}
      <div class="btns"><button class="btn ${danger ? "danger solid" : "primary"}" value="ok" id="sheet-ok" ${typeToConfirm ? "disabled" : ""}>${esc(confirm)}</button>
      <button class="btn ghost" value="cancel">Cancel</button></div></form>`;
    sheet.setAttribute("aria-labelledby", "sheet-title");
    if (typeToConfirm) $("#ttc", sheet).addEventListener("input", (e) => { $("#sheet-ok", sheet).disabled = e.target.value !== typeToConfirm; });
    sheet.onclose = () => { if (sheet.returnValue === "ok" && onConfirm) onConfirm(sheet); };
    sheet.showModal();
  }
  sheet.addEventListener("click", (e) => { if (e.target === sheet) sheet.close("cancel"); });

  // ---------- small pieces ----------
  const stateDot = (s) => `<span class="dot ${s === "building" ? "warn pulse" : s}" aria-hidden="true"></span>`;
  const chip = (s, label) => `<span class="chip ${s === "building" ? "warn" : s}">${esc(label)}</span>`;
  function spark(values, label) {
    const w = 72, h = 22, max = Math.max(...values, 1), step = w / (values.length - 1);
    const pts = values.map((v, i) => [i * step, h - 2 - (v / max) * (h - 4)]);
    const d = pts.map((p, i) => `${i ? "L" : "M"}${p[0].toFixed(1)},${p[1].toFixed(1)}`).join("");
    return `<svg class="spark" viewBox="0 0 ${w} ${h}" role="img" aria-label="${esc(label)}"><path class="area" d="${d}L${w},${h}L0,${h}Z"/><path class="line" d="${d}"/></svg>`;
  }
  const appByName = (n) => D.apps.find((a) => a.name === n);
  const failing = () => D.apps.filter((a) => a.state === "bad" || a.state === "warn");

  // ---------- layout ----------
  const NAV = [["apps", "Apps", "layers"], ["activity", "Activity", "activity"], ["people", "People", "users"], ["server", "Server", "server"]];
  function shell(section, top, content) {
    const nf = failing().length;
    const navLinks = (cls) => NAV.map(([k, label, icon]) => `<a class="${cls}" href="#/${k}" ${section === k ? 'aria-current="page"' : ""}>${ic(icon)}<span>${label}</span>${k === "apps" && nf && cls !== "nav" ? `<span class="badge-n" aria-label="${nf} need attention">${nf}</span>` : ""}${k === "apps" && nf && cls === "nav" ? `<span style="margin-left:auto" class="chip bad">${nf}</span>` : ""}</a>`).join("");
    return `<div class="shell">
      <nav class="sidebar" aria-label="Main">
        <div class="brandrow"><img class="brandmark" src="${markSrc()}" alt=""><span class="wordmark">crabploy</span></div>
        ${navLinks("nav")}
        <div class="grow"></div>
        <div class="me">${ic("server", "sm")}<span class="mono" style="overflow:hidden;text-overflow:ellipsis">${esc(D.server.host)}</span></div>
        <div class="me" style="border-top:0">${ic("shield", "sm")}<span>carlo · ${esc(state.role)}</span><span style="flex:1"></span><button class="iconbtn" data-action="signout" aria-label="Sign out">${ic("log-out", "sm")}</button></div>
      </nav>
      <div>
        <header class="topbar">${top}</header>
        <main id="main" tabindex="-1">${content}</main>
      </div>
      <nav class="bottomnav" aria-label="Main">${navLinks("tab")}</nav>
    </div>`;
  }
  const markSrc = () => (state.theme === "dark" ? "img/crabploy-mark-red-dark.svg" : "img/crabploy-mark-red.svg");
  const topMain = (title) => `<img class="brandmark brand-sm" src="${markSrc()}" alt="Crabploy"><h1>${esc(title)}</h1><span class="spacer"></span><span class="server-pill"><span class="dot ok" aria-hidden="true"></span>${esc(D.server.host)}</span>`;
  const topBack = (title, href, extra = "") => `<a class="iconbtn back" href="${href}" aria-label="Back">${ic("chevron-left", "lg")}</a><h1>${esc(title)}</h1><span class="spacer"></span>${extra}`;

  // ---------- screens ----------
  function login() {
    return `<div class="login"><div class="card">
      <img class="mark" src="${markSrc()}" alt="Crabploy">
      <h1>Sign in</h1><div class="host">${esc(D.server.host)}</div>
      <form data-form="login" style="margin-top:20px">
        <div class="field"><label for="u">Username</label><input id="u" autocomplete="username" autocapitalize="off" value="carlo"></div>
        <div class="field"><label for="p">Password</label><input id="p" type="password" autocomplete="current-password" value="correct horse battery"></div>
        <button class="btn primary" style="width:100%;margin-top:6px">Sign in</button>
      </form>
      <div class="or">or</div>
      <button class="btn" style="width:100%" disabled aria-describedby="g-planned">${ic("globe")}Continue with Google</button>
      <p id="g-planned" style="text-align:center;margin-top:10px" class="dim"><span class="chip warn">Planned</span> passwordless sign-in, ADR 0032</p>
      <p class="dim" style="text-align:center;font-size:12.5px;margin-top:22px">Same account as <span class="mono">crabploy login</span></p>
    </div></div>`;
  }

  function apps() {
    const f = state.filter, q = state.q.toLowerCase();
    const rows = D.apps.filter((a) => (f === "all" || (f === "attention" ? ["bad", "warn"].includes(a.state) : f === "running" ? a.state === "ok" : f === "building" ? a.state === "building" : a.state === "off")) && (!q || a.name.includes(q) || (a.url || "").includes(q)));
    const bad = failing();
    const banner = bad.length && f === "all" && !q ? `<div class="banner bad" role="alert">${ic("triangle-alert")}<div><div class="b-title">${bad.length} app${bad.length > 1 ? "s" : ""} need${bad.length > 1 ? "" : "s"} you</div>
      <div class="b-body">${bad.map((a) => `<b>${esc(a.name)}</b>: ${esc(a.label.toLowerCase())}`).join(" · ")}</div></div></div>` : "";
    const counts = { all: D.apps.length, attention: bad.length, running: D.apps.filter((a) => a.state === "ok").length, building: D.apps.filter((a) => a.state === "building").length, stopped: D.apps.filter((a) => a.state === "off").length };
    const filters = [["all", "All"], ["attention", "Needs you"], ["running", "Running"], ["building", "Building"], ["stopped", "Stopped"]].map(([k, l]) => `<button class="filter" data-filter="${k}" aria-pressed="${f === k}">${l} <span class="dim">${counts[k]}</span></button>`).join("");
    const list = rows.map((a) => `<li><a class="rowlink row" href="#/apps/${a.name}">
        ${stateDot(a.state)}
        <div class="grow"><div class="title">${esc(a.name)} ${a.protected ? ic("lock", "sm") : ""} ${a.game ? ic("gamepad-2", "sm") : ""}</div>
          <div class="sub">${a.url ? esc(a.url) : `<span class="mono">${esc(a.ports.join(" · "))}</span>`}</div>
          <div class="sub dim">${a.state === "bad" || a.state === "warn" || a.state === "building" ? `<span style="color:var(--${a.state === "building" ? "warn" : a.state})">${esc(a.label)}</span> · ${esc(a.since)}` : `<span class="commit">${esc(a.commit)}</span> by ${esc(a.by)} ${esc(a.deployed)}`}${a.previews ? ` · ${a.previews} previews` : ""}</div></div>
        <div style="text-align:right">${spark(a.cpu, `${a.name} CPU, last hour`)}<div class="dim mono" style="font-size:11px;margin-top:2px">${a.ramMb ? (a.ramMb >= 1000 ? (a.ramMb / 1000).toFixed(1) + " GB" : a.ramMb + " MB") : "–"}</div></div>
      </a></li>`).join("");
    return shell("apps", topMain("Apps"), `<div class="page-pad">${banner}
      <label class="search">${ic("search")}<span class="sr-only">Search apps</span><input type="search" placeholder="Search apps and domains" value="${esc(state.q)}" data-input="q"></label>
      <div class="filters" role="group" aria-label="Filter by state">${filters}</div>
      <ul class="list" style="margin-top:8px">${list || `<li class="empty">No apps match.</li>`}</ul></div>`);
  }

  function appTabs(a, cur) {
    const t = [["", "Overview"], ["logs", "Logs"], ["env", "Env"], ["previews", `Previews${(D.previews[a.name] || []).length ? " " + D.previews[a.name].length : ""}`]];
    return `<nav class="tabs" aria-label="${esc(a.name)} sections">${t.map(([k, l]) => `<a href="#/apps/${a.name}${k ? "/" + k : ""}" ${cur === k ? 'aria-current="page"' : ""}>${l}</a>`).join("")}</nav>`;
  }
  function appHead(a) {
    return `<div class="hero-app"><h2 class="name">${stateDot(a.state)}${esc(a.name)} ${chip(a.state, a.label)}</h2>
      ${a.url ? `<a class="url" href="#" data-action="open-url">${ic("globe", "sm")}${esc(a.url)}${ic("external-link", "sm")}</a>` : `<div class="url mono">${ic("radio", "sm")}${esc(a.ports.join(" · "))}</div>`}</div>`;
  }

  function appDetail(name) {
    const a = appByName(name); if (!a) return notFound();
    const banner = a.state === "bad" ? `<div class="banner bad" role="alert">${ic("triangle-alert")}<div><div class="b-title">${esc(a.name)} is down</div><div class="b-body">${esc(a.reason)} ${esc(a.since)}.</div>
        <div class="b-actions"><a class="btn small" href="#/apps/${a.name}/logs">${ic("terminal", "sm")}See logs</a><button class="btn small" data-action="rollback" data-app="${a.name}" data-to="previous">${ic("rotate-ccw", "sm")}Roll back</button></div></div></div>`
      : a.state === "warn" ? `<div class="banner warn" role="status">${ic("triangle-alert")}<div><div class="b-title">Last deploy refused</div><div class="b-body">${esc(a.reason)}</div>
        <div class="b-actions"><a class="btn small" href="#/apps/${a.name}/logs">${ic("terminal", "sm")}Why it failed</a></div></div></div>`
      : a.state === "building" ? `<div class="banner info" role="status">${ic("box")}<div><div class="b-title">Building ${esc(a.commit)}</div><div class="b-body">${esc(a.reason)}. The current version keeps serving until the new one is healthy.</div></div></div>` : "";
    const hist = (D.deploys[a.name] || [
      { id: "d_live", commit: a.commit, msg: a.msg, by: a.by, via: a.by.includes("actions") ? "CI" : "CLI", when: a.deployed, took: "40s", status: "live" },
      { id: "d_prev", commit: "older", msg: "previous version", by: a.by, via: "CLI", when: "earlier", took: "38s", status: "previous" },
    ]).map((d) => `<li class="row" style="align-items:flex-start">
        <div class="rail">${d.status === "live" ? `<span class="dot ok"></span>` : d.status === "failed" ? `<span class="dot bad"></span>` : `<span class="dot off"></span>`}</div>
        <div class="grow"><div class="title" style="white-space:normal">${esc(d.msg)}</div>
          <div class="sub"><span class="commit">${esc(d.commit)}</span> · ${esc(d.by)} via ${esc(d.via)} · ${esc(d.when)} · ${esc(d.took)}</div>
          ${d.error ? `<div class="sub" style="color:var(--bad);white-space:normal">${esc(d.error)}</div>` : ""}</div>
        ${d.status === "live" ? `<span class="chip ok">Live</span>` : d.status === "failed" ? `<span class="chip bad">Failed</span>` : `<button class="btn small" data-action="rollback" data-app="${a.name}" data-to="${d.commit}" aria-label="Roll back ${esc(a.name)} to ${esc(d.commit)}">${ic("rotate-ccw", "sm")}Roll back</button>`}
      </li>`).join("");
    const actions = `<div class="actions" style="margin-top:16px">
        <button class="btn" data-action="restart" data-app="${a.name}">${ic("refresh-cw")}Restart</button>
        <button class="btn" data-action="redeploy" data-app="${a.name}">${ic("rocket")}Redeploy</button>
        <a class="btn" href="#/apps/${a.name}/logs">${ic("terminal")}Logs</a></div>`;
    const info = `<dl class="kv" style="margin:0">
        <div class="k">Version</div><div class="v"><span class="commit">${esc(a.commit)}</span></div>
        <div class="k">Deployed</div><div class="v">${esc(a.deployed)} by ${esc(a.by)}</div>
        <div class="k">Services</div><div class="v">${esc(a.services.join(", "))}</div>
        ${a.url ? `<div class="k">Route</div><div class="v mono">https://${esc(a.url)} → web:3000</div>` : ""}
        ${a.ports ? `<div class="k">Published</div><div class="v mono">${esc(a.ports.join(", "))}</div>` : ""}
        <div class="k">Memory</div><div class="v mono">${a.ramMb ? a.ramMb + " MB" : "–"}</div>
        <div class="k">HTTPS</div><div class="v">${a.url ? `<span class="chip ok">${ic("lock", "sm")}valid 61 days</span>` : "–"}</div></dl>`;
    const danger = can.destroy() ? `<div class="section-title">Danger zone</div><div class="row"><div class="grow"><div class="title">Destroy ${esc(a.name)}</div><div class="sub" style="white-space:normal">Removes its containers, routes and images. ${a.protected ? "It is protected: volumes are kept." : "Volumes are kept unless you choose otherwise in the CLI."}</div></div><button class="btn small danger" data-action="destroy" data-app="${a.name}">${ic("trash-2", "sm")}Destroy</button></div>` : "";
    return shell("apps", topBack("Apps", "#/apps", `<button class="iconbtn" aria-label="More actions" data-action="more">${ic("ellipsis")}</button>`),
      `<div class="page-pad">${appHead(a)}${appTabs(a, "")}${banner}
       <div class="appgrid"><div>${actions}<div class="section-title">${ic("history", "sm")}Deploys</div><ul class="list history">${hist}</ul></div>
       <div><div class="section-title">${ic("box", "sm")}Details</div>${info}${danger}</div></div></div>`);
  }

  const LOGS = {
    web: [
      ["09:41:02", "info", "GET /api/cart 200 18ms"], ["09:41:03", "info", "GET /_next/static/chunks/app.js 200 2ms"], ["09:41:05", "info", "POST /api/checkout 200 214ms"],
      ["09:41:07", "warn", "stripe: retrying request (attempt 2) after 429"], ["09:41:08", "info", "POST /api/checkout 200 388ms"], ["09:41:11", "err", "Error: connect ECONNREFUSED 10.89.0.4:5432"],
      ["09:41:11", "err", "    at TCPConnectWrap.afterConnect [as oncomplete] (node:net:1611:16)"], ["09:41:12", "info", "db pool: reconnected (1 of 10 connections)"], ["09:41:14", "info", "GET /api/health 200 1ms"],
    ],
    db: [["09:40:58", "info", "checkpoint starting: time"], ["09:41:10", "warn", "terminating connection due to administrator command"], ["09:41:12", "info", "database system is ready to accept connections"]],
  };
  const MORE = ["GET / 200 23ms", "GET /api/products?page=2 200 31ms", "POST /api/cart/items 201 44ms", "GET /api/health 200 1ms", "GET /favicon.ico 200 0ms", "POST /api/checkout 200 205ms", "GET /orders/8812 200 52ms"];
  let logTimer = null;
  function logs(name) {
    const a = appByName(name); if (!a) return notFound();
    const svcs = a.services;
    if (!svcs.includes(state.svc)) state.svc = svcs[0];
    const lines = (LOGS[state.svc] || LOGS.web).map((l) => lineHtml(l)).join("");
    return shell("apps", topBack(`${a.name} · logs`, `#/apps/${a.name}`), `<div class="page-pad">${appTabs(a, "logs")}
      <div class="logbar">
        <label class="search">${ic("search", "sm")}<span class="sr-only">Search logs</span><input type="search" placeholder="Search" data-input="logq" value="${esc(state.logQ)}"></label>
        <label class="sr-only" for="svc">Service</label><select id="svc" class="svc" data-input="svc">${svcs.map((s) => `<option ${s === state.svc ? "selected" : ""}>${esc(s)}</option>`).join("")}</select>
        <button class="btn small follow" data-action="follow" aria-pressed="${state.follow}">${ic(state.follow ? "pause" : "play", "sm")}${state.follow ? "Following" : "Paused"}</button>
      </div>
      <div class="term" id="term" role="log" aria-live="off" aria-label="${esc(a.name)} ${esc(state.svc)} logs">${lines}</div>
      <p class="dim" style="font-size:12.5px;margin:8px 2px 0">${ic("arrow-down-to-line", "sm")} Last 500 lines, then live. Errors are highlighted.</p></div>`);
  }
  function lineHtml([ts, lvl, msg], fresh = false) {
    let m = esc(msg);
    if (state.logQ) { const q = state.logQ.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"); m = m.replace(new RegExp(`(${q})`, "gi"), "<mark>$1</mark>"); }
    return `<div class="ln ${lvl} ${fresh ? "new" : ""}"><span class="ts">${ts}</span><span class="msg">${m}</span></div>`;
  }
  function startLogStream() {
    stopLogStream();
    const term = $("#term"); if (!term) return;
    term.scrollTop = term.scrollHeight;
    let s = 15;
    logTimer = setInterval(() => {
      if (!state.follow) return;
      s += 1 + Math.floor(Math.random() * 3);
      const ts = `09:41:${String(s % 60).padStart(2, "0")}`;
      const msg = MORE[Math.floor(Math.random() * MORE.length)];
      if (state.logQ && !msg.toLowerCase().includes(state.logQ.toLowerCase())) return;
      term.insertAdjacentHTML("beforeend", lineHtml([ts, "info", msg], !reduced));
      while (term.children.length > 500) term.firstElementChild.remove();
      term.scrollTop = term.scrollHeight;
    }, 1100);
  }
  function stopLogStream() { if (logTimer) clearInterval(logTimer); logTimer = null; }

  function env(name) {
    const a = appByName(name); if (!a) return notFound();
    const all = D.env[name] || [];
    const tab = state.envTab;
    const rows = all.filter((e) => e.target === tab || e.target === "all");
    const needRestart = rows.some((e) => e.restart);
    const showVal = (e) => (can.envValues() ? (state.revealed.has(e.key + e.target) || e.plain ? e.value : "••••••••••••") : "hidden for Developers");
    const list = rows.map((e) => `<li class="row envrow">
        <div class="grow"><div class="title mono" style="font-size:13.5px">${esc(e.key)}</div>
          <div class="val">${esc(showVal(e))}</div>
          <div class="sub dim">${e.target === "all" ? "both" : esc(e.target)} · ${e.scope === "build" ? `<span style="color:var(--info)">build</span>` : "runtime"} · ${esc(e.updated)}</div></div>
        ${can.envValues() && !e.plain ? `<button class="iconbtn" data-action="reveal" data-k="${esc(e.key + e.target)}" aria-label="${state.revealed.has(e.key + e.target) ? "Hide" : "Show"} ${esc(e.key)}">${ic(state.revealed.has(e.key + e.target) ? "eye-off" : "eye")}</button>` : ""}
        ${can.envEdit() ? `<button class="iconbtn" data-action="env-edit" data-key="${esc(e.key)}" data-target="${esc(e.target)}" data-scope="${e.scope}" aria-label="Edit ${esc(e.key)}">${ic("settings-2")}</button>` : ""}
      </li>`).join("");
    return shell("apps", topBack(`${a.name} · env`, `#/apps/${a.name}`), `<div class="page-pad">${appTabs(a, "env")}
      <div class="seg" role="group" aria-label="Environment">${["production", "preview"].map((t) => `<button data-envtab="${t}" aria-pressed="${tab === t}">${t === "production" ? "Production" : "Preview"}</button>`).join("")}</div>
      ${needRestart ? `<div class="banner warn" role="status">${ic("refresh-cw")}<div><div class="b-title">Restart needed</div><div class="b-body">A ${tab} value changed. Running ${tab === "preview" ? "previews use" : "containers use"} the old value until you apply it.</div>
        <div class="b-actions"><button class="btn small" data-action="apply-env">${ic("check", "sm")}Apply now</button></div></div></div>` : ""}
      ${!can.envValues() ? `<div class="banner info">${ic("lock")}<div><div class="b-title">Names only</div><div class="b-body">Developers see names and targets. Ask an Admin for values.</div></div></div>` : ""}
      <div class="section-title">${rows.length} variables <span class="spacer"></span>${can.envEdit() ? `<button class="btn small" data-action="env-add">${ic("plus", "sm")}Add</button>` : ""}</div>
      <ul class="list">${list}</ul>
      <p class="dim" style="font-size:12.5px">Build values are baked into the image. Changing one needs a redeploy, not a restart.</p></div>`);
  }

  function previews(name) {
    const a = appByName(name); if (!a) return notFound();
    const p = D.previews[name] || [];
    const list = p.map((x) => `<li class="row"><span class="dot ${x.restart ? "warn" : "ok"}"></span>
        <div class="grow"><div class="title">${esc(x.label)} · ${esc(x.msg)}</div><div class="sub"><a href="#" data-action="open-url">${esc(x.url)}</a></div>
        <div class="sub dim">${ic("timer", "sm")} expires ${esc(x.expires)} · <span class="commit">${esc(x.commit)}</span> ${esc(x.age)}</div></div>
        <button class="btn small danger" data-action="del-preview" data-app="${a.name}" data-label="${esc(x.label)}" aria-label="Delete preview ${esc(x.label)}">${ic("trash-2", "sm")}</button></li>`).join("");
    return shell("apps", topBack(`${a.name} · previews`, `#/apps/${a.name}`), `<div class="page-pad">${appTabs(a, "previews")}
      <div class="section-title">Preview deployments</div>
      <ul class="list">${list || `<li class="empty">No previews. A pull request gets one automatically.</li>`}</ul>
      <p class="dim" style="font-size:12.5px">Each push resets the expiry. Previews clean themselves up after 7 days.</p></div>`);
  }

  function activity() {
    const list = D.activity.map((e) => `<li class="row"><span class="ic" style="color:var(--${e.tone === "info" ? "ink-3" : e.tone})">${ic(e.icon)}</span>
      <div class="grow"><div class="title" style="white-space:normal;font-weight:500"><b>${esc(e.who)}</b> ${esc(e.what)} <b>${esc(e.target)}</b></div><div class="sub">${esc(e.detail)}</div></div>
      <div class="dim" style="font-size:12.5px;white-space:nowrap">${esc(e.when)}</div></li>`).join("");
    return shell("activity", topMain("Activity"), `<div class="page-pad"><div class="section-title">Today and this week</div><ul class="list">${list}</ul>
      <p class="dim" style="font-size:12.5px">From the audit log. Values of secrets are never recorded.</p></div>`);
  }

  function people() {
    const mineOnly = !can.people();
    const users = D.users.map((u) => `<li class="row"><span class="ic">${ic("users")}</span><div class="grow"><div class="title">${esc(u.name)} ${u.me ? '<span class="dim">(you)</span>' : ""}</div><div class="sub">seen ${esc(u.lastSeen)}</div></div>
      <span class="chip ${u.role === "Owner" ? "info" : "line"}">${esc(u.role)}</span>
      ${!u.me && state.role !== "Developer" && !(state.role === "Admin" && u.role !== "Developer") ? `<button class="iconbtn" aria-label="Manage ${esc(u.name)}" data-action="manage-user" data-user="${esc(u.name)}">${ic("ellipsis")}</button>` : ""}</li>`).join("");
    const sess = D.sessions.filter((s) => !mineOnly || s.who === "carlo").map((s) => `<li class="row"><span class="ic">${ic(s.device.includes("CLI") ? "terminal" : "globe")}</span>
      <div class="grow"><div class="title">${esc(s.device)} ${s.current ? '<span class="chip ok">This device</span>' : ""}</div><div class="sub">${esc(s.who)} · ${esc(s.where)} · ${esc(s.when)}</div></div>
      ${s.current ? "" : `<button class="btn small" data-action="revoke-session" data-id="${s.id}">Sign out</button>`}</li>`).join("");
    const keys = D.keys.map((k) => `<li class="row"><span class="ic">${ic("key-round")}</span><div class="grow"><div class="title mono" style="font-size:13.5px">${esc(k.label)}</div><div class="sub">${esc(k.role)} · used ${esc(k.lastUsed)} · expires ${esc(k.expires)}</div></div>
      <button class="btn small" data-action="roll-key" data-label="${esc(k.label)}">Roll</button></li>`).join("");
    return shell("people", topMain("People"), `<div class="page-pad">
      ${mineOnly ? `<div class="banner info">${ic("lock")}<div><div class="b-title">Your sessions only</div><div class="b-body">Inviting people and API keys are for Admins and the Owner.</div></div></div>` : `
      <div class="section-title">${D.users.length} people <span class="spacer"></span><button class="btn small" data-action="invite">${ic("user-plus", "sm")}Invite</button></div><ul class="list">${users}</ul>
      <div class="section-title">API keys <span class="spacer"></span><button class="btn small" data-action="new-key">${ic("plus", "sm")}New key</button></div><ul class="list">${keys}</ul>`}
      <div class="section-title">Signed in</div><ul class="list">${sess}</ul></div>`);
  }

  function server() {
    const s = D.server, b = s.backups;
    const top = [...D.apps].filter((a) => a.ramMb).sort((x, y) => y.ramMb - x.ramMb);
    const max = top[0].ramMb;
    const perApp = top.map((a) => `<li class="stat"><div class="top"><span class="k">${esc(a.name)}</span><span class="v">${a.ramMb >= 1000 ? (a.ramMb / 1000).toFixed(2) + " GB" : a.ramMb + " MB"}</span></div><div class="meter ${a.ramMb > 700 ? "warn" : ""}"><span style="width:${(a.ramMb / max) * 100}%"></span></div></li>`).join("");
    return shell("server", topMain("Server"), `<div class="page-pad">
      ${can.update() ? `<div class="banner info">${ic("arrow-down-to-line")}<div><div class="b-title">Crabploy ${esc(s.update)} is available</div><div class="b-body">You run ${esc(s.version)}. Updating restarts the daemon. Apps keep serving.</div><div class="b-actions"><button class="btn small" data-action="update">Update</button></div></div></div>` : ""}
      <div class="section-title">${ic("server", "sm")}This box</div>
      <ul class="list">
        <li class="stat"><div class="top"><span class="k">CPU</span>${spark(s.cpu, "CPU, last 24 hours")}<span class="v">13% of ${s.box.cpus} vCPU</span></div></li>
        <li class="stat"><div class="top"><span class="k">Memory</span>${spark(s.ram, "Memory, last 24 hours")}<span class="v">${s.ramUsed} / ${s.box.ramGb} GB</span></div><div class="meter"><span style="width:${(s.ramUsed / s.box.ramGb) * 100}%"></span></div></li>
        <li class="stat"><div class="top"><span class="k">Disk</span><span class="v">${s.diskUsed} / ${s.box.diskGb} GB</span></div><div class="meter"><span style="width:${(s.diskUsed / s.box.diskGb) * 100}%"></span></div></li>
        <li class="stat"><div class="top"><span class="k">crabployd</span><span class="v">${s.daemonRamMb} MB RAM · v${esc(s.version)}</span></div></li>
      </ul>
      <div class="section-title">${ic("memory-stick", "sm")}Memory by app</div><ul class="list">${perApp}</ul>
      <div class="section-title">${ic("cloud-upload", "sm")}Backups</div>
      <dl class="kv"><div class="k">Last backup</div><div class="v">${esc(b.last)} · ${esc(b.size)}</div><div class="k">Where</div><div class="v">${esc(b.dest)}</div>
        <div class="k">Encrypted</div><div class="v"><span class="chip ok">${ic("lock", "sm")}age</span></div>
        <div class="k">Restore test</div><div class="v"><span class="chip ok">${ic("check", "sm")}passed ${esc(b.restoreTest)}</span></div><div class="k">Next</div><div class="v">${esc(b.next)}</div></dl>
      ${can.backups() ? `<div style="display:flex;gap:8px;margin-top:12px"><button class="btn" data-action="backup-now">${ic("cloud-upload")}Back up now</button><button class="btn" data-action="verify">${ic("circle-check")}Test a restore</button></div>` : `<p class="dim" style="font-size:12.5px">Backups and restores are for the Owner.</p>`}
      </div>`);
  }
  const notFound = () => shell("apps", topBack("Not found", "#/apps"), `<div class="empty">Nothing here.</div>`);

  // ---------- router ----------
  function route() {
    stopLogStream();
    const h = location.hash.replace(/^#\/?/, "") || "apps";
    const parts = h.split("/");
    if (!state.signedIn && parts[0] !== "login") { location.hash = "#/login"; return; }
    let html;
    if (parts[0] === "login") html = login();
    else if (parts[0] === "apps" && parts[1]) html = parts[2] === "logs" ? logs(parts[1]) : parts[2] === "env" ? env(parts[1]) : parts[2] === "previews" ? previews(parts[1]) : appDetail(parts[1]);
    else if (parts[0] === "activity") html = activity();
    else if (parts[0] === "people") html = people();
    else if (parts[0] === "server") html = server();
    else html = apps();
    $("#app").innerHTML = html;
    renderProto(parts[0] === "login");
    if (parts[2] === "logs") startLogStream();
    const title = $(".topbar h1, .login h1"); document.title = `${title ? title.textContent : "Crabploy"} · Crabploy`;
  }
  addEventListener("hashchange", () => { route(); window.scrollTo(0, 0); });

  // ---------- events ----------
  document.addEventListener("click", (e) => {
    const t = e.target.closest("[data-action],[data-filter],[data-envtab]");
    if (!t) return;
    if (t.dataset.filter) { state.filter = t.dataset.filter; route(); return; }
    if (t.dataset.envtab) { state.envTab = t.dataset.envtab; route(); return; }
    const a = t.dataset.app, act = t.dataset.action;
    if (act === "open-url" || act === "more") { e.preventDefault(); toast(act === "more" ? "More actions would live here" : "Opens the app in a new tab", "external-link"); return; }
    if (act === "signout") { state.signedIn = false; localStorage.setItem("proto.in", "0"); location.hash = "#/login"; return; }
    if (act === "follow") { state.follow = !state.follow; t.setAttribute("aria-pressed", state.follow); t.innerHTML = `${ic(state.follow ? "pause" : "play", "sm")}${state.follow ? "Following" : "Paused"}`; return; }
    if (act === "reveal") { const k = t.dataset.k; state.revealed.has(k) ? state.revealed.delete(k) : state.revealed.add(k); route(); return; }
    if (act === "rollback") return openSheet({ title: `Roll back ${a}?`, body: `${esc(a)} goes back to <span class="commit">${esc(t.dataset.to === "previous" ? "the previous version" : t.dataset.to)}</span>. Same image, no rebuild. Traffic switches once it is healthy.`, confirm: "Roll back", onConfirm: () => toast(`Rolling back ${a}…`, "rotate-ccw") });
    if (act === "restart") return openSheet({ title: `Restart ${a}?`, body: "Containers restart one at a time behind the proxy. Visitors see no downtime for web services.", confirm: "Restart", onConfirm: () => toast(`Restarting ${a}…`, "refresh-cw") });
    if (act === "redeploy") return openSheet({ title: `Redeploy ${a}?`, body: "Runs the current version again: pulls or rebuilds the same image, health-checks it, then swaps traffic.", confirm: "Redeploy", onConfirm: () => toast(`Redeploying ${a}…`, "rocket") });
    if (act === "destroy") return openSheet({ title: `Destroy ${a}?`, body: "This removes its containers, routes and images. It cannot be undone from here.", confirm: `Destroy ${a}`, danger: true, typeToConfirm: a, onConfirm: () => toast(`${a} destroyed`, "trash-2") });
    if (act === "del-preview") return openSheet({ title: `Delete ${t.dataset.label}?`, body: "Removes this preview deployment now instead of at expiry.", confirm: "Delete preview", danger: true, onConfirm: () => toast(`${t.dataset.label} deleted`, "trash-2") });
    if (act === "apply-env") return openSheet({ title: "Apply env changes?", body: `Restarts the ${esc(state.envTab)} containers with the new values. No rebuild needed for runtime values.`, confirm: "Restart and apply", onConfirm: () => toast("Applying…", "refresh-cw") });
    if (act === "env-add" || act === "env-edit") return openSheet({ title: act === "env-add" ? "Add variable" : `Edit ${t.dataset.key}`, body: "Stored encrypted on the server. Changes apply after a restart (runtime) or a redeploy (build).", confirm: "Save",
      fields: `<div class="field"><label for="ek">Name</label><input id="ek" class="mono" value="${esc(t.dataset.key || "")}" autocapitalize="characters" spellcheck="false"></div>
        <div class="field"><label for="ev">Value</label><textarea id="ev" spellcheck="false" placeholder="paste the value"></textarea></div>
        <div class="field"><label for="et">Environment</label><select id="et"><option ${t.dataset.target === "production" ? "selected" : ""}>production</option><option ${t.dataset.target === "preview" ? "selected" : ""}>preview</option><option ${t.dataset.target === "all" ? "selected" : ""}>both</option></select></div>
        <div class="field"><label for="es">When it's read</label><select id="es"><option value="runtime" ${t.dataset.scope !== "build" ? "selected" : ""}>Runtime: at container start</option><option value="build" ${t.dataset.scope === "build" ? "selected" : ""}>Build: baked into the image</option></select><span class="hint">Never put secrets in build values.</span></div>`,
      onConfirm: () => toast("Saved. Restart needed to apply.", "key-round") });
    if (act === "invite") return openSheet({ title: "Invite someone", body: "They sign in with the password they set from your invite link, or with Google once it is set up.", confirm: "Create invite",
      fields: `<div class="field"><label for="iu">Username or email</label><input id="iu" autocapitalize="off" placeholder="sam@example.com"></div><div class="field"><label for="ir">Role</label><select id="ir"><option>Developer</option>${state.role === "Owner" ? "<option>Admin</option>" : ""}</select><span class="hint">Developers deploy, roll back and read logs. They never see env values.</span></div>`, onConfirm: () => toast("Invite link copied", "copy") });
    if (act === "new-key") return openSheet({ title: "New API key", body: "For CI and agents. The secret is shown once.", confirm: "Create key", fields: `<div class="field"><label for="kl">Label</label><input id="kl" class="mono" placeholder="github-actions"></div><div class="field"><label for="kr">Role</label><select id="kr"><option>Developer</option><option>Admin</option></select></div>`, onConfirm: () => toast("Key created. Copy it now.", "key-round") });
    if (act === "roll-key") return openSheet({ title: `Roll ${t.dataset.label}?`, body: "Makes a new secret. The old one keeps working for 10 minutes so CI does not break mid-run.", confirm: "Roll key", onConfirm: () => toast("New secret copied", "copy") });
    if (act === "revoke-session") return openSheet({ title: "Sign this session out?", body: "That device needs to sign in again.", confirm: "Sign out", danger: true, onConfirm: () => toast("Signed out", "log-out") });
    if (act === "manage-user") return openSheet({ title: `Manage ${t.dataset.user}`, body: "Change role, reset password or remove access. Removing also signs them out everywhere.", confirm: "Remove access", danger: true, fields: `<div class="field"><label for="mr">Role</label><select id="mr"><option>Developer</option>${state.role === "Owner" ? "<option>Admin</option>" : ""}</select></div>`, onConfirm: () => toast("Access removed", "trash-2") });
    if (act === "backup-now") return openSheet({ title: "Back up now?", body: "Snapshots state and app data, encrypts it and uploads to R2. Apps keep running.", confirm: "Back up now", onConfirm: () => toast("Backup started", "cloud-upload") });
    if (act === "verify") return openSheet({ title: "Test a restore?", body: "Restores the latest backup into a scratch space and checks it opens. Nothing live changes.", confirm: "Run test", onConfirm: () => toast("Restore test started", "circle-check") });
    if (act === "update") return openSheet({ title: `Update to ${D.server.update}?`, body: "Downloads the new crabployd, verifies its checksum and restarts it. Running apps are not touched.", confirm: "Update", onConfirm: () => toast("Updating…", "arrow-down-to-line") });
  });
  document.addEventListener("submit", (e) => {
    if (e.target.dataset.form === "login") { e.preventDefault(); state.signedIn = true; localStorage.setItem("proto.in", "1"); location.hash = "#/apps"; }
  });
  document.addEventListener("input", (e) => {
    const k = e.target.dataset.input; if (!k) return;
    if (k === "q") { state.q = e.target.value; const pos = e.target.selectionStart; route(); const i = $('[data-input="q"]'); i.focus(); i.setSelectionRange(pos, pos); }
    if (k === "logq") { state.logQ = e.target.value; const pos = e.target.selectionStart; route(); const i = $('[data-input="logq"]'); i.focus(); i.setSelectionRange(pos, pos); }
    if (k === "svc") { state.svc = e.target.value; route(); }
  });

  // ---------- prototype controls (not part of the product) ----------
  const proto = $("#proto");
  function renderProto(onLogin) {
    proto.innerHTML = `<span class="tag" title="Prototype controls, not part of the product">PROTO</span>
      <label class="sr-only" for="role">View as</label><select id="role" aria-label="View as role">${["Owner", "Admin", "Developer"].map((r) => `<option ${r === state.role ? "selected" : ""}>${r}</option>`).join("")}</select>
      <button id="theme" aria-label="Switch theme">${state.theme === "dark" ? "Light" : "Dark"}</button>`;
    $("#role").onchange = (e) => { state.role = e.target.value; localStorage.setItem("proto.role", state.role); route(); toast(`Viewing as ${state.role}`, "shield"); };
    $("#theme").onclick = () => { state.theme = state.theme === "dark" ? "light" : "dark"; localStorage.setItem("proto.theme", state.theme); applyTheme(); route(); };
    proto.classList.toggle("hidden", new URLSearchParams(location.search).has("clean"));
  }
  // Screenshot helpers: ?role=Developer&theme=dark&clean
  const qs = new URLSearchParams(location.search);
  if (qs.get("role")) state.role = qs.get("role");
  if (qs.get("theme")) { state.theme = qs.get("theme"); applyTheme(); }
  if (qs.has("in")) state.signedIn = true;
  route();
})();
