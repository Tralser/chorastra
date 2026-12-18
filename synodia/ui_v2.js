"use strict";
const uiText = (key, values) => globalThis.synodiaLocale.text(key, values);
/* Synodia · interfaz v2, dirección «Planetario» (D43). Lógica de la página ui_v2.html.
   - Los datos entran como texto o nodos, nunca como HTML.
   - Sin animaciones: en reposo no hay temporizadores de dibujo; el sondeo (1,2–4 s) solo corre con la ventana
     visible, y el reloj de «N s» solo mientras algo trabaja.
   - Nada que se pueda elegir se escribe: proyectos, chats, modelos, carpetas y ajustes se eligen.
   - `api`, `poll` y `showErr` son globales a propósito: review.js y palette.js los usan. */

// El código de arranque de un solo uso llega en #code=… (nunca el token permanente); se intercambia una vez y se borra de la URL.
let TOKEN = sessionStorage.getItem("orqToken") || "";
async function bootAuth() {
  const m = location.hash.match(/code=([\w-]+)/);
  if (m) {
    const code = m[1];
    history.replaceState(null, "", location.pathname + location.search);
    try {
      const r = await fetch("/api/auth/exchange", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ code }),
      });
      if (r.ok) {
        const data = await r.json();
        if (data && data.token) {
          TOKEN = data.token;
          sessionStorage.setItem("orqToken", TOKEN);
        }
      }
    } catch (e) { /* handled as missing token by refresh */ }
  }
  return TOKEN;
}
addEventListener("hashchange", () => { if (/code=[\w-]+/.test(location.hash)) location.reload(); });

const $ = id => document.getElementById(id);
const NS = "http://www.w3.org/2000/svg";
const el = (tag, cls, text) => { const e = document.createElement(tag); if (cls) e.className = cls;
  if (text != null) e.textContent = text; return e; };
const sv = (tag, attrs, text) => { const e = document.createElementNS(NS, tag);
  for (const k in attrs || {}) e.setAttribute(k, attrs[k]); if (text != null) e.textContent = text; return e; };
const icon = (id, cls) => { const s = sv("svg", { class: cls || "ic", "aria-hidden": "true" }); s.append(sv("use", { href: "#" + id })); return s; };
const store = { get: (k, d) => { try { const v = localStorage.getItem(k); return v == null ? d : JSON.parse(v); } catch (e) { return d; } },
  set: (k, v) => { try { localStorage.setItem(k, JSON.stringify(v)); } catch (e) { /* cuota del navegador */ } } };

const LIVE = ["running", "starting", "queued"];
const DONE = ["succeeded", "completed"];
const QUOTA = ["rate_limited", "waiting_quota"];
const NAMES = { claude: "Claude", codex: "Codex", agy: "Gemini", "agy-claude": "Agy Claude", ollama: "Ollama", "qwen-4b": "Qwen 4B", "gpt-oss": "GPT-OSS",
  "qwen-iq4": "Qwen IQ4", strata: "Strata" };
const nice = p => NAMES[p] || (p && p.startsWith("fake") ? p : p ? p.charAt(0).toUpperCase() + p.slice(1) : "?");
const AGENTS = ["claude", "agy", "codex"];
const PCOLORS = ["#f0b046", "#8fb3e8", "#c49ae0", "#9cc98a", "#5ad2c6", "#e8735e", "#d8b46c"];
const projColor = name => { let h = 0; for (const c of String(name)) h = (h * 31 + c.charCodeAt(0)) >>> 0; return PCOLORS[h % PCOLORS.length]; };

/* ---------- formato ---------- */
const kfmt = n => n == null ? "?" : n >= 1000 ? (n / 1000).toLocaleString(globalThis.synodiaLocale.language, { maximumFractionDigits: n >= 10000 ? 0 : 1 }) + " K" : String(Math.round(n));
const dur = s => s == null ? "" : s < 60 ? `${Math.round(s)} s` : `${Math.round(s / 60)} min`;
const hhmm = t => new Date(t * 1000).toLocaleTimeString(globalThis.synodiaLocale.language, { hour: "2-digit", minute: "2-digit" });
const today = t => new Date(t * 1000).toDateString() === new Date().toDateString();
const dshort = t => new Date(t * 1000).toLocaleDateString(globalThis.synodiaLocale.language, { day: "numeric", month: "short" });
function ago(t) {
  const s = Date.now() / 1000 - t;
  if (s < 120) return uiText("time_now");
  if (s < 3600) return uiText("time_min_ago", { count: Math.round(s / 60) });
  if (today(t)) return uiText("time_hours_ago", { count: Math.round(s / 3600) });
  if (new Date(t * 1000).toDateString() === new Date(Date.now() - 864e5).toDateString()) return uiText("time_yesterday");
  return dshort(t);
}
const secs = t => Math.max(0, Math.round(Date.now() / 1000 - t));
const tokens = atts => atts.reduce((n, a) => n + ((a.usage || {}).input_total || 0) + ((a.usage || {}).output || 0), 0);
function newSessionName() {
  const now = new Date(), pad = n => String(n).padStart(2, "0");
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())} ${pad(now.getHours())}:${pad(now.getMinutes())}`;
}
const NAME_OK = /^[\wÀ-ÿ][\wÀ-ÿ .:-]{0,59}$/;

/* ---------- estado ---------- */
let S = null, sessions = [], seq = 0, stateAt = 0, turns = [], turnsKey = "";
let view = store.get("orqView", null);           // {kind: chat|home|settings, project, session?}
let mode = store.get("orqMode", "chat");
let picked = [];                                  // proveedores elegidos; vacío = Auto
let opts = Object.assign({ data: "personal", effort: "", budget: "", memory: false, pool: "todos" }, store.get("orqOpts", {}));
let panelTab = "plan", panelTask = null;
const settingsCache = {};                         // proyecto → /api/settings
const changesCache = {};                          // tarea de agente → /api/changes
const liveText = {};
const liveStreaming = {};
const liveAgentEvent = {};
const agentStreamOffset = {};
let imgs = [], files = [], gateReq = null;

/* ---------- API (global: la usan review.js y palette.js) ---------- */
async function api(path, body) {
  const raw = body instanceof Blob;
  const opt = body ? { method: "POST", headers: { "Content-Type": raw ? (body.type || "application/octet-stream") : "application/json",
    "X-Synodia-Token": TOKEN }, body: raw ? body : JSON.stringify(body) } : { headers: { "X-Synodia-Token": TOKEN } };
  const r = await fetch(path, opt);
  if (r.status === 403) {        // token de otra ejecución de `synodia app`: no se reutiliza
    sessionStorage.removeItem("orqToken"); noToken = true;
    $("where").textContent = uiText("no_token_app"); throw new Error("403"); }
  let data;
  try { data = await r.json(); } catch (e) { data = { error: uiText("invalid_server_response", { status: r.status }) }; }
  return [r.status, data];
}
function showErr(r) { say((r && (r.error || r.out)) || uiText("error_generic"), true); }
let hintTimer = null;
function say(text, bad) {           // mensajes en la línea de ayuda bajo el compositor; vuelve sola a la ayuda del modo
  const h = $("hint"); clearTimeout(hintTimer);
  h.textContent = text; h.classList.toggle("err", !!bad);
  hintTimer = setTimeout(paintHint, bad ? 9000 : 5000);
}

/* ---------- sondeo: una sola cadena, solo con la ventana visible ---------- */
let refreshSeq = 0, noToken = false;      // sin token válido no se sigue sondeando: no sirve de nada
async function refresh() {
  const my = ++refreshSeq;
  const [c1, st] = await api("/api/state");
  const [c2, rows] = await api("/api/sessions");
  if (my !== refreshSeq || c1 !== 200) return;          // una respuesta vieja nunca pisa a una más nueva
  S = st; seq = Math.max(seq, st.seq || 0); stateAt = Date.now();
  if (c2 === 200) sessions = rows;
  const first = sessions.find(x => !x.estado);
  if (!view) view = first ? { kind: "chat", project: first.project, session: first.session } : { kind: "home", project: "general" };
  await ensureSettings(view.project);
  if (view.kind === "chat") await loadTurns();
  renderAll();
  notifyDone();
}
const busy = () => S && S.attempts.some(a => LIVE.includes(a.status));
let polling = false, pollAgain = false, pollTimer = null, lastChange = -Infinity;
async function poll() {
  if (noToken) return;
  if (polling) { pollAgain = true; return; }
  polling = true; clearTimeout(pollTimer);
  try {
    const [, evs] = await api("/api/events?since=" + seq);
    if (evs.length) { for (const e of evs) seq = Math.max(seq, e.seq); lastChange = performance.now(); await refresh(); }
    else if (Date.now() - stateAt > 60000) await refresh();     // cuotas leídas solas y su antigüedad
  } catch (e) { if (e.message !== "403") $("where").textContent = uiText("connection_failed"); } finally { polling = false; }
  if (pollAgain) { pollAgain = false; return poll(); }
  if (document.hidden && !(notifyOn && busy())) return;          // oculta: cero sondeo, salvo para avisar del fin
  const recent = performance.now() - lastChange < 30000;
  pollTimer = setTimeout(poll, document.hidden ? 5000 : busy() || recent ? 1200 : 4000);
}
document.addEventListener("visibilitychange", () => { if (!document.hidden) poll(); });

// Reloj de «N s»: un intervalo de 1 s solo mientras algo trabaja; en reposo, ninguno.
let tick = null;
function clock() {
  const live = busy();
  if (live && !tick) tick = setInterval(() => { if (document.hidden) return;
    document.querySelectorAll(".elapsed").forEach(e => { if (e.dataset.start) e.textContent = dur(secs(+e.dataset.start)); }); }, 1000);
  if (!live && tick) { clearInterval(tick); tick = null; }
}

async function ensureSettings(project, force) {
  if (!project || (settingsCache[project] && !force)) return settingsCache[project];
  const [code, d] = await api("/api/settings?project=" + encodeURIComponent(project));
  if (code === 200) settingsCache[project] = d;
  return settingsCache[project];
}
async function loadTurns() {
  const key = `${view.project}\u0000${view.session}`;
  const [code, rows] = await api(`/api/session?project=${encodeURIComponent(view.project)}&session=${encodeURIComponent(view.session)}`);
  if (code !== 200 || key !== `${view.project}\u0000${view.session}`) return;
  turns = rows; turnsKey = key;
}

function go(v) {
  if (v.kind !== view?.kind || v.project !== view?.project || v.session !== view?.session) panelTask = null;
  view = v; store.set("orqView", v); hideMenus(); closeGate();
  $("v-page").dataset.k = "";                 // al entrar en una página, se dibuja de nuevo con los datos de ahora
  if (v.kind === "chat") store.set("orqLast", Object.assign(store.get("orqLast", {}), { [v.project]: v.session }));
  if (v.kind !== "chat") { turns = []; turnsKey = ""; }
  Promise.all([ensureSettings(v.project), v.kind === "chat" ? loadTurns() : null]).then(() => { renderAll(true); paintHint(); });
  if (v.kind === "chat") { turns = turnsKey === `${v.project}\u0000${v.session}` ? turns : []; }
  renderAll(true);
}
const openChat = (project, session) => go({ kind: "chat", project, session });
const openHome = project => go({ kind: "home", project });
const openSettings = project => go({ kind: "settings", project: project || view.project });
const openWelcome = project => go({ kind: "welcome", project: project || view.project });
let providerSetup = null;
async function loadProviderSetup() {
  const [status, data] = await api("/api/provider-setup");
  if (status === 200) providerSetup = data;
  return providerSetup;
}
function languageSegment(outputEl) {
  const seg = el("div", "seg"), btns = [];
  for (const [value, key] of [["en", "english"], ["es", "spanish"]]) {
    const b = el("button", null, uiText(key));
    b.type = "button";
    b.dataset.k = "lang:" + value;
    b.setAttribute("aria-pressed", String(globalThis.synodiaLocale.language === value));
    b.onclick = async () => {
      if (globalThis.synodiaLocale.language === value) return;
      btns.forEach(x => { x.disabled = true; });
      try {
        const [code, result] = await api("/api/provider-setup", { action: "language", language: value });
        if (code !== 200) throw Error(result.error || uiText("save_failed"));
        location.reload();
      } catch (error) {
        if (outputEl) outputEl.textContent = error.message;
        btns.forEach(x => { x.disabled = false; });
      }
    };
    btns.push(b);
    seg.append(b);
  }
  return seg;
}
function paidConfirmGate(onConfirm, onCancel) {
  const gate = el("div", "paid-gate");
  gate.append(el("p", null, uiText("confirm_paid")));
  const row = el("div", "acts-row");
  row.append(
    mainBtn(uiText("confirm"), onConfirm, "go", "paid:confirm"),
    ghostBtn(uiText("cancel"), onCancel, "paid:cancel"),
  );
  gate.append(row);
  return gate;
}
function providerControls(project) {
  const block = el("section"), output = el("p", "note");
  output.setAttribute("role", "status");
  const head = el("h2", null, uiText("model_settings"));
  const langGrid = el("div", "set");
  langGrid.append(el("span", null, uiText("language")), languageSegment(output));
  let toggleBtn = null;
  const setExpanded = open => { if (toggleBtn) toggleBtn.setAttribute("aria-expanded", String(open)); };
  const paint = async (initial) => {
    block.querySelector(".provider-options")?.remove();
    output.textContent = uiText("checking_providers");
    setExpanded(true);
    try {
      const data = initial || await loadProviderSetup();
      if (!data) throw Error(uiText("setup_unavailable"));
      output.textContent = "";
      const options = el("div", "provider-options");
      const save = async payload => {
        const [code, result] = await api("/api/provider-setup", { ...payload, project });
        if (code !== 200) { output.textContent = result.error || uiText("save_failed"); return; }
        await ensureSettings(project, true);
        await paint();
      };
      if (!data.ready.length) options.append(el("p", "lead", uiText("connect_provider")));
      for (const provider of data.clients) {
        const line = el("p", "note", nice(provider.name) + " · ");
        if (provider.status === "missing") {
          const link = el("a", null, uiText("install_instructions"));
          link.href = provider.install; link.target = "_blank"; link.rel = "noopener noreferrer";
          line.append(link);
        } else if (provider.status === "signed_out") line.append(el("code", null, provider.login));
        else if (provider.status === "ready") line.append(provider.enabled ? uiText("ready") : uiText("paid_disabled"),
          ...provider.windows.map(w => el("small", null, ` · ${windowText(w)}`)));
        else line.append(uiText("status_unknown"));
        options.append(line);
      }
      const paid = el("label", "paid-opt"), check = el("input"), gateSlot = el("div");
      check.type = "checkbox"; check.checked = data.allow_commercial;
      check.onchange = async () => {
        gateSlot.textContent = "";
        if (check.checked) {
          check.checked = false;
          gateSlot.append(paidConfirmGate(
            () => save({ action: "paid", enabled: true }),
            () => { gateSlot.textContent = ""; },
          ));
          return;
        }
        await save({ action: "paid", enabled: false });
      };
      paid.append(check, " ", uiText("allow_paid"));
      options.append(paid, gateSlot);
      for (const local of data.local) options.append(el("p", "note", `${local.name} · ${local.model} · ${local.ready ? uiText("ready") : uiText("unavailable")}`));
      function selectAction(label, values, action, field) {
        if (!values.length) return;
        const row = el("div", "acts-row"), select = el("select");
        select.setAttribute("aria-label", label);
        for (const value of values) { const option = el("option", null, value); option.value = value; select.append(option); }
        row.append(select, mainBtn(label, () => save({ action, [field]: select.value }), "", `setup:${action}`));
        options.append(row);
      }
      selectAction(uiText("add_ollama_model"), data.detected, "local", "model");
      selectAction(uiText("choose_orchestrator"), data.ready, "orchestrator", "name");
      const refreshRow = el("div", "acts-row");
      refreshRow.append(ghostBtn(uiText("check_again"), () => paint(), "setup:refresh"));
      options.append(refreshRow);
      block.append(options);
    } catch (e) { output.textContent = e.message; }
  };
  toggleBtn = ghostBtn(uiText("configure_models"), () => {
    const existing = block.querySelector(".provider-options");
    if (existing) { existing.remove(); output.textContent = ""; setExpanded(false); return; }
    return paint();
  }, "setup:open");
  toggleBtn.setAttribute("aria-expanded", "false");
  head.append(
    ghostBtn(uiText("setup_guide"), () => openWelcome(project), "setup:wizard"),
    toggleBtn,
  );
  block.append(head, langGrid, output);
  if (providerSetup && !providerSetup.ready.length) paint(providerSetup);
  return block;
}
function lastChat(p) {                  // el último chat abierto del proyecto, si sigue a la vista; si no, el más reciente
  const list = chatsOf(p), l = store.get("orqLast", {})[p];
  return list.some(s => s.session === l) ? l : list.length ? list[0].session : null;
}
function backToChat(p) { const s = lastChat(p); if (s) openChat(p, s); else newChat(p); }
function newChat(project) { openChat(project || (view && view.project) || "general", newSessionName()); $("prompt").focus(); }

function renderAll(scroll) {
  if (!S) return;
  renderSide(); renderTop();
  const chat = view.kind === "chat";
  $("v-chat").style.display = chat ? "contents" : "none";
  $("v-page").hidden = chat;
  $("composer").hidden = view.kind === "welcome";
  $("hint").hidden = view.kind === "welcome";
  if (chat) { renderOrrery(); renderLog(scroll); } else renderPage();
  renderPanel(); paintModels(); clock();
}

/* =====================================================================================================
   Barra lateral: proyectos y chats, búsqueda, diales de cuota
   ===================================================================================================== */
function keepFocus(box, build) {         // rehace un contenedor sin perder el foco (se reencuentra por data-k)
  const a = document.activeElement, k = a && box.contains(a) ? a.dataset.k : null;
  build();
  if (k) { const n = [...box.querySelectorAll("[data-k]")].find(x => x.dataset.k === k); if (n) n.focus({ preventScroll: true }); }
}
function projects() {
  const out = [];
  for (const s of sessions) if (!out.includes(s.project)) out.push(s.project);
  for (const p of store.get("orqProjects", [])) if (!out.includes(p)) out.push(p);
  if (view && view.project && !out.includes(view.project)) out.unshift(view.project);
  return out;
}
const liveSession = (p, s) => S.tasks.some(t => t.project === p && t.session === s && LIVE.includes(t.status));
const hiddenOf = (p, estado) => sessions.filter(s => s.project === p && s.estado === estado).sort((a, b) => b.last - a.last);
function chatsOf(p) {
  return sessions.filter(s => s.project === p && !s.estado).sort((a, b) => (b.pinned ? 1 : 0) - (a.pinned ? 1 : 0) || b.last - a.last);
}
function renderSide() {               // un proyecto nuevo a medio escribir no se pisa con el sondeo
  if (!$("tree").querySelector("input.pname")) keepFocus($("tree"), buildTree);
  paintDials();
}
function buildTree() {
  const nav = $("tree"); nav.textContent = "";
  nav.append(el("h2", null, uiText("projects")));
  for (const p of projects()) {
    const box = el("div", "proj"), cur = view.project === p, list = chatsOf(p);
    const b = el("button", "pb" + (cur ? " cur" : "")); b.type = "button"; b.dataset.k = "p:" + p;
    const o = icon("o-proj", "o"); o.style.color = projColor(p);
    b.append(o, el("span", null, p), el("span", "n", String(list.length || "")));
    b.title = uiText("open_project", { project: p });
    b.onclick = () => lastChat(p) ? openChat(p, lastChat(p)) : openHome(p);     // D46: un clic entra; las opciones, en «⋯»
    const row = el("div", "prow"); row.append(b, wheel("pw:" + p, uiText("project_options", { project: p }), () => projectItems(p))); box.append(row);
    if (cur) {
      const ul = el("ul", "chats");
      const sel = view.kind === "chat" ? view.session : null;
      let shown = list.slice(0, 4);
      if (sel && !shown.some(s => s.session === sel)) {      // el chat abierto siempre está a la vista
        const open = list.find(s => s.session === sel) || { project: p, session: sel, title: null, n: 0 };
        shown = [open, ...shown.slice(0, 3)];
      }
      for (const s of shown) {
        const li = el("li"), cb = el("button"); cb.type = "button"; cb.dataset.k = `s:${p}/${s.session}`;
        cb.append(el("span", null, s.title || (s.n ? s.session : uiText("new_chat"))));
        cb.title = s.title && s.title !== s.session ? `${s.title} (${s.session})` : s.session;
        if (s.session === sel) cb.setAttribute("aria-current", "page");
        if (liveSession(p, s.session)) { const i = el("i", "live"); i.title = uiText("active_model"); cb.append(i); }
        else if (s.pinned) cb.append(el("span", "pinmark", uiText("pinned")));
        cb.onclick = () => openChat(p, s.session);
        li.append(cb);
        if (chatItems(p, s).length) li.append(wheel(`sw:${p}/${s.session}`, uiText("chat_options"), () => chatItems(p, s)));
        ul.append(li);
      }
      if (list.length > shown.length) {
        const li = el("li"), mb = el("button", "more"); mb.type = "button"; mb.dataset.k = "more:" + p;
        mb.append(el("span", null, uiText("all_project_chats", { count: list.length }))); mb.onclick = () => openHome(p); li.append(mb); ul.append(li);
      }
      if (shown.length) box.append(ul);
    }
    nav.append(box);
  }
  const np = el("div", "proj"), nb = el("button", "pb newp"); nb.type = "button"; nb.dataset.k = "newproj";
  const o = icon("o-proj", "o"); o.style.color = "var(--faint)"; nb.append(o, el("span", null, uiText("new_project")));
  nb.onclick = () => {
    const inp = el("input", "pname"); inp.placeholder = uiText("project_name"); inp.setAttribute("aria-label", uiText("new_project_name"));
    inp.maxLength = 60; np.append(inp); nb.hidden = true; inp.focus();
    let closed = false;
    const done = ok => { if (closed) return; closed = true; const v = inp.value.trim(); inp.remove(); nb.hidden = false;
      if (!ok || !v) return;
      if (!NAME_OK.test(v)) { say(uiText("invalid_project_name"), true); return; }
      const list = store.get("orqProjects", []); if (!list.includes(v)) { list.push(v); store.set("orqProjects", list); }
      openHome(v); };
    inp.onkeydown = e => { if (e.key === "Enter") done(true); else if (e.key === "Escape") done(false); };
    inp.onblur = () => done(true);
  };
  np.append(nb); nav.append(np);
}

function dialSvg(value, w, h) {
  const s = sv("svg", { viewBox: "0 0 62 38", "aria-hidden": "true" });
  if (w) { s.style.width = w + "px"; s.style.height = h + "px"; }
  const d = "M6 34 A25 25 0 0 1 56 34";
  if (value == null) { s.append(sv("path", { class: "none", d, fill: "none", stroke: "#6f6754", "stroke-width": 3, "stroke-dasharray": "3 4" })); return s; }
  s.append(sv("path", { class: "track", d, fill: "none", stroke: "#c9a45c2e", "stroke-width": 3 }));
  const v = Math.max(0, Math.min(100, value));
  if (v > 0) s.append(sv("path", { class: "val", d, fill: "none", stroke: isLow(value) ? "#e8735e" : "#c9a45c", "stroke-width": 3,
    "stroke-linecap": "round", pathLength: "100", "stroke-dasharray": `${v} 100` }));
  return s;
}
const remaining = p => (p.windows || []).length ? Math.min(...p.windows.map(w => w.remaining)) : null;
const isLow = r => r != null && r <= 10;
function commercial() {
  const order = ["claude", "codex", "agy"];
  return S.providers.filter(p => p.commercial && p.installed)
    .sort((a, b) => ((order.indexOf(a.name) + 1) || 9) - ((order.indexOf(b.name) + 1) || 9));
}
function paintDials() {
  const box = $("dials"); box.textContent = "";
  const list = commercial().slice(0, 3);
  for (const p of list) {
    const r = remaining(p), d = el("div", "dial" + (isLow(r) ? " low" : ""));
    d.append(dialSvg(r), el("b", null, r == null ? "—" : `${Math.round(r)} %`), el("span", null, nice(p.name)));
    box.append(d);
  }
  box.hidden = !list.length;
  box.title = uiText("remaining_quotas_tooltip");
}

/* búsqueda en los chats: el texto se escribe; el resultado se elige */
let searchTimer = null;
$("q").addEventListener("input", () => {
  clearTimeout(searchTimer);
  const q = $("q").value.trim(), box = $("results");
  if (q.length < 2) { box.hidden = true; $("tree").hidden = false; return; }
  searchTimer = setTimeout(async () => {
    const [code, hits] = await api("/api/search?q=" + encodeURIComponent(q));
    box.textContent = ""; box.hidden = false; $("tree").hidden = true;
    if (code !== 200 || !Array.isArray(hits)) { box.append(el("div", "none", (hits && hits.error) || uiText("search_error"))); return; }
    if (!hits.length) { box.append(el("div", "none", uiText("no_results"))); return; }
    for (const h of hits.slice(0, 30)) {
      const b = el("button"); b.type = "button";
      b.append(el("span", "ti", (sessions.find(s => s.project === h.project && s.session === h.session) || {}).title || h.session),
        el("span", "su", `${h.project} · ${h.fragmento || h.campo || ""}`));
      b.onclick = () => { clearSearch(); openChat(h.project, h.session); };
      box.append(b);
    }
  }, 250);
});
function clearSearch() { clearTimeout(searchTimer); $("q").value = ""; $("results").hidden = true; $("tree").hidden = false; }
$("q").addEventListener("keydown", e => { if (e.key === "Escape") { e.stopPropagation(); clearSearch(); } });

/* =====================================================================================================
   Cabecera
   ===================================================================================================== */
const curSession = () => sessions.find(s => s.project === view.project && s.session === view.session) || {};
function planOf(list) {            // último plan del chat y el estado de sus pasos (de las tareas que lanzó)
  const plans = list.filter(t => t.kind === "plan");
  if (!plans.length) return null;
  const p = plans[plans.length - 1], pasos = ((p.orq || {}).plan || {}).pasos || [];
  const after = list.filter(t => t.created_at >= p.created_at && t.kind !== "plan");
  const steps = pasos.map(s => {
    const runs = after.filter(t => t.objective === s.tarea);
    const t = runs[runs.length - 1] || null;
    return { ...s, task: t, state: !s.valido ? "bad" : !t ? "wait" : LIVE.includes(t.status) ? "on" : DONE.includes(t.status) ? "ok" : "bad" };
  });
  const started = steps.filter(s => s.task).map(s => s.task.created_at);
  return { task: p, steps, approvedAt: started.length ? Math.min(...started) : null,
    live: LIVE.includes(p.status), valid: steps.filter(s => s.valido).length };
}
function chatStatus() {
  const pl = planOf(turns);
  if (pl && pl.live) return uiText("preparing_plan");
  if (pl && pl.approvedAt) {
    const on = pl.steps.findIndex(s => s.state === "on");
    if (on >= 0) return uiText("plan_at_step", { step: on + 1, total: pl.steps.length });
    const left = pl.steps.filter(s => s.valido && s.state === "wait").length;
    if (left && pl.steps.some(s => s.state === "ok")) return uiText(left === 1 ? "plan_steps_left_one" : "plan_steps_left_other", { count: left });
  }
  const live = [...new Set(turns.flatMap(t => t.attempts.filter(a => LIVE.includes(a.status)).map(a => nice(a.provider))))];
  if (live.length) return live.length > 1
    ? uiText("providers_working_other", { providers: live.join(uiText("list_and")) })
    : uiText("providers_working_one", { provider: live[0] });
  if (pl && !pl.approvedAt && pl.valid) return uiText("plan_waits_approval");
  return turns.length ? uiText(turns.length === 1 ? "turns_one" : "turns_other", { count: turns.length }) : uiText("status_new_chat");
}
function renderTop() {
  if ($("title").querySelector("input")) return;          // se está renombrando: no pisar
  const n = chatsOf(view.project).length;
  if (view.kind === "chat") {
    const s = curSession();
    $("title").textContent = s.title || (s.n ? view.session : uiText("new_chat"));
    $("title").title = view.session;
    $("where").textContent = `${view.project}, ${chatStatus()}`;
  } else if (view.kind === "home") {
    $("title").textContent = view.project; $("title").title = "";
    $("where").textContent = uiText(n === 1 ? "project_chats_one" : "project_chats_other", { count: n });
  } else if (view.kind === "welcome") {
    $("title").textContent = uiText("welcome_title"); $("title").title = "";
    $("where").textContent = uiText("welcome_where");
  } else {
    $("title").textContent = uiText("settings"); $("title").title = "";
    $("where").textContent = uiText("of_project", { project: view.project });
  }
  $("moreBtn").hidden = view.kind !== "chat" || !curSession().n;
  const away = view.kind !== "chat", hb = $("homeBtn");      // fuera del chat, el mismo botón vuelve al planetario
  hb.textContent = ""; hb.append(icon(away ? "o-proj" : "i-proj"), away ? uiText("back_to_chat") : uiText("project"));
  hb.title = away ? uiText("back_to_project_chat") : uiText("project_home_title", { project: view.project });
  document.title = view.kind === "chat" ? `${$("title").textContent} · Synodia` : `${view.project} · Synodia`;
}
$("homeBtn").onclick = () => view.kind === "chat" ? openHome(view.project) : backToChat(view.project);

/* menú «⋯» del chat: renombrar, fijar, exportar, vista clásica */
$("moreBtn").onclick = e => {
  e.stopPropagation();
  const m = $("moreMenu"), open = m.hidden; hideMenus();
  if (!open) return;
  m.textContent = "";
  fillMenu(m, [...chatItems(view.project, curSession()), "-", { label: uiText("open_classic_view"), fn: () => { location.href = "/clasica"; } }]);
  m.hidden = false; $("moreBtn").setAttribute("aria-expanded", "true");
  const first = m.querySelector("button"); if (first) first.focus();
};
/* ruedas de opciones: el mismo menú flotante para proyectos y chats, en la barra y en la cabecera (D44) */
let ctxAnchor = null;
function menuKeyNav(m, e) {
  const btns = [...m.querySelectorAll("button:not(:disabled)")];
  if (!btns.length) return;
  const idx = btns.indexOf(document.activeElement);
  if (e.key === "ArrowDown") { e.preventDefault(); btns[(idx + 1) % btns.length].focus(); }
  else if (e.key === "ArrowUp") { e.preventDefault(); btns[(idx - 1 + btns.length) % btns.length].focus(); }
  else if (e.key === "Home") { e.preventDefault(); btns[0].focus(); }
  else if (e.key === "End") { e.preventDefault(); btns[btns.length - 1].focus(); }
}
$("ctx").addEventListener("keydown", e => menuKeyNav($("ctx"), e));
$("moreMenu").addEventListener("keydown", e => menuKeyNav($("moreMenu"), e));
function fillMenu(m, items) {
  for (const it of items) {
    if (it === "-") { m.append(el("hr")); continue; }
    const b = el("button", "mitem" + (it.bad ? " bad" : "")); b.type = "button"; b.setAttribute("role", "menuitem");
    b.append(el("span", null, it.label)); if (it.hint) b.append(el("span", "mh", it.hint));
    b.onclick = e => { e.stopPropagation(); hideMenus(); it.fn(); }; m.append(b);
  }
}
function wheel(k, label, items) {
  const b = el("button", "wheel"); b.type = "button"; b.dataset.k = k; b.title = label; b.setAttribute("aria-label", label);
  b.setAttribute("aria-haspopup", "true"); b.setAttribute("aria-expanded", "false"); b.append(icon("i-dots"));
  b.onclick = e => { e.stopPropagation(); ctxMenu(b, items()); };
  return b;
}
function ctxMenu(anchor, items) {
  const m = $("ctx"), again = !m.hidden && ctxAnchor === anchor; hideMenus();
  if (again || !items || !items.length) return;
  m.textContent = ""; fillMenu(m, items); m.hidden = false; ctxAnchor = anchor; anchor.setAttribute("aria-expanded", "true");
  const r = anchor.getBoundingClientRect(), w = m.offsetWidth, h = m.offsetHeight;
  const x = r.left + w + 8 <= innerWidth ? r.left : r.right - w;      // a la derecha del botón si cabe
  m.style.left = Math.max(8, Math.min(innerWidth - w - 8, x)) + "px";
  m.style.top = (r.bottom + h + 8 > innerHeight ? Math.max(8, r.top - h - 6) : r.bottom + 6) + "px";
  const first = m.querySelector("button"); if (first) first.focus();
}
function chatItems(p, s) {
  const here = view.kind === "chat" && view.project === p && view.session === s.session, out = [];
  if (!here) out.push({ label: uiText("open"), fn: () => openChat(p, s.session) });
  if (s.n) out.push({ label: uiText("rename"), fn: () => { if (!here) openChat(p, s.session); startRename(); } },
    { label: s.pinned ? uiText("unpin") : uiText("pin_top"), fn: () => chatSet(p, s.session, { pinned: !s.pinned }) },
    { label: uiText("export_markdown"), fn: () => exportChat(p, s.session) },
    { label: uiText("fork"), hint: uiText("fork_hint"), fn: async () => {
      const last = (here ? turns : []).slice(-1)[0];
      if (!last) { openChat(p, s.session); say(uiText("fork_from_turn_hint")); return; }
      branchHere(last); } },
    "-",
    { label: uiText("archive"), hint: uiText("archive_hint"), fn: () => chatState(p, s, "archivado") },
    { label: uiText("delete"), hint: uiText("delete_hint"), bad: true, fn: () => chatState(p, s, "eliminado") });
  return out;
}
function projectItems(p) {
  const arch = hiddenOf(p, "archivado").length, bin = hiddenOf(p, "eliminado").length;
  return [{ label: uiText("new_chat"), hint: "Alt N", fn: () => newChat(p) },
    { label: uiText("project_home"), hint: uiText("project_home_hint"), fn: () => openHome(p) },
    { label: uiText("change_orchestrator_short"), fn: () => { openHome(p); setTimeout(() => orchMenu($("crewOrch") || $("homeBtn"), p), 0); } },
    { label: uiText("project_settings_short"), hint: "Ctrl ,", fn: () => openSettings(p) },
    ...(arch || bin ? ["-", { label: uiText("archived_and_trash", { count: arch + bin }), fn: () => openHome(p) }] : [])];
}
async function chatSet(p, s, body) {
  const [c, r] = await api("/api/chat", Object.assign({ project: p, session: s }, body));
  if (c !== 200) { showErr(r); return false; }
  await refresh(); return true;
}
async function chatState(p, s, estado) {
  const here = view.kind === "chat" && view.project === p && view.session === s.session;
  if (!(await chatSet(p, s.session, { estado }))) return;
  if (here) backToChat(p);
  const name = s.title || s.session;
  say(estado === "eliminado" ? uiText("chat_trashed", { name })
    : estado === "archivado" ? uiText("chat_archived", { name }) : uiText("chat_restored", { name }));
}
function startRename() {
  const h = $("title"), inp = el("input", "rename"); inp.value = h.textContent; inp.maxLength = 120;
  inp.setAttribute("aria-label", uiText("chat_title_label")); h.textContent = ""; h.append(inp); inp.focus(); inp.select();
  let done = false;
  const finish = async ok => {
    if (done) return; done = true;
    const v = inp.value.trim(); inp.remove();
    if (ok && v) { const [c, r] = await api("/api/chat", { project: view.project, session: view.session, title: v });
      if (c !== 200) showErr(r); else await refresh(); }
    renderTop();
  };
  inp.onkeydown = e => { if (e.key === "Enter") finish(true); else if (e.key === "Escape") { e.stopPropagation(); finish(false); } };
  inp.onblur = () => finish(true);
}
async function exportChat(p = view.project, s = view.session) {
  const resp = await fetch(`/api/export?project=${encodeURIComponent(p)}&session=${encodeURIComponent(s)}`,
    { headers: { "X-Synodia-Token": TOKEN } });
  if (!resp.ok) { say(uiText("export_failed", { status: resp.status }), true); return; }
  const url = URL.createObjectURL(await resp.blob()), a = el("a");
  a.href = url; a.download = `${p}-${s}.md`.replace(/[^\w.-]+/g, "_");
  document.body.append(a); a.click(); a.remove(); URL.revokeObjectURL(url);
}

/* =====================================================================================================
   El planetario: núcleo; órbita interior = orquesta; media = ejecutan; exterior = local.
   Hilo de latón = terminado; cian discontinuo = trabajando. Se dibuja solo cuando cambian los datos.
   ===================================================================================================== */
const ORBITS = [{ rx: 92, ry: 40, ang: [-131, 49, -40, 140] },
  { rx: 190, ry: 78, ang: [-27, 143, 33, -153, 100, -100] },
  { rx: 290, ry: 104, ang: [22, -158, 160, -22, 62, -118] }];
function crewOf(project) {
  const d = settingsCache[project];
  return d ? d.orquestacion : { cadena: [], ejecutores: [] };
}
function planets() {
  const crew = crewOf(view.project), prov = n => S.providers.find(p => p.name === n) || { name: n, commercial: !/^(ollama|qwen|gpt-oss|strata|fake)/.test(n) };
  const pl = planOf(turns), stepOf = {};
  if (pl) for (const s of pl.steps) if (s.task) stepOf[s.task.id] = s.n;
  const by = {};
  for (const t of turns) for (const a of t.attempts) {
    const x = by[a.provider] || (by[a.provider] = { name: a.provider, atts: [], plan: false });
    x.atts.push({ ...a, kind: t.kind, step: stepOf[t.id], at: t.created_at });
    if (t.kind === "plan") x.plan = true;
  }
  const orch = crew.cadena[0];
  const names = [...new Set([orch, ...Object.keys(by), ...crew.ejecutores].filter(Boolean))];
  const out = [];
  for (const n of names) {
    const p = prov(n), x = by[n] || { atts: [], plan: false };
    if (!x.atts.length && !p.installed && !(S.providers.some(q => q.name === n))) continue;
    const ring = n === orch || x.plan ? 0 : p.commercial ? 1 : 2;
    const last = x.atts[x.atts.length - 1];
    const state = !last ? "idle" : LIVE.includes(last.status) ? "on" : DONE.includes(last.status) ? "ok" : "bad";
    let sub;
    if (state === "on") sub = last.step ? uiText("planet_step_working", { step: last.step }) : last.kind === "plan" ? uiText("planet_planning") : uiText("working");
    else if (state === "ok") sub = last.kind === "plan" ? uiText("planet_planned") : last.step ? uiText("planet_step_done", { step: last.step })
      : last.kind === "agent" ? uiText("planet_worked_copy") : uiText(x.atts.length === 1 ? "answers_one" : "answers_other", { count: x.atts.length });
    else if (state === "bad") sub = QUOTA.includes(last.status) ? uiText("out_of_quota") : last.status === "cancelled" ? uiText("stopped") : uiText("failed_short");
    else {
      const waiting = pl && pl.steps.some(s => s.ejecutor === n && s.valido && s.state === "wait");
      sub = waiting ? uiText("waiting") : ring === 0 ? uiText("orchestrates") : uiText("free");
    }
    if (state === "idle" && isLow(remaining(p))) sub = uiText("low_quota");
    out.push({ name: n, ring, state, sub, orch: ring === 0, p });
  }
  if (!out.some(x => x.ring === 2) && S.providers.some(p => !p.commercial && p.installed))
    out.push({ name: "local", ring: 2, state: "free", sub: uiText("local_free"), ghost: true });
  return out;
}
let skyCache = null;
function skyEl() {                     // fondo fijo: un resplandor tenue en el núcleo y estrellas quietas (se calcula una vez)
  if (skyCache) return skyCache.cloneNode(true);
  const g = sv("g", { "aria-hidden": "true" }), defs = sv("defs"), rg = sv("radialGradient", { id: "coreGlow" });
  rg.append(sv("stop", { offset: "0", "stop-color": "#f0b046", "stop-opacity": ".16" }), sv("stop", { offset: ".55", "stop-color": "#c9a45c", "stop-opacity": ".05" }),
    sv("stop", { offset: "1", "stop-color": "#c9a45c", "stop-opacity": "0" }));
  defs.append(rg); g.append(defs, sv("ellipse", { cx: 380, cy: 118, rx: 300, ry: 112, fill: "url(#coreGlow)" }));
  let seed = 7;
  const rnd = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  for (let i = 0; i < 70; i++) {
    const x = rnd() * 760, y = rnd() * 230, r = rnd() < .85 ? .6 : 1.1;
    g.append(sv("circle", { class: "star", cx: x.toFixed(1), cy: y.toFixed(1), r, "fill-opacity": (.12 + rnd() * .35).toFixed(2) }));
  }
  skyCache = g; return g.cloneNode(true);
}
function renderOrrery() {
  const svg = $("sky"); svg.textContent = "";
  const folded = store.get("orqFold", false);
  $("orrery").classList.toggle("folded", folded);
  $("fold").setAttribute("aria-pressed", String(folded));
  const foldLabel = folded ? uiText("unfold_planetarium") : uiText("fold_planetarium");
  $("fold").title = foldLabel;
  $("fold").setAttribute("aria-label", foldLabel);
  const list = planets();
  const working = list.filter(x => x.state === "on").map(x => nice(x.name));
  $("fsum").hidden = !folded;
  $("fsum").textContent = working.length ? uiText("working_summary", { providers: working.join(", ") }) : uiText("idle");
  $("orrery").classList.toggle("working", working.length > 0);   // el movimiento continuo, solo mientras alguien trabaja
  svg.append(skyEl());
  const g = sv("g", { transform: "translate(380 118)" });
  ORBITS.forEach((o, i) => g.append(sv("ellipse", { class: "ring" + (i === 1 ? " ticks" : ""), rx: o.rx, ry: o.ry })));
  g.append(sv("text", { class: "k", x: 96, y: -30 }, uiText("orchestrates")), sv("text", { class: "k", x: 176, y: -60 }, uiText("executors")),
    sv("text", { class: "k", x: 262, y: -80 }, uiText("local_label")));
  const used = [0, 0, 0], pos = [];
  for (const x of list) {
    const o = ORBITS[x.ring], a = o.ang[used[x.ring]++ % o.ang.length] * Math.PI / 180;
    pos.push({ x, px: Math.round(o.rx * Math.cos(a)), py: Math.round(o.ry * Math.sin(a)) });
  }
  for (const { x, px, py } of pos) {                     // hilos primero: el núcleo y los planetas van encima
    if (x.state === "on") g.append(sv("line", { class: "flow", x1: 0, y1: 0, x2: px, y2: py, stroke: "#5ad2c6", "stroke-width": 1.6, "stroke-dasharray": "5 4" }));
    else if (x.state === "ok") g.append(sv("line", { x1: 0, y1: 0, x2: px, y2: py, stroke: x.orch ? "#f0b046" : "#c9a45c", "stroke-opacity": x.orch ? .5 : .75 }));
    else if (x.state === "bad") g.append(sv("line", { x1: 0, y1: 0, x2: px, y2: py, stroke: "#e8735e", "stroke-opacity": .45, "stroke-dasharray": "2 4" }));
  }
  const core = sv("g", { class: "core", tabindex: "0", role: "button", "aria-label": uiText("chat_summary") });
  core.append(sv("circle", { r: 30, fill: "transparent" }), sv("circle", { r: 18, fill: "none", stroke: "#e8e1d2", "stroke-width": 3.5 }),
    sv("circle", { r: 6.5, fill: "#e8e1d2" }), sv("circle", { cx: 12.7, cy: -12.7, r: 6, fill: "#f0b046" }),
    sv("title", null, uiText("chat_summary_details")));
  core.onclick = () => openThreads(null);                 // D46: el núcleo es el chat entero
  core.onkeydown = e => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); openThreads(null); } };
  g.append(core);
  for (const { x, px, py } of pos) {
    const pg = sv("g", { class: "planet", tabindex: "0", role: "button" });
    const r = x.ghost ? 5 : x.orch ? 9 : x.state === "idle" ? 5 : 8;
    if (x.ghost) pg.append(sv("circle", { cx: px, cy: py, r, fill: "none", stroke: "#6f6754", "stroke-dasharray": "2 2" }));
    else if (x.state === "on") pg.append(sv("circle", { cx: px, cy: py, r, fill: "#5ad2c6" }),
      sv("circle", { class: "halo", cx: px, cy: py, r: 15, fill: "none", stroke: "#5ad2c6", "stroke-opacity": .35 }));
    else if (x.state === "ok") pg.append(sv("circle", { cx: px, cy: py, r, fill: x.orch ? "#f0b046" : "#c9a45c" }));
    else if (x.state === "bad") pg.append(sv("circle", { cx: px, cy: py, r, fill: "none", stroke: "#e8735e" }));
    else pg.append(sv("circle", { cx: px, cy: py, r, fill: x.orch ? "#f0b04633" : "none", stroke: x.orch ? "#f0b046" : "#a89a7c" }));
    // cerca de los bordes la etiqueta va debajo y centrada, para no salirse del instrumento
    const edge = Math.abs(px) > 230, left = px < 0;
    const lx = edge ? px : left ? px - r - 8 : px + r + 8, anchor = edge ? "middle" : left ? "end" : "start";
    const ly = edge ? Math.min(84, py + r + 14) : Math.max(-104, Math.min(96, py - 2));
    if (!x.ghost) pg.append(sv("text", { class: "lbl", x: lx, y: ly, "text-anchor": anchor }, nice(x.name)));
    pg.append(sv("text", { class: "sub", x: lx, y: x.ghost ? ly : ly + 14, "text-anchor": anchor }, x.sub));
    const role = x.ghost ? uiText("local_models_no_quota") : x.orch ? uiText("orchestrates") : x.ring === 1 ? uiText("executes") : uiText("local_no_quota");
    const rem = x.p ? remaining(x.p) : null;
    const pLabel = `${x.ghost ? uiText("local_title") : nice(x.name)} · ${role}${rem != null ? ` · ${uiText("quota_percent_inline", { remaining: Math.round(rem) })}` : ""} · ${x.sub}`;
    pg.setAttribute("aria-label", pLabel);
    pg.append(sv("title", null, pLabel));
    const show = () => x.ghost ? openPanel("cuotas") : openThreads(x.name);       // D44: el planeta abre sus hilos
    pg.onclick = show;
    pg.onkeydown = e => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); show(); } };
    g.append(pg);
  }
  svg.append(g);
  const orch = crewOf(view.project).cadena[0], ob = $("orchBtn");
  ob.textContent = ""; ob.append(el("span", "k", uiText("orchestrator")), orch ? nice(orch) : uiText("none"), icon("i-down"));
  ob.title = uiText("change_orchestrator");
}
$("orchBtn").onclick = e => { e.stopPropagation(); orchMenu($("orchBtn"), view.project); };
function orchMenu(anchor, p) {             // quién orquesta, en un clic; el resto de la cadena queda como relevo
  const s = settingsCache[p];
  if (!s) { say(uiText("reading_project_settings")); ensureSettings(p, true); return; }
  const cur = s.orquestacion.cadena[0], items = [];
  const info = n => S.providers.find(q => q.name === n) || {};
  const order = [...s.proveedores].sort((a, b) => (b === cur) - (a === cur) || !!info(b).commercial - !!info(a).commercial
    || (remaining(info(b)) ?? -1) - (remaining(info(a)) ?? -1) || nice(a).localeCompare(nice(b)));
  for (const n of order) {
    const pr = info(n), r = remaining(pr);
    if (pr.installed === false && pr.commercial) continue;
    items.push({ label: (n === cur ? "◆ " : "") + nice(n), hint: n === cur ? uiText("orchestrating_now") : pr.commercial ? (r != null ? uiText("quota_percent_inline", { remaining: Math.round(r) }) : uiText("paid")) : uiText("local_no_quota"),
      fn: () => setOrch(p, n) });
  }
  items.push("-", { label: uiText("relay_and_executors"), fn: () => openSettings(p) });
  ctxMenu(anchor, items);
}
async function setOrch(p, n) {
  const s = settingsCache[p], cadena = [n, ...s.orquestacion.cadena.filter(x => x !== n)];
  const [c, x] = await api("/api/settings", { project: p, cadena });
  if (c !== 200) { showErr(x); return; }
  settingsCache[p] = x; renderAll();
  say(cadena.length > 1
    ? uiText("orchestrator_set_with_relay", { provider: nice(n), project: p, relay: cadena.slice(1).map(nice).join(uiText("list_then")) })
    : uiText("orchestrator_set", { provider: nice(n), project: p }));
}
$("fold").onclick = () => { store.set("orqFold", !store.get("orqFold", false)); renderOrrery(); };

/* =====================================================================================================
   El registro del chat: una columna de horas; planes como una pista de pasos
   ===================================================================================================== */
function whenEl(t) {
  const w = el("span", "when");
  if (!today(t)) w.append(el("small", null, dshort(t)));
  w.append(hhmm(t)); return w;
}
function entry(t, cls) { const e = el("div", "entry" + (cls ? " " + cls : "")), body = el("div"); e.append(whenEl(t), body); return [e, body]; }
function byLine(text, color, cost) {
  const b = el("div", "by", text); if (color) b.style.color = color;
  if (cost) b.append(cost);
  return b;
}
function costSpan(atts, title) {
  const tok = tokens(atts), s = atts.reduce((n, a) => n + (a.duration_s || 0), 0);
  const c = el("span", "cost", [tok ? uiText("tokens_count", { count: kfmt(tok) }) : "", s ? dur(s) : ""].filter(Boolean).join(", "));
  if (title) c.title = title; return c;
}
const openAnswerDetails = new Set();
function changeDelta(plus, minus) {
  const counts = el("span", "delta");
  counts.append(el("span", "add", "+" + plus), el("span", "del", "−" + minus));
  return counts;
}
function compareAnswerLines(before, after) {
  const lines = text => text ? text.replace(/\n$/, "").split("\n") : [];
  const old = lines(before), next = lines(after), width = next.length + 1;
  const cells = (old.length + 1) * width;
  if (cells > 250000) return null;                // conserva los bloques originales si la comparación es grande
  const common = new Uint32Array(cells);
  for (let i = old.length - 1; i >= 0; i--) {
    for (let j = next.length - 1; j >= 0; j--) {
      const pos = i * width + j;
      common[pos] = old[i] === next[j] ? common[pos + width + 1] + 1
        : Math.max(common[pos + width], common[pos + 1]);
    }
  }
  const rows = [];
  let i = 0, j = 0, plus = 0, minus = 0;
  while (i < old.length || j < next.length) {
    if (i < old.length && j < next.length && old[i] === next[j]) {
      rows.push([" ", old[i++]]); j++;
    } else if (i < old.length && (j === next.length || common[(i + 1) * width + j] >= common[i * width + j + 1])) {
      rows.push(["−", old[i++]]); minus++;
    } else {
      rows.push(["+", next[j++]]); plus++;
    }
  }
  return { rows, plus, minus };
}
function proposalFold(cls, key, ...label) {
  const card = el("details", `code-fold ${cls}`), heading = el("summary");
  heading.dataset.k = key;
  for (const [index, item] of label.entries()) {
    if (index) heading.append(" ");
    heading.append(item);
  }
  card.open = openAnswerDetails.has(key);
  card.ontoggle = () => {
    if (card.open) openAnswerDetails.add(key);
    else openAnswerDetails.delete(key);
  };
  card.append(heading);
  return card;
}
function proposalFragment(diff, before, after) {
  const content = el("div", "proposal-lines");
  if (!diff.plus && !diff.minus) content.append(el("div", "muted", uiText("fragments_identical")));
  for (const [op, text] of diff.plus || diff.minus ? diff.rows : []) {
    const cls = op === "+" ? "diff-add" : op === "−" ? "diff-del" : "";
    const line = el("div", cls);
    line.append(el("span", "proposal-sign", op), el("span", null, text));
    content.append(line);
  }
  const copies = el("div", "proposal-copy");
  for (const [label, block] of [[uiText("proposal_before"), before], [uiText("proposal_after"), after]]) {
    const button = block.querySelector(".copy");
    if (!button) continue;
    button.setAttribute("aria-label", uiText("copy_fragment", { label }));
    const option = el("span", null, label);
    option.append(button);
    copies.append(option);
  }
  if (copies.childElementCount) content.append(copies);
  return content;
}
/* Fallos conocidos en palabras claras; el texto crudo del proveedor queda plegado como detalle técnico. */
const FAIL_HELP = {
  denied_tool: "fail_denied_tool",
  empty_output: "fail_empty_output",
  rate_limited: "fail_rate_limited",
  auth: "fail_auth",
  admission: "fail_admission",
  policy: "fail_policy",
};
function failHelp(errorClass) {
  const key = FAIL_HELP[errorClass];
  return key ? uiText(key) : "";
}
function failEl(a, fallback = uiText("no_text")) {
  if (!a.error_class) return el("p", "muted", fallback);
  const help = failHelp(a.error_class);
  if (!help) return el("p", "muted", `${a.error_class}: ${(a.error || "").slice(0, 400)}`);
  const box = el("div", "fail");
  box.append(el("p", "muted", help));
  if (a.error) {
    const d = el("details", "tech");
    d.append(el("summary", null, uiText("technical_detail")), el("pre", null, a.error.slice(0, 2000)));
    box.append(d);
  }
  return box;
}
const ANSWER_CHANGE = /^ {0,3}#{1,6}\s+(?:ARCHIVO|CAMBIO)\s*:/im;
function answerProposals(markdown, key) {
  const files = new Map(), blocks = Array.from(markdown.children), consumed = [];
  for (const [i, heading] of blocks.entries()) {
    if (!/^H[1-6]$/.test(heading.tagName)) continue;
    const match = heading.textContent.match(/^(ARCHIVO|CAMBIO)\s*:\s*(\S.*?)\s*$/i);
    if (!match) continue;
    const path = match[2];
    const file = files.get(path) || { entries: [], plus: 0, minus: 0, full: 0, fragments: 0 };
    const [beforeLabel, before, afterLabel, after] = blocks.slice(i + 1, i + 5);
    if (match[1].toUpperCase() === "ARCHIVO") {
      if (!beforeLabel?.classList.contains("codeblock")) continue;
      const text = beforeLabel.querySelector("pre code").textContent;
      const count = text ? text.replace(/\n$/, "").split("\n").length : 0;
      file.entries.push({ node: beforeLabel, label: uiText(count === 1 ? "full_file_lines_one" : "full_file_lines_other", { count }) });
      file.full++;
      consumed.push(heading);
    } else {
      if (!/^Antes\s*:\s*$/i.test(beforeLabel?.textContent) || !/^Despu[ée]s\s*:\s*$/i.test(afterLabel?.textContent)) continue;
      const old = before?.querySelector("pre code"), next = after?.querySelector("pre code");
      if (!old || !next) continue;
      const diff = compareAnswerLines(old.textContent, next.textContent);
      if (!diff) continue;
      file.plus += diff.plus;
      file.minus += diff.minus;
      file.fragments++;
      file.entries.push({ node: proposalFragment(diff, before, after), fragment: file.fragments });
      consumed.push(heading, beforeLabel, before, afterLabel, after);
    }
    files.set(path, file);
  }
  if (!files.size) return null;
  const list = el("div", "proposal-files");
  let plus = 0, minus = 0, complete = 0, fragments = 0;
  for (const [path, file] of files) {
    const label = [el("span", "proposal-path", path)];
    const full = file.entries.find(entry => entry.label);
    if (full) label.push(el("small", "proposal-meta", file.full === 1 ? full.label : uiText("full_files_count", { count: file.full })));
    if (file.fragments) label.push(changeDelta(file.plus, file.minus));
    const card = proposalFold("proposal-file", `${key}:file:${path}`, ...label);
    for (const entry of file.entries) {
      const caption = entry.fragment && file.entries.length > 1 ? uiText("block_of_total", { part: entry.fragment, total: file.fragments })
        : file.entries.length > 1 ? entry.label : "";
      if (caption) card.append(el("div", "proposal-caption", caption));
      card.append(entry.node);
    }
    plus += file.plus;
    minus += file.minus;
    complete += Number(file.full > 0);
    fragments += file.fragments;
    list.append(card);
  }
  const summary = [el("span", null, uiText(files.size === 1 ? "files_count_one" : "files_count_other", { count: files.size }))];
  if (complete) summary.push(el("small", "proposal-meta", uiText(complete === 1 ? "complete_count_one" : "complete_count_other", { count: complete })));
  if (fragments) summary.push(changeDelta(plus, minus));
  const group = proposalFold("proposal-group", `${key}:proposals`, ...summary);
  group.append(list);
  const [anchor, ...rest] = consumed;
  anchor.replaceWith(group);
  for (const node of rest) node.remove();
  return group;
}
function answerEl(text, live, key) {
  const d = window.Md ? Md.render(String(text || ""), {}) : el("div", "md", String(text || ""));
  const proposals = key && !live && ANSWER_CHANGE.test(text) ? answerProposals(d, key) : null;
  d.querySelectorAll(".codeblock").forEach((block, index) => {
    if (proposals?.contains(block)) return;
    const code = block.querySelector("pre code");
    if (!code) return;
    const content = code.textContent, lines = content.split("\n");
    if (lines.at(-1) === "") lines.pop();
    const diff = code.classList.contains("lang-diff") || code.classList.contains("lang-patch") ||
      lines[0]?.startsWith("diff --git ") || lines.some(line => /^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@/.test(line));
    let plus = 0, minus = 0;
    if (diff) {
      code.replaceChildren();
      let inHunk = false;
      for (const [i, line] of lines.entries()) {
        if (line.startsWith("diff --git ")) inHunk = false;
        if (line.startsWith("@@ ")) inHunk = true;
        const op = !inHunk && /^(?:\+\+\+|---)(?: |\t)/.test(line) ? "" : line[0];
        const cls = op === "+" ? "diff-add" : op === "-" ? "diff-del" : "";
        if (cls === "diff-add") plus++;
        if (cls === "diff-del") minus++;
        code.append(el("span", cls, line));
        if (i + 1 < lines.length || content.endsWith("\n")) code.append("\n");
      }
    }
    if (!key) return;
    const id = `${key}:code:${index}`, detail = el("details", "code-fold"), label = el("summary");
    label.dataset.k = id;
    label.append(diff ? `${uiText("diff_label")} ` : uiText(lines.length === 1 ? "code_lines_one" : "code_lines_other", { count: lines.length }));
    if (diff) label.append(changeDelta(plus, minus));
    detail.open = openAnswerDetails.has(id);
    detail.ontoggle = () => {
      if (detail.open) openAnswerDetails.add(id);
      else openAnswerDetails.delete(id);
    };
    block.replaceWith(detail);
    detail.append(label, block);
  });
  if (live) d.append(el("span", "cursor", " ▍"));
  return d;
}
function openComparison(tid) { openPanel("cambios", tid); $("close").focus(); }
const isStreaming = a => Object.hasOwn(liveStreaming, a.id)
  ? liveStreaming[a.id]
  : !(a.provider === "agy" || a.provider === "agy-claude");
function liveStatusText(kind, status, streaming, hasText) {
  if (status === "queued") return uiText("progress_status_queued");
  if (kind === "plan") return streaming === false ? uiText("progress_status_waiting_full") : uiText("progress_status_planning");
  if (kind === "agent") return uiText("progress_status_agent");
  if (hasText) return uiText("progress_status_streaming");
  return streaming === false ? uiText("progress_status_waiting_full") : uiText("progress_status_waiting");
}
function liveBox(aid, tid, text, streaming = true, kind = "ask") {
  const b = text
    ? answerEl(text, true, aid)
    : el("div", "md lp-wait", streaming === false ? uiText("progress_status_waiting_full") : uiText("thinking"));
  b.dataset.stream = aid; b.dataset.task = tid; b.dataset.streamKind = kind;
  return b;
}
function agentEventBox(aid, tid, eventText) {
  const b = el("p", eventText ? "lp-act" : "lp-wait",
    eventText ? uiText("progress_activity_label", { event: eventText }) : uiText("progress_status_agent"));
  b.dataset.agentStream = aid; b.dataset.task = tid;
  return b;
}
function progressBar({ provider = "", aid = "", tid = "", start = null, status = "running", text = "", streaming = true, step = 0, total = 0, kind = "ask", compact = false, activity = "" }) {
  const box = el("div", "live-prog" + (compact ? " compact" : ""));
  box.setAttribute("role", "status");
  box.dataset.progKind = kind;
  if (aid) box.dataset.progAid = aid;
  const head = el("div", "lp-head");
  const dot = el("span", "lp-dot");
  dot.setAttribute("aria-hidden", "true");
  head.append(dot);
  if (!compact && provider) head.append(el("span", "lp-who", provider));
  if (step > 0 && total > 0) head.append(el("span", "lp-step", uiText("progress_status_step", { step, total })));
  const stEl = el("span", "lp-state", liveStatusText(kind, status, streaming, Boolean(text)));
  stEl.setAttribute("aria-live", "polite");
  head.append(stEl);
  const timer = elapsedEl(start);
  timer.setAttribute("aria-live", "off");
  head.append(timer);
  box.append(head);
  const body = el("div", "lp-body");
  if (kind === "agent") body.append(agentEventBox(aid, tid, activity));
  else body.append(liveBox(aid, tid, text, streaming, kind));
  box.append(body);
  return box;
}
function elapsedEl(start) {
  const e = el("span", "cost elapsed");
  if (start) { e.dataset.start = start; e.textContent = dur(secs(start)); } else e.textContent = uiText("queued");
  return e;
}
const startOf = a => ((S && S.attempts.find(x => x.id === a.id)) || {}).started_at;
function orqTitle(t) {                // qué decidió Synodia: en la ayuda emergente del coste, no en el texto
  const o = t.orq || {}, ms = o.models || {}, parts = [];
  parts.push(t.attempts.map(a => nice(a.provider) + (a.model || (ms[a.provider] || {}).model ? ` (${a.model || ms[a.provider].model})` : "")).join(" + "));
  if (o.route && o.route.length) { const r = o.route.filter(x => String(x).startsWith("elegido")); if (r.length) parts.push(uiText("orq_by_rule", { rules: r.join("; ") })); }
  const h = o.session_history;
  if (h && h.tasks && h.tasks.length) parts.push(uiText("orq_history", { budget: h.presupuesto ? " " + h.presupuesto : "", count: h.tasks.length, tokens: Math.round((h.chars || 0) / 4) }));
  if (o.memory) parts.push(uiText("orq_memory", { project: o.memory.project }));
  if (o.selection) parts.push(uiText("orq_context", { count: o.selection.chosen }));
  parts.push(uiText("orq_data", { data: o.data || "?" })); if (o.effort) parts.push(uiText("orq_effort", { effort: o.effort }));
  let i = 0, out = 0, c = 0; for (const a of t.attempts) { const u = a.usage || {}; i += u.input_total || 0; out += u.output || 0; c += u.input_cached || 0; }
  parts.push(c ? uiText("orq_io_cached", { input: kfmt(i), cached: kfmt(c), output: kfmt(out) }) : uiText("orq_io", { input: kfmt(i), output: kfmt(out) }));
  return parts.join(" · ");
}
const ghostBtn = (label, fn, key) => { const b = el("button", "ghost", label); b.type = "button"; if (key) b.dataset.k = key;
  b.onclick = async () => { b.disabled = true; try { await fn(); } catch (e) { showErr({ error: String(e.message || e) }); } finally { b.disabled = false; } };
  return b; };
const mainBtn = (label, fn, cls, key) => { const b = ghostBtn(label, fn, key); b.className = "btn" + (cls ? " " + cls : ""); return b; };
const agentHead = s => String(s || "").split("\n\nPlan aprobado:")[0];

let seen = new Set(), seenKey = null;
function renderLog(scroll) {
  const box = $("scroll"), log = $("log");
  const keep = box.scrollHeight - box.scrollTop - box.clientHeight < 80;
  const nodes = [];
  const pl = planOf(turns), stepTask = {};
  if (pl) for (const s of pl.steps) if (s.task) stepTask[s.task.id] = { ...s, total: pl.steps.length };
  turns.forEach((t, i) => nodes.push(...turnEls(t, i + 1, stepTask[t.id], pl)));
  const keys = n => [n.dataset.tid, n.dataset.aid].filter(Boolean);
  if (seenKey !== turnsKey) { seenKey = turnsKey; seen = new Set(nodes.flatMap(keys)); }   // al abrir un chat, nada entra animado
  for (const n of nodes) if (keys(n).some(k => !seen.has(k))) n.classList.add("fresh");
  for (const n of nodes) keys(n).forEach(k => seen.add(k));
  if (!nodes.length) nodes.push(el("p", "empty", turnsKey ? uiText("empty_chat")
    : uiText("new_empty_chat")));
  keepFocus(log, () => { log.textContent = ""; log.append(...nodes); });
  if (scroll || keep) box.scrollTop = box.scrollHeight;
  if (!streamTimer && document.querySelector("[data-stream], [data-agent-stream]")) streamTick();
}
function turnEls(t, n, step, pl) {
  const out = [], o = t.orq || {}, live = LIVE.includes(t.status);
  if (!step && !o.automatic_audit) { // los pasos de un plan no los escribió el usuario: solo se ve su resultado
    const [e, b] = entry(t.created_at, "you");
    const by = byLine(uiText("you"));
    if (t.kind === "plan") by.append(el("span", "tag", uiText("tag_plan_request")));
    if (t.kind === "agent") by.append(el("span", "tag", changesCache[t.id] && changesCache[t.id].folder ? uiText("tag_to_agent_in", { folder: baseName(changesCache[t.id].folder) }) : uiText("tag_to_agent")));
    if (t.from_session) by.append(el("span", "tag", uiText("tag_from_session", { session: t.from_session })));
    b.append(by, el("div", "body", t.kind === "agent" ? agentHead(t.objective) : t.objective));
    out.push(e);
  }
  const consilio = t.kind !== "plan" && t.kind !== "agent" && t.attempts.length > 1 && !step;
  if (t.kind === "plan") out.push(planEntry(t, pl && pl.task.id === t.id ? pl : null));
  else if (t.kind === "agent") out.push(agentEntry(t));
  else if (consilio) out.push(consilioEntry(t));      // D46: varios a la vez, en tarjetas
  else for (const a of t.attempts) out.push(answerEntry(t, a, step));
  const acts = turnActs(t, n, step);
  if (acts && out.length) out.at(-1).lastChild.append(acts);
  const verdictOnCard = consilio && o.verdict === "aceptada" && t.attempts.some(a =>
    o.attempt_verdicts?.[a.id]?.value === "aceptada" &&
    (o.attempt_verdicts[a.id].by || "humano") === (o.verdict_by || "humano"));
  if (o.verdict && !verdictOnCard && out.length) {
    const byOther = o.verdict_by && o.verdict_by !== "humano";
    const vText = o.verdict === "aceptada"
      ? (byOther ? uiText("verdict_accepted_by", { by: o.verdict_by }) : uiText("verdict_accepted"))
      : (byOther ? uiText("verdict_rejected_by", { by: o.verdict_by }) : uiText("verdict_rejected"));
    const v = el("div", "verdict " + (o.verdict === "aceptada" ? "ok" : "bad"), vText);
    out[out.length - 1].lastChild.append(v);
  }
  if (o.audit?.error && out.length) out[out.length - 1].lastChild.append(el("p", "warn", o.audit.error));
  else if (o.audit?.status === "pending" && t.status === "completed" && out.length)
    out.at(-1).lastChild.append(el("p", "muted", uiText("audit_pending")));
  const mem = memoEl(t);
  if (mem && out.length) out[out.length - 1].lastChild.append(mem);
  if (live && !out.length) out.push(entry(t.created_at)[0]);
  if (out.length) out[0].dataset.tid = t.id;          // «Ir al turno» desde los hilos
  return out;
}
function answerEntry(t, a, step) {
  const run = LIVE.includes(a.status), ok = a.status === "succeeded";
  const [e, b] = entry(t.created_at); e.dataset.aid = a.id;
  const auditRole = t.orq?.automatic_audit ? uiText("role_audit")
    : t.kind === "critique" ? uiText("role_critique")
    : t.kind === "synthesize" ? uiText("role_synthesize")
    : t.orq?.audit ? uiText("role_solution") : "";
  let who = (auditRole ? auditRole + " · " : "") + nice(a.provider) + (a.simulated ? uiText("simulated_suffix") : "");
  if (auditRole && a.model) who += ` · ${a.model}`;
  let color = run ? "var(--live)" : ok ? "var(--brass)" : "var(--bad)";
  if (step) who = run ? uiText("step_running", { who, step: step.n }) : ok ? uiText("step_done", { who, step: step.n }) : uiText("step_failed", { who, step: step.n });
  else if (run) who = uiText("provider_answering", { who });
  else if (!ok) who = QUOTA.includes(a.status) ? uiText("provider_out_of_quota", { who }) : a.status === "cancelled" ? uiText("provider_stopped", { who }) : uiText("provider_failed", { who });
  b.append(byLine(who, color, run ? null : costSpan([a], orqTitle(t))));
  if (run) b.append(progressBar({
    provider: nice(a.provider) + (a.simulated ? uiText("simulated_suffix") : ""),
    aid: a.id,
    tid: t.id,
    start: startOf(a),
    status: a.status,
    text: liveText[a.id] || "",
    streaming: isStreaming(a),
    step: step ? step.n : 0,
    total: step && step.total ? step.total : 0,
    kind: "ask",
  }));
  else if (a.output) b.append(answerEl(a.output, false, a.id));
  else b.append(failEl(a));
  if (t.attempts.length > 1 && ok) {            // consilio: veredicto por respuesta
    const av = ((t.orq || {}).attempt_verdicts || {})[a.id];
    if (av) b.append(el("div", "verdict " + (av.value === "aceptada" ? "ok" : "bad"), av.value === "aceptada" ? uiText("answer_accepted") : uiText("answer_rejected")));
    else { const r = el("div", "tacts"); r.append(el("span", "lbl", uiText("is_this_helpful")),
      ghostBtn(uiText("yes"), () => verdict(t.id, "aceptada", a.id), `${a.id}:si`), ghostBtn(uiText("no"), () => verdict(t.id, "rechazada", a.id), `${a.id}:no`)); b.append(r); }
  }
  return e;
}
function consilioEntry(t) {
  const live = t.attempts.some(a => LIVE.includes(a.status)), [e, b] = entry(t.created_at, "consilio");
  e.dataset.aid = t.attempts.map(a => a.id).join(",");
  const done = t.attempts.filter(a => !LIVE.includes(a.status)).length;
  b.append(byLine(live ? uiText("council_progress", { total: t.attempts.length, done }) : uiText("council_of", { total: t.attempts.length }),
    live ? "var(--live)" : "var(--brass)", live ? elapsedEl(startOf(t.attempts[0])) : costSpan(t.attempts, orqTitle(t))));
  const grid = el("div", "cards"), avs = (t.orq || {}).attempt_verdicts || {};
  const chosen = Object.values(avs).some(v => v && v.value === "aceptada");
  if (!live && !chosen && t.attempts.some(a => a.status === "succeeded" && !avs[a.id]))     // qué hacer con varias respuestas, en una línea
    b.append(el("p", "chelp", uiText("council_help")));
  for (const a of t.attempts) {
    const run = LIVE.includes(a.status), ok = a.status === "succeeded", av = avs[a.id];
    const c = el("article", "card " + (run ? "on" : ok ? "ok" : "bad") + (av && av.value === "aceptada" ? " chosen" : ""));
    const h = el("header"); h.append(el("span", "nm", nice(a.provider) + (a.simulated ? uiText("simulated_suffix") : "")));
    if (!run) h.append(el("span", "st", ok ? (tokens([a]) ? uiText("tokens_count", { count: kfmt(tokens([a])) }) : "")
      : QUOTA.includes(a.status) ? uiText("out_of_quota") : a.status === "cancelled" ? uiText("stopped") : uiText("failed_short")));
    const body = el("div", "cb");
    if (run) body.append(progressBar({
      provider: nice(a.provider) + (a.simulated ? uiText("simulated_suffix") : ""),
      aid: a.id,
      tid: t.id,
      start: startOf(a),
      status: a.status,
      text: liveText[a.id] || "",
      streaming: isStreaming(a),
      kind: "ask",
      compact: true,
    }));
    else if (a.output) body.append(answerEl(a.output, false, a.id));
    else body.append(failEl(a));
    c.append(h, body);
    const f = el("footer");
    if (ok && !chosen && !av) { const bb = ghostBtn(uiText("best_answer"), () => verdict(t.id, "aceptada", a.id), `${a.id}:si`);
      bb.title = uiText("best_answer_tooltip"); f.append(bb); }
    else if (av) f.append(el("span", "pick", av.value === "aceptada" ? uiText("picked_best") : uiText("discarded")));
    if (ok && a.output && a.output.length > 900) { const vb = ghostBtn(c.classList.contains("full") ? uiText("show_less") : uiText("show_full"),
      async () => { c.classList.toggle("full"); vb.textContent = c.classList.contains("full") ? uiText("show_less") : uiText("show_full"); }, `${a.id}:full`);
      vb.title = uiText("show_full_tooltip"); f.append(vb); }
    if (f.childNodes.length) c.append(f);
    grid.append(c);
  }
  b.append(grid);
  const okAttempts = t.attempts.filter(a => a.status === "succeeded" && a.output);
  if (!live && okAttempts.length >= 2) {
    const acts = el("div", "council-acts");
    const cmpBtn = el("button", "chip", uiText("council_compare_zero"));
    cmpBtn.type = "button";
    cmpBtn.dataset.k = `${t.id}:cmp`;
    if (cmpBtn.setAttribute) cmpBtn.setAttribute("aria-pressed", String(compareOpen.has(t.id)));
    cmpBtn.onclick = () => toggleCouncilCompare(t.id);
    const critBtn = el("button", "chip", uiText("council_critique"));
    critBtn.type = "button";
    critBtn.dataset.k = `${t.id}:crit`;
    if (critBtn.setAttribute) { critBtn.setAttribute("aria-haspopup", "true"); critBtn.setAttribute("aria-expanded", "false"); }
    critBtn.onclick = e => { e.stopPropagation(); councilFollowMenu(critBtn, t, "critique"); };
    const synthBtn = el("button", "chip", uiText("council_synthesize"));
    synthBtn.type = "button";
    synthBtn.dataset.k = `${t.id}:synth`;
    if (synthBtn.setAttribute) { synthBtn.setAttribute("aria-haspopup", "true"); synthBtn.setAttribute("aria-expanded", "false"); }
    synthBtn.onclick = e => { e.stopPropagation(); councilFollowMenu(synthBtn, t, "synthesize"); };
    acts.append(cmpBtn, critBtn, synthBtn);
    b.append(acts);
    if (compareOpen.has(t.id)) b.append(councilCompareEl(t.id));
  }
  return e;
}
const compareCache = {};
const compareOpen = new Set();
async function toggleCouncilCompare(tid) {
  if (compareOpen.has(tid)) {
    compareOpen.delete(tid);
    renderLog(false);
    return;
  }
  compareOpen.add(tid);
  if (!compareCache[tid]) {
    renderLog(false);
    const [code, data] = await api("/api/compare?task=" + encodeURIComponent(tid));
    compareCache[tid] = code === 200 ? data : { error: data.error || uiText("error_generic") };
  }
  renderLog(false);
}
function councilCompareEl(tid) {
  const box = el("div", "council-cmp"), d = compareCache[tid];
  if (!d) { box.append(el("p", "note", uiText("council_cmp_loading"))); return box; }
  if (d.error) { const err = el("p", "note", d.error); err.classList.add("err"); box.append(err); return box; }
  const summary = (d.respuestas || []).map(r => {
    const part = uiText("council_cmp_answer_row", { who: nice(r.provider), chars: r.chars });
    return r.duration_s != null ? `${part} · ${dur(r.duration_s)}` : part;
  }).join("  ·  ");
  if (summary) box.append(el("div", "cmp-row", summary));
  for (const pair of d.pares || []) {
    const pct = Math.round((pair.similitud_texto || 0) * 100);
    box.append(el("div", "cmp-sim", uiText("council_cmp_similarity", { a: nice(pair.a), b: nice(pair.b), pct })));
    const hasRefs = (pair.refs_comunes || []).length || (pair.solo_a || []).length || (pair.solo_b || []).length;
    if (!hasRefs) {
      box.append(el("div", "cmp-refs", uiText("council_cmp_no_refs")));
    } else {
      if ((pair.refs_comunes || []).length)
        box.append(el("div", "cmp-refs", uiText("council_cmp_common_refs", { refs: pair.refs_comunes.join(", ") })));
      if ((pair.solo_a || []).length)
        box.append(el("div", "cmp-refs", uiText("council_cmp_only_refs", { who: nice(pair.a), refs: pair.solo_a.join(", ") })));
      if ((pair.solo_b || []).length)
        box.append(el("div", "cmp-refs", uiText("council_cmp_only_refs", { who: nice(pair.b), refs: pair.solo_b.join(", ") })));
    }
  }
  box.append(el("p", "cmp-note", uiText("council_cmp_note")));
  return box;
}
function councilFollowMenu(anchor, t, op) {
  const dataClass = (t.orq || {}).data || "personal";
  const cands = installed().filter(p => dataClass !== "work" || !p.commercial);
  if (!cands.length) { say(uiText("council_no_providers"), true); return; }
  cands.sort((a, b) => Number(!!a.commercial) - Number(!!b.commercial) || (remaining(b) ?? 50) - (remaining(a) ?? 50));
  const items = cands.map(p => {
    const rem = p.commercial ? remaining(p) : null;
    const hint = p.commercial ? (rem == null ? uiText("no_data") : `${Math.round(rem)} %`) : uiText("free");
    return {
      label: nice(p.name),
      hint,
      fn: () => run("follow", { tarea: t.id, op, by: p.name }),
    };
  });
  ctxMenu(anchor, items);
}
function planEntry(t, pl) {
  const [e, b] = entry(t.created_at), a = t.attempts[t.attempts.length - 1] || {}, o = t.orq || {};
  const who = nice(o.orquestador || a.provider);
  if (LIVE.includes(t.status)) {
    b.append(byLine(uiText("who_preparing_plan", { who }), "var(--live)"));
    b.append(progressBar({
      provider: who,
      aid: a.id || "",
      tid: t.id,
      start: startOf(a),
      status: a.status || t.status,
      text: (a.id && liveText[a.id]) || "",
      streaming: a.id ? isStreaming(a) : true,
      kind: "plan",
    }));
    b.append(el("p", "muted", uiText("plan_preparing_note")));
    return e;
  }
  const pasos = (o.plan || {}).pasos || [];
  if (!pasos.length) {
    b.append(byLine(uiText("who_no_steps", { who }), "var(--bad)", costSpan(t.attempts, orqTitle(t))));
    b.append(a.output ? answerEl(a.output, false, a.id) : failEl(a));
    return e;
  }
  b.append(byLine(uiText("who_proposes_plan", { who }), "var(--amber)", costSpan(t.attempts, orqTitle(t))));
  const ol = el("ol", "steps");
  for (const s of (pl ? pl.steps : pasos.map(p => ({ ...p, state: p.valido ? "wait" : "bad" })))) {
    const li = el("li", s.state === "wait" ? "" : s.state, s.tarea || uiText("no_task_label"));
    const m = !s.valido ? uiText("step_invalid", { reason: s.motivo || "?" }) : s.state === "on" ? uiText("executor_working", { who: nice(s.ejecutor) })
      : s.state === "ok" ? uiText("executor_done", { who: nice(s.ejecutor) }) : s.state === "bad" ? uiText("executor_failed", { who: nice(s.ejecutor) }) : nice(s.ejecutor);
    li.append(el("span", "who", m)); ol.append(li);
  }
  b.append(ol);
  if (pl) {
    const activeIdx = pl.steps.findIndex(s => s.state === "on" && s.task);
    if (activeIdx >= 0) {
      const s = pl.steps[activeIdx];
      const sa = (s.task.attempts && s.task.attempts[s.task.attempts.length - 1]) || {};
      b.append(progressBar({
        provider: nice(sa.provider || s.ejecutor),
        aid: sa.id || "",
        tid: s.task.id,
        start: startOf(sa) || s.task.created_at,
        status: sa.status || s.task.status,
        text: (sa.id && liveText[sa.id]) || "",
        streaming: sa.id ? isStreaming(sa) : true,
        step: s.n || activeIdx + 1,
        total: pl.steps.length,
        kind: "ask",
      }));
      const sr = el("div", "acts-row");
      sr.append(ghostBtn(uiText("stop"), () => cancel(s.task.id), `${s.task.id}:detener`));
      b.append(sr);
    }
  }
  const riesgos = (o.plan || {}).riesgos;
  if (riesgos) b.append(el("p", "cost-line", uiText("plan_risks", { risks: riesgos })));
  if (pl && pl.approvedAt) b.append(el("div", "cost-line", uiText("approved_at", { time: hhmm(pl.approvedAt) })));
  else if (pl && pl.valid) {
    b.append(el("div", "cost-line", uiText("plan_approval_note")));
    const r = el("div", "acts-row");
    r.append(mainBtn(uiText("approve_and_run"), () => approvePlan(t.id), "go", `${t.id}:aprobar`),
      mainBtn(uiText("view_in_panel"), () => openPanel("plan"), "", `${t.id}:panel`));
    b.append(r);
  }
  return e;
}
function agentEntry(t) {
  const [e, b] = entry(t.created_at), a = t.attempts[t.attempts.length - 1] || {}, o = t.orq || {};
  const who = nice(a.provider), planMode = ["plan", "preguntar", "lectura"].includes(o.modo);
  if (LIVE.includes(t.status)) {
    b.append(byLine(uiText("agent_working_copy", { who }), "var(--live)"));
    b.append(progressBar({
      provider: who,
      aid: a.id || t.id,
      tid: t.id,
      start: startOf(a) || t.created_at,
      status: a.status || t.status,
      kind: "agent",
      activity: liveAgentEvent[t.id] || "",
    }));
    const r = el("div", "acts-row"); r.append(mainBtn(uiText("watch_activity"), () => openComparison(t.id), "", `${t.id}:ver`)); b.append(r);
    return e;
  }
  if (!DONE.includes(t.status) && a.status !== "succeeded") {
    b.append(byLine(uiText("agent_did_not_finish", { who }), "var(--bad)", costSpan(t.attempts, orqTitle(t))));
    b.append(failEl(a, t.status));
    return e;
  }
  b.append(byLine(planMode ? uiText("agent_proposes_plan", { who }) : uiText("agent_finished_copy", { who }), planMode ? "var(--amber)" : "var(--brass)", costSpan(t.attempts, orqTitle(t))));
  if (a.output) b.append(answerEl(a.output, false, a.id));
  const r = el("div", "acts-row"), c = changesCache[t.id];
  if (planMode && !o.discarded) {
    r.append(mainBtn(uiText("approve_and_run"), () => approveAgentPlan(t.id), "go", `${t.id}:aprobar`));
  } else if (o.discarded) r.append(el("span", "muted", uiText("copy_discarded_unchanged")));
  else if (o.applied) {
    r.append(el("span", "muted", uiText("applied_to_folder", { count: (o.applied.applied || []).length })));
    if (o.applied.applied?.length && window.Review) {
      b.append(Review.testAction(t.id, "real", o.pruebas?.real), Review.commitAction(t.id, t.objective, o.commit));
    }
  }
  else {
    if (c?.files?.length) b.append(changeFiles(t.id, c.files));
    else if (!c) loadChanges(t.id);
    r.append(mainBtn(uiText("review_changes"), () => openComparison(t.id), "go", `${t.id}:cambios`));
  }
  b.append(r);
  return e;
}
function turnActs(t, n, step) {
  const o = t.orq || {}, live = LIVE.includes(t.status), r = el("div", "tacts");
  if (live) { r.classList.add("keep"); r.append(ghostBtn(uiText("stop"), () => cancel(t.id), `${t.id}:detener`)); return r; }
  // D46: todo en un solo «⋯» discreto; nada de preguntas debajo de cada respuesta
  const items = [];
  if (!o.verdict && ["completed", "partial"].includes(t.status) && t.kind !== "plan")
    items.push({ label: uiText("helpful"), hint: uiText("helpful_hint"), fn: () => verdict(t.id, "aceptada") },
      { label: uiText("not_helpful"), fn: () => verdict(t.id, "rechazada") });
  if (t.kind === "ask" && !step) items.push(...(items.length ? ["-"] : []),
    { label: uiText("edit_message"), fn: () => startEdit(t, n) }, { label: uiText("retry_short"), fn: () => retry(t) },
    { label: uiText("fork_from_here"), hint: uiText("a_new_chat"), fn: () => branchHere(t) });
  if (!items.length) return null;
  r.append(wheel(`ta:${t.id}`, uiText("turn_options"), () => items));
  return r;
}
const baseName = p => String(p || "").replace(/[\\/]+$/, "").split(/[\\/]/).pop() || p;

/* texto en vivo de las respuestas y agentes: solo mientras hay indicadores vivos */
let streamTimer = null, streaming = false;
async function streamTick() {
  clearTimeout(streamTimer); streamTimer = null;
  if (streaming) return;
  const boxes = [...document.querySelectorAll("[data-stream]")];
  const agentBoxes = [...document.querySelectorAll("[data-agent-stream]")];
  if (!boxes.length && !agentBoxes.length) return;
  if (document.hidden) { streamTimer = setTimeout(streamTick, 2000); return; }
  streaming = true;
  try {
    for (const tid of new Set(boxes.map(b => b.dataset.task))) {
      const [code, r] = await api("/api/ask/stream?task=" + encodeURIComponent(tid));
      if (code !== 200) continue;
      for (const a of r.attempts || []) {
        if (!a.live) continue;
        const nextText = a.text || "";
        const nextStream = a.streaming !== false;
        const changed = liveText[a.id] !== nextText || liveStreaming[a.id] !== nextStream;
        liveText[a.id] = nextText;
        liveStreaming[a.id] = nextStream;
        if (!changed) continue;
        const box = document.querySelector(`[data-stream="${CSS.escape(a.id)}"]`);
        if (!box) continue;
        const kind = (box.dataset && box.dataset.streamKind) || "ask";
        const sc = $("scroll"), keep = sc.scrollHeight - sc.scrollTop - sc.clientHeight < 80;
        const wrap = box.closest ? box.closest(".live-prog") : null;
        box.replaceWith(liveBox(a.id, tid, nextText, nextStream, kind));
        const stEl = wrap && wrap.querySelector ? wrap.querySelector(".lp-state") : null;
        if (stEl) stEl.textContent = liveStatusText(kind, a.status, nextStream, Boolean(nextText));
        if (keep) sc.scrollTop = sc.scrollHeight;
      }
    }
    for (const tid of new Set(agentBoxes.map(b => b.dataset.task))) {
      const offset = agentStreamOffset[tid] || 0;
      const [code, r] = await api(`/api/agent/stream?task=${encodeURIComponent(tid)}&offset=${offset}`);
      if (code !== 200) continue;
      if (typeof r.offset === "number") agentStreamOffset[tid] = r.offset;
      const lines = Array.isArray(r.lines) ? r.lines : [];
      if (!lines.length) continue;
      const last = String(lines[lines.length - 1] || "");
      if (!last || liveAgentEvent[tid] === last) continue;
      liveAgentEvent[tid] = last;
      const box = document.querySelector(`[data-agent-stream][data-task="${CSS.escape(tid)}"]`);
      if (box) box.replaceWith(agentEventBox(box.dataset.agentStream || tid, tid, last));
    }
  } catch (e) { /* sin conexión: el sondeo general lo indica */ } finally { streaming = false; }
  if (document.querySelector("[data-stream], [data-agent-stream]")) streamTimer = setTimeout(streamTick, 700);
}

/* acciones de un turno */
// D45: lo que el modelo propone recordar (líneas MEMORIA(...)) se decide aquí mismo y queda en el proyecto del chat
const MEMO_KIND = { decision: "memo_kind_decision", next: "memo_kind_next", blocker: "memo_kind_blocker", evidence: "memo_kind_evidence", rule: "memo_kind_rule" };
function memoEl(t) {
  const ns = t.memoria || []; if (!ns.length) return null;
  const box = el("div", "memo");
  box.append(el("div", "memo-h", uiText("memo_proposes")));
  for (const n of ns) {
    const r = el("div", "memo-r " + n.state);
    r.append(el("span", "memo-k", MEMO_KIND[n.kind] ? uiText(MEMO_KIND[n.kind]) : n.kind), el("span", "memo-t", n.text));
    if (n.state === "proposed")
      r.append(ghostBtn(uiText("remember"), () => memoChat(n.id, "accept"), `mem${n.id}:si`), el("span", "dot", "·"),
        ghostBtn(uiText("discard"), () => memoChat(n.id, "reject"), `mem${n.id}:no`));
    else r.append(el("span", "memo-s", n.state === "active" ? uiText("remembered") : uiText("discarded_masc")));
    box.append(r);
  }
  return box;
}
async function memoChat(id, action) {
  const [code, r] = await api("/api/memory", { id, action }); if (code !== 200) showErr(r);
  await refresh();
}
async function verdict(id, value, attempt) {
  const [code, r] = await api("/api/verdict", attempt ? { task: id, value, attempt } : { task: id, value });
  if (code !== 200) showErr(r); await refresh();
}
async function cancel(id) { const [code, r] = await api("/api/cancel", { task: id }); if (code !== 200) showErr(r); poll(); }
let editing = null;
function startEdit(t, n) {
  editing = { task: t.id, n, project: view.project, session: view.session };
  $("prompt").value = t.objective; setMode("chat"); $("prompt").focus(); paintHint();
}
async function fork(task, include) {
  const [code, r] = await api("/api/fork", { project: view.project, session: view.session, task, include });
  if (code !== 200) { showErr(r); return null; }
  return r;
}
async function branchHere(t) { const r = await fork(t.id, true); if (r) { await refresh(); openChat(r.project, r.session); } }
async function retry(t) {
  const provs = [...new Set(t.attempts.map(a => a.provider))];
  ask(uiText("retry_with", { providers: provs.map(nice).join(uiText("list_and")) }), uiText("retry_confirm_preview"),
    async () => {
      const r = await fork(t.id, false); if (!r) return;
      const o = t.orq || {}, body = { prompt: t.objective, providers: provs, data: o.data || "personal", project: r.project, session: r.session };
      if (o.effort) body.effort = o.effort;
      const [code, x] = await api("/api/ask", body);
      if (code !== 202) showErr(x);
      await refresh(); openChat(r.project, r.session); poll();
    });
}

/* =====================================================================================================
   Confirmación (vista previa de la CLI en seco, estimación de gasto) y /api/run
   ===================================================================================================== */
let gatePrevFocus = null;
function trapFocus(box, e) {
  if (e.key !== "Tab") return;
  const focusable = [...box.querySelectorAll("button:not(:disabled), [href], input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex='-1'])")];
  if (!focusable.length) return;
  const first = focusable[0], last = focusable[focusable.length - 1];
  if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus(); }
  else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
}
$("gate").addEventListener("keydown", e => trapFocus($("gate"), e));
$("keys").addEventListener("keydown", e => trapFocus($("keys"), e));
function ask(title, preview, onYes, yesLabel) {
  gatePrevFocus = document.activeElement;
  const g = $("gate"); g.textContent = "";
  g.append(el("h4", null, title));
  if (preview) g.append(el("pre", null, preview));
  const r = el("div", "acts-row");
  const no = mainBtn(uiText("cancel"), async () => closeGate(), "", "gate:no");
  const yes = mainBtn(yesLabel || uiText("confirm"), async () => { closeGate(); await onYes(); }, "go", "gate:si");
  r.append(yes, no); g.append(r); g.hidden = false; yes.focus();
}
function closeGate() {
  $("gate").hidden = true; $("gate").textContent = "";
  if (gatePrevFocus && gatePrevFocus.isConnected && gatePrevFocus.focus) gatePrevFocus.focus();
  gatePrevFocus = null;
}
// /api/run: lo que gasta o es irreversible responde primero con {confirm, preview}; el segundo clic lo ejecuta.
async function run(id, args, after) {
  const [code, r] = await api("/api/run", { id, args });
  if (code === 200 && r.confirm) {
    ask(r.title || id, r.preview || "", async () => {
      const [c2, r2] = await api("/api/run", { id, args, confirm: true });
      if (c2 === 202 || (c2 === 200 && r2.ok !== false)) { if (after) await after(r2); lastChange = performance.now(); await refresh(); poll(); }
      else showErr(r2.error ? r2 : { error: (r2.out || "").split("\n").slice(-3).join(" ") || uiText("error_generic") });
    }, r.risk === "irreversible" ? uiText("confirm") : uiText("confirm_and_spend"));
    return;
  }
  if (code === 202 || (code === 200 && r.ok !== false)) { if (after) await after(r); lastChange = performance.now(); await refresh(); poll(); }
  else showErr(r.error ? r : { error: (r.out || "").split("\n").slice(-3).join(" ") || uiText("error_generic") });
}
const approvePlan = tid => run("plan-run", { tarea: tid });
function approveAgentPlan(tid) {
  ask(uiText("approve_agent_plan"), uiText("approve_agent_plan_preview"), async () => {
    const [code, r] = await api("/api/approve-plan", { task: tid });
    if (code !== 202) showErr(r); await refresh(); poll();
  }, uiText("confirm_and_spend"));
}

/* =====================================================================================================
   Compositor: Chat · Plan · Agente, «con Auto», carpeta, adjuntos
   ===================================================================================================== */
const MODES = {
  chat: [uiText("prompt_chat"), uiText("hint_chat")],
  plan: [uiText("prompt_plan"), uiText("hint_plan")],
  agente: [uiText("prompt_agent"), uiText("hint_agent")],
};
const MODE_HELP = {
  chat: uiText("help_chat"),
  plan: uiText("help_plan"),
  agente: uiText("help_agent"),
};
document.querySelectorAll(".modes button").forEach(b => { b.title = MODE_HELP[b.dataset.mode]; });
function setMode(m) {
  mode = MODES[m] ? m : "chat"; store.set("orqMode", mode);
  document.querySelectorAll(".modes button").forEach(b => b.setAttribute("aria-pressed", String(b.dataset.mode === mode)));
  $("prompt").placeholder = MODES[mode][0];
  $("folder").hidden = mode !== "agente";
  if (mode === "agente") picked = picked.filter(p => AGENTS.includes(p)).slice(0, 1);
  paintFolder(); paintModels(); paintHint();
}
document.querySelectorAll(".modes button").forEach(b => b.onclick = () => { setMode(b.dataset.mode); $("prompt").focus(); });

// 0 tokens: ¿parece un trabajo de varios pasos? (verbo de encargo al inicio, una lista, o un texto largo)
const WORK = /^(implementa|crea|construye|haz|añade|agrega|refactoriza|migra|arregla|corrige|diseña|prepara|monta|organiza|automatiza|integra|reescribe|quiero que|necesito que|hay que|implement|create|build|make|add|refactor|migrate|fix|design|prepare|set up|organize|automate|integrate|rewrite|i want you to|i need you to)\b/i;
function looksLikeWork(t) {
  t = t.trim();
  if (t.length < 25 || /\?\s*$/.test(t) && t.length < 200) return false;
  return WORK.test(t) || t.split("\n").filter(l => /^\s*(\d+[.)]|[-*•])\s/.test(l)).length >= 2 || t.length > 320;
}
function paintHint() {
  paintAudit();
  scheduleContext();
  const h = $("hint"); h.classList.remove("err"); h.textContent = "";
  if (editing) {
    h.append(uiText("editing_turn_hint", { turn: editing.n }));
    const b = el("button", "suggest", uiText("cancel_lower")); b.type = "button"; b.onclick = () => { editing = null; $("prompt").value = ""; paintHint(); };
    h.append(b); return;
  }
  if (mode === "chat" && looksLikeWork($("prompt").value)) {
    h.append(uiText("looks_like_work"));
    const b = el("button", "suggest", uiText("switch_to_plan")); b.type = "button"; b.onclick = () => { setMode("plan"); $("prompt").focus(); };
    h.append(b); return;
  }
  if (mode === "agente") {
    h.append(folderOf() ? uiText("agent_mode_hint_ready") : uiText("agent_mode_hint_folder"));
    const b = el("button", "suggest", uiText("which_mode")); b.type = "button"; b.onclick = () => modeGuide(b); h.append(b); return;
  }
  if (opts.data === "work") { h.textContent = MODES[mode][1] + uiText("work_data_local_only"); return; }
  h.textContent = MODES[mode][1];
}
function modeGuide(anchor) {           // qué modo conviene, con un clic para cambiar
  ctxMenu(anchor, ["chat", "plan", "agente"].map(m => ({ label: { chat: uiText("chat"), plan: uiText("plan"), agente: uiText("agent") }[m] + (m === mode ? " ◆" : ""),
    hint: { chat: uiText("mode_guide_chat"), plan: uiText("mode_guide_plan"), agente: uiText("mode_guide_agent") }[m],
    fn: () => { setMode(m); say(MODE_HELP[m]); $("prompt").focus(); } })));
}
$("prompt").addEventListener("input", () => { if (mode === "chat" && !editing) paintHint(); else scheduleContext(); autoGrow(); });
function autoGrow() { const t = $("prompt"); t.style.height = "auto"; t.style.height = Math.min(t.scrollHeight, innerHeight * .4) + "px"; }

/* selector de modelos: Auto, o uno o varios (varios = consilio) con su dial; abajo, datos, esfuerzo e historial */
const installed = () => S ? S.providers.filter(p => p.installed) : [];
const POOL_TXT = { pago: "pool_paid", local: "pool_local" };
const pool = () => mode === "agente" || opts.data === "work" ? "todos" : opts.pool || "todos";
function paidByQuota() {                 // los de pago instalados, con más cuota primero; nunca los que están en reserva
  return installed().filter(p => p.commercial && !p.reserve && !p.quota_needs_confirmation && p.confirmed !== false)
    .sort((a, b) => (remaining(b) ?? 50) - (remaining(a) ?? 50)).map(p => p.name);
}
function modelLabel() {
  if (!picked.length) return pool() === "todos" ? uiText("auto") : uiText("auto_pool", { pool: uiText(POOL_TXT[pool()]) });
  if (mode === "plan") return picked.map(nice).join(" → ");
  return picked.length === 1 ? nice(picked[0]) : uiText("council_of_lower", { count: picked.length });
}
function paintModels() {
  $("mlabel").textContent = modelLabel();
  if (!$("menu").hidden) buildMenu();
  scheduleContext();
}
function optRow(p, kind) {
  const l = el("label", "opt"), inp = el("input"), rem = p.commercial ? remaining(p) : null;
  const off = (mode === "agente" && !AGENTS.includes(p.name)) || (opts.data === "work" && p.commercial);
  inp.type = kind; inp.name = "m"; inp.value = p.name; inp.checked = picked.includes(p.name); inp.disabled = off;
  inp.dataset.k = "m:" + p.name;
  if (off) l.classList.add("off");
  const dial = p.commercial ? dialSvg(rem) : (() => { const s = sv("svg", { viewBox: "0 0 62 38", "aria-hidden": "true" });
    s.append(sv("path", { d: "M6 34 A25 25 0 0 1 56 34", style: "fill:none;stroke:#a89a7c;stroke-width:4;stroke-dasharray:3 4" })); return s; })();
  dial.querySelectorAll("path").forEach(x => x.setAttribute("stroke-width", 4));
  const txt = el("span"), sub = mode === "agente" && !AGENTS.includes(p.name) ? uiText("not_an_agent")
    : opts.data === "work" && p.commercial ? uiText("work_data_blocked")
    : p.commercial ? (p.default_model ? uiText("model_by_rule", { model: p.default_model }) : p.name === "agy" ? uiText("via_antigravity")
      : p.name === "agy-claude" ? uiText("claude_via_antigravity") : uiText("client_default_model"))
    : uiText("local_no_quota");
  txt.append(el("span", "nm", nice(p.name)), el("span", "sb", sub));
  const q = el("span", "q" + (isLow(rem) ? " low" : ""), p.commercial ? (rem == null ? uiText("no_data") : `${Math.round(rem)} %`) : uiText("free"));
  if (p.reserve) q.title = uiText("in_reserve");
  l.append(inp, dial, txt, q);
  inp.onchange = () => {
    if (kind === "radio") picked = inp.checked ? [p.name] : [];
    else if (inp.checked) picked = [...picked.filter(x => x !== p.name), p.name]; else picked = picked.filter(x => x !== p.name);
    paintModels();
  };
  return l;
}
function seg(label, key, choices, dflt) {
  const r = el("div", "mrow"); r.append(el("span", null, label));
  const s = el("div", "seg");
  for (const [v, t] of choices) {
    const b = el("button", null, t); b.type = "button"; b.dataset.k = `o:${key}:${v}`;
    b.setAttribute("aria-pressed", String((opts[key] || dflt || "") === v));
    b.onclick = () => { opts[key] = v; store.set("orqOpts", opts);
      if (key === "pool" && v !== "todos") picked = picked.filter(n => { const p = S.providers.find(x => x.name === n); return p && (v === "pago") === !!p.commercial; });
      if (key === "data" && v === "work") picked = picked.filter(n => { const p = S.providers.find(x => x.name === n); return p && !p.commercial; });
      paintModels(); paintHint(); };
    s.append(b);
  }
  r.append(s); return r;
}
function buildMenu() {
  keepFocus($("menu"), () => {
    const m = $("menu"); m.textContent = "";
    const kind = mode === "agente" ? "radio" : "checkbox";
    const auto = el("label", "opt"), ai = el("input"); ai.type = "radio"; ai.name = "m-auto"; ai.checked = !picked.length; ai.dataset.k = "m:auto";
    const pl = pool();
    const at = el("span"); at.append(el("span", "nm", uiText("auto")), el("span", "sb", mode === "agente" ? uiText("auto_agent_desc")
      : pl === "pago" ? (mode === "plan" ? uiText("auto_plan_paid_desc") : uiText("auto_paid_desc"))
      : pl === "local" ? (mode === "plan" ? uiText("auto_plan_local_desc") : uiText("auto_local_desc"))
      : mode === "plan" ? uiText("auto_plan_desc") : uiText("auto_chat_desc")));
    auto.append(ai, el("span"), at, el("span")); ai.onchange = () => { picked = []; paintModels(); };
    m.append(auto);
    if (mode !== "agente" && opts.data !== "work")      // D44: limitar a los de pago o a los locales, también con Auto
      m.append(seg(uiText("use_label"), "pool", [["todos", uiText("pool_all_opt")], ["pago", uiText("pool_paid_opt")], ["local", uiText("pool_local_opt")]], "todos"));
    m.append(el("hr"), el("h4", null, mode === "plan" ? uiText("menu_plan_heading") : mode === "agente" ? uiText("menu_agent_heading")
      : uiText("menu_chat_heading")));
    if (pl !== "local") for (const p of commercial()) m.append(optRow(p, kind));
    const loc = pl === "pago" ? [] : installed().filter(x => !x.commercial);
    if (loc.length) {
      m.append(el("h4", null, uiText("local_no_quota_heading")));
      const g = el("div", "locs");
      for (const p of loc) {
        const l = el("label"), i = el("input"); i.type = kind; i.name = "m"; i.value = p.name; i.dataset.k = "m:" + p.name;
        i.checked = picked.includes(p.name); i.disabled = mode === "agente";
        if (i.disabled) l.classList.add("off");
        i.onchange = () => { if (i.checked) picked = [...picked.filter(x => x !== p.name), p.name]; else picked = picked.filter(x => x !== p.name); paintModels(); };
        l.append(i, nice(p.name)); g.append(l);
        l.title = p.name === "qwen-iq4" ? uiText("strata_tooltip") : uiText("local_no_quota");
      }
      m.append(g);
    }
    m.append(el("hr"));
    m.append(seg(uiText("data_label"), "data", [["personal", uiText("data_personal_short")], ["public", uiText("data_public_short")], ["synthetic", uiText("data_synthetic_short")], ["work", uiText("data_work_short")]]));
    if (mode !== "plan") m.append(seg(uiText("effort_label"), "effort", [["", uiText("effort_default_short")], ["low", uiText("effort_low_short")], ["medium", uiText("effort_medium_short")], ["high", uiText("effort_high_short")], ["max", uiText("effort_max_short")]]));
    if (mode !== "agente") m.append(seg(uiText("history_label"), "budget", [["economico", uiText("budget_economic")], ["normal", uiText("budget_normal")], ["profundo", uiText("budget_deep")]],
      (settingsCache[view.project] || {}).presupuesto || "normal"));
  });
}
$("mbtn").onclick = e => {
  e.stopPropagation(); const open = $("menu").hidden; hideMenus();
  if (!open) return;
  buildMenu(); $("menu").hidden = false; $("mbtn").setAttribute("aria-expanded", "true");
  const f = $("menu").querySelector("input"); if (f) f.focus();
};
let folderAnchor = null;
function hideMenus() {
  for (const [m, b] of [["menu", "mbtn"], ["fmenu", "folder"], ["moreMenu", "moreBtn"]]) { $(m).hidden = true; $(b).setAttribute("aria-expanded", "false"); }
  $("fmenu").classList.remove("floating"); $("fmenu").style.left = ""; $("fmenu").style.top = "";
  if (folderAnchor) { folderAnchor.setAttribute("aria-expanded", "false"); folderAnchor = null; }
  $("ctx").hidden = true; if (ctxAnchor) { ctxAnchor.setAttribute("aria-expanded", "false"); ctxAnchor = null; }
}
document.addEventListener("click", e => {
  if (!e.target.isConnected) return;        // el menú se rehízo bajo el clic (una opción cambiada): sigue abierto
  for (const [m, b] of [["menu", "mbtn"], ["moreMenu", "moreBtn"]])
    if (!$(m).hidden && !$(m).contains(e.target) && !$(b).contains(e.target)) { $(m).hidden = true; $(b).setAttribute("aria-expanded", "false"); }
  if (!$("fmenu").hidden && !$("fmenu").contains(e.target) && !$("folder").contains(e.target) && !(folderAnchor && folderAnchor.contains(e.target))) hideMenus();
  if (!$("ctx").hidden && !$("ctx").contains(e.target) && !(ctxAnchor && ctxAnchor.contains(e.target))) hideMenus();
});

/* carpeta del agente: se elige navegando con /api/dirs (solo lectura), nunca se escribe */
const folderKey = () => "orqFolder:" + (view ? view.project : "general");
const folderOf = () => store.get(folderKey(), null);
function paintFolder() {
  const f = folderOf();
  $("flabel").textContent = f ? baseName(f) : uiText("choose_folder");
  $("folder").title = f || uiText("agent_folder_tooltip");
  $("folder").classList.toggle("need", !f);
}
let fpath = null;
async function buildFolders(path) {
  const m = $("fmenu");
  const [code, d] = await api("/api/dirs" + (path ? "?path=" + encodeURIComponent(path) : ""));
  m.textContent = "";
  if (code !== 200) { m.append(el("p", "note err", d.error || uiText("folder_read_error"))); if (path) { const b = el("button", "mitem", uiText("back_to_home_folder")); b.type = "button"; b.onclick = () => buildFolders(null); m.append(b); } return; }
  fpath = d.path;
  const recent = store.get("orqFolders", []).filter(x => x !== d.path).slice(0, 4);
  if (recent.length && !path) {
    m.append(el("h4", null, uiText("recent_folders")));
    for (const r of recent) { const b = el("button", "mitem dir"); b.type = "button"; b.append(el("span", "g", "◎"), el("span", null, r)); b.title = r; b.onclick = () => chooseFolder(r); m.append(b); }
    m.append(el("hr"));
  }
  const p = el("div", "fpath"), bd = el("bdi", null, d.path); p.append(bd); p.title = d.path; m.append(p);
  const list = el("div", "flist");
  if (d.parent) { const b = el("button", "mitem dir"); b.type = "button"; b.dataset.k = "f:.."; b.append(el("span", "g", "↑"), el("span", null, uiText("parent_folder"))); b.onclick = () => buildFolders(d.parent); list.append(b); }
  for (const n of d.dirs) {
    const b = el("button", "mitem dir"); b.type = "button"; b.dataset.k = "f:" + n;
    b.append(el("span", "g", "▸"), el("span", null, n));
    b.onclick = () => buildFolders(d.path.replace(/[\\/]+$/, "") + (d.path.includes("\\") ? "\\" : "/") + n);
    list.append(b);
  }
  if (!d.dirs.length) list.append(el("p", "note", uiText("no_subfolders")));
  if (d.more) list.append(el("p", "note", uiText("too_many_subfolders")));
  m.append(list);
  const roots = el("div", "froots");
  for (const r of [d.home, ...d.roots]) { const b = el("button", null, r === d.home ? uiText("home_folder_label") : r); b.type = "button"; b.title = r; b.onclick = () => buildFolders(r); roots.append(b); }
  m.append(roots);
  const use = mainBtn(uiText("use_folder", { folder: baseName(d.path) }), async () => chooseFolder(d.path), "go", "f:usar");
  m.append(use);
  const f = m.querySelector("[data-k='f:usar']"); if (f && !path) f.focus();
}
async function openFolderPicker(anchor) {
  const m = $("fmenu"), again = !m.hidden && folderAnchor === anchor;
  hideMenus();
  if (again) return;
  folderAnchor = anchor;
  anchor.setAttribute("aria-expanded", "true");
  const isComposer = anchor === $("folder");
  m.classList.toggle("floating", !isComposer);
  m.hidden = false;
  await buildFolders(folderOf());
  if (!isComposer && !m.hidden) {
    const r = anchor.getBoundingClientRect(), w = m.offsetWidth || 320, h = m.offsetHeight || 300;
    const x = r.left + w + 8 <= innerWidth ? r.left : r.right - w;
    m.style.left = Math.max(8, Math.min(innerWidth - w - 8, x)) + "px";
    m.style.top = (r.bottom + h + 8 > innerHeight ? Math.max(8, r.top - h - 6) : r.bottom + 6) + "px";
  }
}
function chooseFolder(p) {
  store.set(folderKey(), p);
  store.set("orqFolders", [p, ...store.get("orqFolders", []).filter(x => x !== p)].slice(0, 8));
  delete initCache[p];
  hideMenus(); paintFolder(); paintHint();
  if (view.kind === "home") {
    paintProjectFolder(view.project, true);
    return;
  }
  $("prompt").focus();
  loadProjectInit(p, true).then(diag => {
    if (!diag || diag.status === "ordenada" || !diag.proposals.length || folderOf() !== p) return;
    const h = $("hint"); h.className = "hint"; h.textContent = "";
    h.append(uiText("init_prepare_hint", { count: diag.proposals.length, status: diag.status_label }), " ");
    const b = el("button", "suggest", uiText("init_prepare_btn")); b.type = "button";
    b.onclick = () => openHome(view.project);
    h.append(b);
  });
}
$("folder").onclick = async e => {
  e.stopPropagation();
  await openFolderPicker($("folder"));
};

/* adjuntos: imágenes por /api/image (D26) y texto por /api/attach (V5c); el envío solo lleva su hash */
const IMG_RE = /^image\/(png|jpeg|webp)$/;
function paintChips() {
  const box = $("chips"); box.textContent = "";
  for (const x of [...imgs.map(i => ({ ...i, img: true })), ...files]) {
    const b = el("button", null, `${x.img ? "▣" : "▤"} ${x.name} ×`); b.type = "button"; b.title = uiText("remove_item", { name: x.name });
    b.onclick = () => { imgs = imgs.filter(i => i.sha !== x.sha); files = files.filter(f => f.sha !== x.sha); paintChips(); };
    box.append(b);
  }
  box.hidden = !box.childNodes.length;
  scheduleContext();
}
async function uploadText(f, project) {
  if (f.size > 200000) throw new Error(uiText("file_too_large_text", { name: f.name }));
  const q = project ? "?project=" + encodeURIComponent(project) : "";
  const r = await fetch("/api/attach" + q, { method: "POST", body: f, headers: { "Content-Type": "application/octet-stream",
    "X-Synodia-Token": TOKEN, "X-Nombre": encodeURIComponent(f.name || "") } });
  let d; try { d = await r.json(); } catch (e) { d = { error: uiText("invalid_response", { status: r.status }) }; }
  if (r.status !== 200) throw new Error(`${f.name}: ${d.error || uiText("rejected")}`);
  return d;
}
async function addFiles(list) {
  for (const f of list) {
    try {
      if (IMG_RE.test(f.type)) {
        if (imgs.length >= 4) { say(uiText("max_images"), true); continue; }
        if (f.size > 5000000) { say(uiText("file_too_large_image", { name: f.name }), true); continue; }
        const [code, r] = await api("/api/image", f);
        if (code !== 200) { say(`${f.name}: ${r.error || uiText("rejected_fem")}`, true); continue; }
        if (!imgs.some(x => x.sha === r.sha256_16)) imgs.push({ sha: r.sha256_16, name: f.name || uiText("screenshot_name") });
      } else {
        if (files.length >= 5) { say(uiText("max_text_files"), true); continue; }
        const d = await uploadText(f);
        if (!files.some(x => x.sha === d.sha256_16)) files.push({ sha: d.sha256_16, name: d.nombre || f.name });
      }
    } catch (e) { say(String(e.message || e), true); }
  }
  paintChips();
}
$("clip").onclick = () => $("file").click();
$("file").onchange = async () => { await addFiles([...$("file").files]); $("file").value = ""; };
$("prompt").addEventListener("paste", e => { const l = [...((e.clipboardData || {}).files || [])]; if (l.length) { e.preventDefault(); addFiles(l); } });
const hasFiles = e => [...((e.dataTransfer || {}).types || [])].includes("Files");
let dragDepth = 0;
$("main").addEventListener("dragenter", e => { if (hasFiles(e)) { e.preventDefault(); dragDepth++; $("composer").classList.add("drop"); } });
$("main").addEventListener("dragleave", e => { if (hasFiles(e) && --dragDepth <= 0) { dragDepth = 0; $("composer").classList.remove("drop"); } });
$("main").addEventListener("drop", e => {
  if (!hasFiles(e)) return;
  e.preventDefault(); dragDepth = 0; $("composer").classList.remove("drop");
  const list = [...e.dataTransfer.files];
  if (view.kind === "home" && e.target.closest && e.target.closest(".aside")) addKnowledge(list.filter(f => !IMG_RE.test(f.type)));
  else addFiles(list);
});
addEventListener("dragover", e => { if (hasFiles(e)) e.preventDefault(); });
addEventListener("drop", e => { if (hasFiles(e)) e.preventDefault(); });

const auditOn = () => mode === "chat" && $("auditBtn").getAttribute("aria-pressed") === "true";
$("auditBtn").onclick = () => {
  $("auditBtn").setAttribute("aria-pressed", String(!auditOn()));
  paintAudit();
  if (auditOn()) $("auditProvider").focus();
};
/* Los modelos se eligen de la lista que conoce Synodia; sin lista, decide el propio proveedor. */
function fillModels(select, name) {
  const p = installed().find(x => x.name === name), list = p?.models || [];
  const first = !p ? uiText("choose_model") : p.default_model ? uiText("default_model_option", { model: p.default_model })
    : p.commercial ? uiText("client_model_option") : uiText("local_model_option");
  const key = [name, first, ...list].join(",");
  if (select.dataset.k === key) return;
  const old = select.value;
  select.dataset.k = key;
  select.replaceChildren(new Option(first, ""), ...list.map(m => new Option(m, m)));
  select.value = list.includes(old) ? old : "";
  select.disabled = !list.length;
}
$("auditProvider").onchange = () => { paintAudit(); scheduleContext(); };
function paintAudit() {
  $("auditBtn").hidden = mode !== "chat";
  $("auditControls").hidden = !auditOn();
  const select = $("auditProvider"), old = select.value;
  const providers = installed().filter(p => opts.data !== "work" || !p.commercial);
  const key = providers.map(p => p.name).join(",");
  if (select.dataset.providers !== key) {
    select.dataset.providers = key;
    select.replaceChildren(new Option(uiText("choose_provider"), ""));
    for (const x of providers) select.add(new Option(nice(x.name), x.name));
    select.value = providers.some(x => x.name === old) ? old : "";
  }
  const solver = picked.length === 1 ? picked[0] : null, note = $("auditNote");
  fillModels($("solveModel"), solver);
  fillModels($("auditModel"), select.value || null);
  note.classList.toggle("need", !solver);
  note.textContent = !solver ? uiText("audit_pick_one_solver")
    : select.value ? uiText("audit_pair_ready", { solver: nice(solver), auditor: nice(select.value) })
    : uiText("audit_pick_auditor", { solver: nice(solver) });
}

/* enviar según el modo */
let sending = false;
async function send() {
  const text = $("prompt").value.trim();
  if (sending) return;
  if (!text) { say(uiText("ui_err_prompt_empty")); $("prompt").focus(); return; }
  if (mode === "agente" && !folderOf()) { say(uiText("pick_agent_folder_err"), true); $("folder").click(); return; }
  if (view.kind !== "chat") go({ kind: "chat", project: view.project, session: newSessionName() });
  sending = true; $("send").disabled = true;
  try {
    if (editing) {                              // V5b: editar = rama hasta el turno anterior + el mensaje nuevo
      if (editing.project === view.project && editing.session === view.session) {
        const r = await fork(editing.task, false); if (!r) return;
        view = { kind: "chat", project: r.project, session: r.session }; store.set("orqView", view);
      }
      editing = null;
    }
    const base = { project: view.project, session: view.session };
    const done = () => { $("prompt").value = ""; autoGrow(); imgs = []; files = []; paintChips(); paintHint(); };
    if (mode === "chat") {
      const pl = pool(), paid = paidByQuota();
      if (!picked.length && pl === "pago" && !paid.length) { say(uiText("no_paid_quota_err"), true); return; }
      const body = { prompt: text, providers: picked.length ? picked.slice() : pl === "pago" ? [paid[0]] : ["auto"], data: opts.data, ...base };
      if (!picked.length && pl === "local") body.prefer = "local";
      if (opts.effort) body.effort = opts.effort;
      if (opts.budget) body.presupuesto = opts.budget;
      if (imgs.length) body.images = imgs.map(i => i.sha);
      if (files.length) body.files = files.map(f => f.sha);
      const doSend = async () => {
        const [code, r] = await api("/api/ask", body);
        if (code !== 202) { showErr(r); return; }
        done(); lastChange = performance.now(); await refresh(); poll();
      };
      if (auditOn()) {
        const auditor = $("auditProvider").value;
        if (picked.length !== 1 || !auditor) { say(uiText("audit_missing_pair_err"), true); return; }
        delete body.prefer;
        body.auditor = auditor;
        const model = $("solveModel").value, auditorModel = $("auditModel").value;
        if (model) body.model = model;
        if (auditorModel) body.auditor_model = auditorModel;
        if (picked[0] === auditor && (!model || !auditorModel || model === auditorModel)) {
          say(uiText("audit_same_model_err"), true); return;
        }
        if (installed().some(p => p.commercial && [picked[0], auditor].includes(p.name))) {
          ask(uiText("confirm_audit_title"), uiText("confirm_audit_preview"),
            async () => { try { await doSend(); } catch (e) { showErr({ error: String(e.message || e) }); } },
            uiText("confirm_and_spend"));
          return;
        }
      }
      await doSend();
    } else if (mode === "plan") {
      const args = { objetivo: text, project: view.project, session: view.session, data: opts.data };
      if (opts.budget) args.presupuesto = opts.budget;
      if (picked.length) args.cadena = picked;
      else if (pool() === "pago") {
        args.cadena = paidByQuota().slice(0, 3);
        if (!args.cadena.length) { say(uiText("no_paid_confirmed_auto"), true); return; }
      }
      else if (pool() === "local") args.cadena = installed().filter(p => !p.commercial).map(p => p.name).slice(0, 3);
      await run("plan", args, async () => done());
    } else {
      const prov = picked[0] || autoAgent();
      if (!prov) { say(uiText("no_agent_installed"), true); return; }
      const args = { carpeta: folderOf(), tarea_txt: text, provider: prov, proyecto: view.project, session: view.session, data: opts.data };
      if (opts.effort) args.effort = opts.effort;
      await run("agent", args, async () => done());
    }
  } catch (e) { if (e.message !== "403") showErr({ error: String(e.message || e) }); }
  finally { sending = false; $("send").disabled = false; }
}
function autoAgent() {              // Auto en modo agente: el instalado con más cuota restante (0 tokens)
  const c = installed().filter(p => p.name !== "codex" && AGENTS.includes(p.name) && !p.quota_needs_confirmation);
  c.sort((a, b) => (remaining(b) ?? 50) - (remaining(a) ?? 50));
  return c.length ? c[0].name : null;
}
$("send").onclick = send;
$("prompt").addEventListener("keydown", e => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) { e.preventDefault(); send(); }
  else if (e.key === "Escape" && editing) { e.preventDefault(); e.stopPropagation(); editing = null; $("prompt").value = ""; paintHint(); }
});

/* =====================================================================================================
   Panel derecho, bajo demanda: Plan · Cambios · Cuotas
   ===================================================================================================== */
function openPanel(tab, task) {
  if (tab) panelTab = tab;
  if (task) panelTask = task;
  $("panel").inert = false;
  $("panel").classList.add("open"); $("toggle").setAttribute("aria-pressed", "true");
  renderPanel();
}
function closePanel() {
  const focusInPanel = $("panel").contains(document.activeElement);
  window.Review?.unmount($("pbody"));
  $("panel").classList.remove("open"); $("toggle").setAttribute("aria-pressed", "false");
  if (focusInPanel) $("toggle").focus();
  $("panel").inert = true;
}
$("toggle").onclick = () => $("panel").classList.contains("open") ? closePanel() : openPanel();
$("close").onclick = closePanel;
const tabButtons = [...document.querySelectorAll(".tabs button")];
tabButtons.forEach((b, i) => {
  b.onclick = () => openPanel(b.dataset.tab);
  b.addEventListener("keydown", e => {
    let next = -1;
    if (e.key === "ArrowRight") next = (i + 1) % tabButtons.length;
    else if (e.key === "ArrowLeft") next = (i - 1 + tabButtons.length) % tabButtons.length;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = tabButtons.length - 1;
    if (next >= 0) { e.preventDefault(); openPanel(tabButtons[next].dataset.tab); tabButtons[next].focus(); }
  });
});
$("dials").onclick = () => openPanel("cuotas");
function renderPanel() {
  tabButtons.forEach(b => {
    const active = b.dataset.tab === panelTab;
    b.setAttribute("aria-selected", String(active));
    b.tabIndex = active ? 0 : -1;
    if (active && b.id) $("pbody").setAttribute("aria-labelledby", b.id);
  });
  if (!$("panel").classList.contains("open") || !S) return;
  const p = $("pbody");
  $("panel").classList.toggle("reviewing", panelTab === "cambios");
  if (panelTab === "cambios") { panelChanges(p); return; }
  window.Review?.unmount(p);
  keepFocus(p, () => { p.textContent = ""; ({ plan: panelPlan, hilos: panelThreads, contexto: panelContext }[panelTab] || panelQuotas)(p); });
}
let contextKey, contextTimer, contextResult;
function selectedEstimateProviders() {
  if (!S) return [];
  if (mode === "chat") {
    if (picked.length) {
      const list = picked.slice();
      const aud = auditOn() ? $("auditProvider").value : "";
      if (aud && !list.includes(aud)) list.push(aud);
      return list;
    }
    const pl = pool();
    if (pl === "pago") return paidByQuota().slice(0, 1);
    if (pl === "local") return installed().filter(p => !p.commercial).map(p => p.name).slice(0, 1);
    return [];
  }
  if (mode === "plan") {
    if (picked.length) return picked.slice(0, 1);
    const pl = pool();
    if (pl === "pago") return paidByQuota().slice(0, 1);
    if (pl === "local") return installed().filter(p => !p.commercial).map(p => p.name).slice(0, 1);
    return [];
  }
  return picked.length ? picked.slice(0, 1) : (autoAgent() ? [autoAgent()] : []);
}
function estimateLine(row) {
  if (!row.commercial) return uiText("cost_est_row_local", { prompt: kfmt(row.prompt) });
  if (row.fixed == null) return uiText("cost_est_row_unmeasured", { prompt: kfmt(row.prompt) });
  return uiText("cost_est_row_measured", {
    total: kfmt(row.total),
    fixed: kfmt(row.fixed),
    count: row.fixed_n || 0,
    prompt: kfmt(row.prompt),
  });
}
function paintCostEstimate(result, promptText) {
  const chip = $("costEstimate");
  if (!chip) return;
  const rows = result && Array.isArray(result.estimates) ? result.estimates : [];
  if (!rows.length || (!promptText && !picked.length)) {
    chip.hidden = true;
    chip.textContent = "";
    chip.classList.remove("local");
    return;
  }
  const paid = rows.filter(r => r.commercial);
  const allLocal = paid.length === 0;
  chip.classList.toggle("local", allLocal);
  if (allLocal) {
    const tok = rows.reduce((acc, r) => acc + (r.prompt || 0), 0);
    chip.textContent = uiText("cost_est_local_badge", { tokens: kfmt(tok) });
  } else if (paid.every(r => r.total != null)) {
    const tok = paid.reduce((acc, r) => acc + (r.total || 0), 0);
    chip.textContent = uiText("cost_est_badge", { tokens: kfmt(tok) });
  } else {
    const tok = paid.reduce((acc, r) => acc + (r.prompt || 0), 0);
    chip.textContent = uiText("cost_est_unmeasured_badge", { tokens: kfmt(tok) });
  }
  chip.title = rows.map(r => `${nice(r.provider)}: ${estimateLine(r)}`).join("\n");
  chip.hidden = false;
}
function scheduleContext() {
  if (!view) return;
  const badge = $("contextPreview");
  const promptText = $("prompt").value.trim();
  const providers = selectedEstimateProviders();
  const args = { project: view.project, session: view.kind === "chat" && !editing ? view.session : null,
    prompt: promptText, mode, budget: opts.budget || null, providers, images: imgs.length };
  const key = JSON.stringify([args, S?.seq]);
  if (key === contextKey) return;
  contextKey = key; contextResult = null;
  clearTimeout(contextTimer);
  badge.textContent = uiText("context");
  const panelOpen = () => panelTab === "contexto" && $("panel").classList.contains("open");
  if (!promptText && !picked.length && !panelOpen()) {
    paintCostEstimate(null, "");
    contextKey = undefined;
    return;
  }
  contextTimer = setTimeout(async () => {
    try {
      const [code, result] = await api("/api/context", args);
      if (key !== contextKey) return;
      contextResult = code === 200 ? result : { error: result.error };
    } catch (e) {
      if (key !== contextKey) return;
      contextResult = { error: String(e.message || e) };
    }
    if (contextResult.chars != null) {
      badge.textContent = uiText("context_badge", { chars: kfmt(contextResult.chars) });
      badge.title = uiText("context_badge_tooltip", { chars: kfmt(contextResult.chars) });
    }
    paintCostEstimate(contextResult, promptText);
    if (panelOpen()) renderPanel();
  }, 250);
}
$("contextPreview").onclick = () => openPanel("contexto");
$("costEstimate").onclick = () => openPanel("contexto");
function panelContext(p) {
  scheduleContext();
  p.append(el("h3", null, uiText("context")));
  if (!contextResult || contextResult.error) {
    p.append(el("p", "lead", contextResult?.error || uiText("computing_preview")));
    return;
  }
  const labels = {
    memoria: [uiText("ctx_layer_memoria"), uiText("ctx_layer_memoria_help")],
    resumen: [uiText("ctx_layer_resumen"), uiText("ctx_layer_resumen_help")],
    literales: [uiText("ctx_layer_literales"), uiText("ctx_layer_literales_help")],
    recuperados: [uiText("ctx_layer_recuperados"), uiText("ctx_layer_recuperados_help")],
    conocimiento: [uiText("ctx_layer_conocimiento"), uiText("ctx_layer_conocimiento_help")],
  };
  const total = contextResult.chars || 0, rows = Object.entries(contextResult.capas).filter(([, n]) => n > 0);
  p.append(el("p", "lead", total
    ? uiText("context_summary", { chars: kfmt(total), tokens: kfmt(Math.round(total / 4)) })
    : uiText("context_empty")));
  if (rows.length) {
    const list = el("ul", "files ctxl");
    for (const [layer, chars] of rows) {
      const [name, help] = labels[layer] || [layer, ""], li = el("li");
      li.style.setProperty("--w", `${Math.round(100 * chars / Math.max(total, 1))}%`);
      li.append(el("span", null, name), el("span", "num", kfmt(chars)));
      if (help) li.append(el("span", "m", help));
      list.append(li);
    }
    p.append(list);
  }
  const ests = contextResult.estimates || [];
  p.append(el("h3", null, uiText("cost_est_heading")));
  if (!ests.length) {
    p.append(el("p", "muted", uiText("cost_est_empty")));
  } else {
    const elist = el("ul", "est-list");
    for (const row of ests) {
      const li = el("li");
      li.append(el("span", "est-nm", nice(row.provider)), el("span", "est-dt", estimateLine(row)));
      elist.append(li);
    }
    p.append(elist);
    const paidMeasured = ests.filter(r => r.commercial && r.total != null);
    if (paidMeasured.length > 1) {
      const sum = paidMeasured.reduce((acc, r) => acc + r.total, 0);
      p.append(el("p", "note", uiText("cost_est_total_paid", { total: kfmt(sum) })));
    }
  }
  if (contextResult.turnos_plegados) p.append(el("p", "muted",
    uiText("context_folded_turns", { count: contextResult.turnos_plegados })));
  if (contextResult.plegado_estimado) p.append(el("p", "muted",
    uiText("context_estimated_summary")));
  if (editing) p.append(el("p", "muted", uiText("context_editing_branch")));
}
/* Hilos: lo que hizo cada modelo en este chat (D44). Al tocar un planeta se abre con ese modelo elegido. */
let threadWho = null;
const thrOpen = {};                     // lo que abriste o cerraste en los hilos se respeta al refrescar
const openThreads = who => { threadWho = who || null; openPanel("hilos"); };
function threadsOf() {
  const pl = planOf(turns), stepOf = {}, out = [];
  if (pl) for (const s of pl.steps) if (s.task) stepOf[s.task.id] = s.n;
  for (const t of turns) for (const a of t.attempts) out.push({ t, a, step: stepOf[t.id] });
  return out;
}
function panelThreads(p) {
  if (view.kind !== "chat") { p.append(el("h3", null, uiText("threads")), el("p", "lead", uiText("threads_open_chat"))); return; }
  const all = threadsOf(), who = [...new Set(all.map(x => x.a.provider))];
  const crew = crewOf(view.project);
  for (const n of [crew.cadena[0], ...crew.ejecutores]) if (n && !who.includes(n)) who.push(n);
  if (threadWho && !who.includes(threadWho)) who.unshift(threadWho);
  p.append(el("h3", null, uiText("threads")), el("p", "lead", uiText("threads_lead")));
  const chips = el("div", "tchips");
  const chip = (n, label) => { const b = el("button", "chip"); b.type = "button"; b.dataset.k = "th:" + (n || "*");
    b.setAttribute("aria-pressed", String(threadWho === n)); b.append(label);
    const k = all.filter(x => !n || x.a.provider === n).length; if (k) b.append(el("span", "ord", String(k)));
    b.onclick = () => { threadWho = n; renderPanel(); }; return b; };
  chips.append(chip(null, uiText("all"))); for (const n of who) chips.append(chip(n, nice(n)));
  p.append(chips);
  if (!threadWho && all.length) {                  // el resumen del chat (lo que abre el núcleo del planetario)
    const tk = tokens(all.map(x => x.a)), secs = all.reduce((n, x) => n + (x.a.duration_s || 0), 0);
    const by = {}; for (const x of all) by[x.a.provider] = (by[x.a.provider] || 0) + 1;
    const sum = el("div", "csum");
    sum.append(el("div", null, `${uiText(turns.length === 1 ? "turns_one" : "turns_other", { count: turns.length })}, ${uiText(all.length === 1 ? "answers_one" : "answers_other", { count: all.length })}`),
      el("div", null, `${tk ? uiText("tokens_count", { count: kfmt(tk) }) : uiText("no_measured_tokens")}${secs ? uiText("work_duration_suffix", { duration: dur(secs) }) : ""}`),
      el("div", "muted", Object.entries(by).map(([n, k]) => `${nice(n)} ${k}`).join(" · ")));
    const acts = el("div", "acts-row");
    acts.append(mainBtn(uiText("export"), () => exportChat(), "", "cs:exp"), mainBtn(uiText("project"), async () => openHome(view.project), "", "cs:home"));
    p.append(sum, acts);
  }
  if (threadWho) {                                 // la ficha del modelo: papel, cuota y lo que se puede hacer con él
    const pr = S.providers.find(q => q.name === threadWho) || { name: threadWho }, r = remaining(pr), card = el("div", "who");
    const role = threadWho === crew.cadena[0] ? uiText("role_orchestrates_project") : crew.cadena.includes(threadWho) ? uiText("role_relay_n", { index: crew.cadena.indexOf(threadWho) })
      : crew.ejecutores.includes(threadWho) ? uiText("role_executes_project") : pr.commercial === false ? uiText("local_no_quota") : uiText("role_not_in_crew");
    const d = el("div", "dial" + (isLow(r) ? " low" : "")); d.append(dialSvg(pr.commercial === false ? null : r), el("b", null, pr.commercial === false ? uiText("free") : r == null ? "—" : `${Math.round(r)} %`));
    const info = el("div"); info.append(el("div", "nm", nice(threadWho)), el("div", "w", role));
    const w0 = (pr.windows || [])[0]; if (w0) info.append(el("div", "w", windowText(w0)));
    card.append(d, info); p.append(card);
    const acts = el("div", "acts-row");
    if (threadWho !== crew.cadena[0] && (settingsCache[view.project] || {}).proveedores?.includes(threadWho))
      acts.append(mainBtn(uiText("make_orchestrator"), () => setOrch(view.project, threadWho), "", "th:orq"));
    acts.append(mainBtn(uiText("answer_next"), async () => { picked = [threadWho]; paintModels(); $("prompt").focus();
      say(uiText("next_message_by", { provider: nice(threadWho) })); }, "", "th:pick"));
    p.append(acts);
  }
  const rows = all.filter(x => !threadWho || x.a.provider === threadWho).reverse();
  if (!rows.length) { p.append(el("p", "muted", threadWho ? uiText("provider_no_work_yet", { provider: nice(threadWho) }) : uiText("chat_no_answers_yet"))); return; }
  const list = el("div", "threads");
  for (const { t, a, step } of rows) {
    const it = el("details", "thr " + (LIVE.includes(a.status) ? "on" : DONE.includes(a.status) ? "ok" : "bad"));
    const sm = el("summary");
    const what = t.kind === "plan" ? uiText("planet_planned") : step ? uiText("step_n", { step }) : t.kind === "agent" ? uiText("kind_agent") : uiText("kind_answer");
    const st = LIVE.includes(a.status) ? uiText("working") : DONE.includes(a.status) ? "" : QUOTA.includes(a.status) ? uiText("out_of_quota") : a.status === "cancelled" ? uiText("stopped") : uiText("failed_short");
    sm.append(el("span", "when", hhmm(t.created_at)), el("span", "nm", threadWho ? what : `${nice(a.provider)}, ${what}`));
    if (st) sm.append(el("span", "st", st));
    const tok = tokens([a]); if (tok) sm.append(el("span", "tk", kfmt(tok)));
    it.append(sm);
    const body = el("div", "tb");
    body.append(el("p", "q", t.objective || ""));
    const text = LIVE.includes(a.status) ? (liveText[a.id] || uiText("thinking")) : a.output || failHelp(a.error_class) || (a.error ? `${a.error_class || uiText("error_generic")}: ${a.error.slice(0, 400)}` : uiText("no_text"));
    const answer = answerEl(text, false, `thread:${a.id}`);
    if (text.length > 1600 && !answer.querySelector(".code-fold")) {
      const detail = el("details", "thread-answer"), heading = el("summary", null, uiText("full_answer"));
      const key = `thread:${a.id}:answer`;
      heading.dataset.k = key;
      detail.open = openAnswerDetails.has(key);
      detail.ontoggle = () => {
        if (detail.open) openAnswerDetails.add(key);
        else openAnswerDetails.delete(key);
      };
      detail.append(heading, answer);
      body.append(detail);
    } else {
      body.append(answer);
    }
    if (t.kind === "agent") body.append(ghostBtn(uiText("review_changes"), () => openComparison(t.id), `td:${a.id}`));
    const go = ghostBtn(uiText("go_to_turn"), async () => { const n = document.querySelector(`[data-tid="${t.id}"]`); if (n) n.scrollIntoView({ block: "center" }); }, `tg:${a.id}`);
    body.append(go); it.append(body);
    it.open = thrOpen[a.id] ?? (rows.length === 1 || (a.id === rows[0].a.id && !!threadWho));
    it.ontoggle = () => { thrOpen[a.id] = it.open; };
    list.append(it);
  }
  p.append(list);
}
function panelPlan(p) {
  const pl = view.kind === "chat" ? planOf(turns) : null;
  if (!pl) { p.append(el("h3", null, uiText("no_plan")), el("p", "lead", uiText("no_plan_lead"))); return; }
  const t = pl.task, n = pl.steps.length, on = pl.steps.findIndex(s => s.state === "on");
  p.append(el("h3", null, t.objective.length > 90 ? t.objective.slice(0, 88) + "…" : t.objective));
  const stepSummary = on >= 0 ? uiText("step_of_total", { step: on + 1, total: n })
    : pl.steps.every(s => !s.valido || s.state === "ok") ? uiText("finished_cap")
    : uiText(n === 1 ? "steps_count_one" : "steps_count_other", { count: n });
  p.append(el("p", "lead", pl.live ? uiText("plan_preparing_lead") : !n ? uiText("plan_no_steps_lead")
    : pl.approvedAt ? uiText("plan_summary_approved", { summary: stepSummary, time: hhmm(pl.approvedAt) })
    : uiText("plan_steps_pending", { steps: uiText(n === 1 ? "steps_count_one" : "steps_count_other", { count: n }) })));
  if (pl.live) {
    const a = t.attempts[t.attempts.length - 1] || {};
    p.append(progressBar({
      provider: nice((t.orq || {}).orquestador || a.provider),
      aid: a.id || "",
      tid: t.id,
      start: startOf(a) || t.created_at,
      status: a.status || t.status,
      text: (a.id && liveText[a.id]) || "",
      streaming: a.id ? isStreaming(a) : true,
      kind: "plan",
    }));
    const sb = mainBtn(uiText("stop_plan"), () => cancel(t.id), "stop", "pp:detener");
    sb.style.width = "100%";
    p.append(sb);
    return;
  }
  const ol = el("ol", "track");
  pl.steps.forEach((s, i) => {
    const li = el("li", s.state === "wait" ? "" : s.state), x = el("div");
    let m = nice(s.ejecutor);
    if (!s.valido) m = uiText("step_invalid", { reason: s.motivo || "?" });
    else if (s.state === "ok") { const a = s.task.attempts || (S.attempts.filter(y => y.task_id === s.task.id));
      m += `, ${[uiText("tokens_count", { count: kfmt(tokens(a)) }), dur(a.reduce((k, y) => k + (y.duration_s || 0), 0))].filter(Boolean).join(", ")}`; }
    else if (s.state === "on") m += `, ${uiText("working_since", { time: hhmm(s.task.created_at) })}`;
    else if (s.state === "bad") m += `, ${uiText("failed_short")}`;
    else m += `, ${uiText("waiting")}`;
    x.append(el("div", "t", s.tarea || uiText("no_task_label")), el("div", "m", m));
    if (s.state === "on" && s.task) {
      const sa = (s.task.attempts && s.task.attempts[s.task.attempts.length - 1]) || {};
      x.append(progressBar({
        provider: nice(sa.provider || s.ejecutor),
        aid: sa.id || "",
        tid: s.task.id,
        start: startOf(sa) || s.task.created_at,
        status: sa.status || s.task.status,
        text: (sa.id && liveText[sa.id]) || "",
        streaming: sa.id ? isStreaming(sa) : true,
        step: s.n || i + 1,
        total: n,
        kind: "ask",
        compact: true,
      }));
    }
    li.append(el("span", "dot", String(s.n || i + 1)), x); ol.append(li);
  });
  p.append(ol);
  if (!pl.approvedAt && pl.valid) p.append(mainBtn(uiText("approve_and_run"), () => approvePlan(t.id), "go", "pp:aprobar"));
  const live = pl.steps.filter(s => s.state === "on");
  if (live.length) { const b = mainBtn(uiText("stop_plan"), async () => { for (const s of live) await cancel(s.task.id); }, "stop", "pp:detener"); b.style.width = "100%"; p.append(b); }
}
async function loadChanges(tid) {
  if (changesCache[tid] && (changesCache[tid].loading || changesCache[tid].files)) return;
  changesCache[tid] = { loading: true };
  try {
    const [code, d] = await Review.fetchChanges(tid);
    changesCache[tid] = code === 200 ? d : { error: d.error || uiText("error_generic"), files: [] };
  } catch (e) {
    changesCache[tid] = { error: String(e.message || e), files: [] };
  }
  if (view.kind === "chat") renderLog();
}
function panelChanges(p) {
  const agents = turns.filter(t => t.kind === "agent");
  const tid = panelTask || agents.at(-1)?.id;
  if (!tid) {
    window.Review?.unmount(p);
    for (const turn of turns.toReversed()) {
      for (const a of turn.attempts.toReversed()) {
        if (!a.output || !ANSWER_CHANGE.test(a.output)) continue;
        const group = answerProposals(Md.render(a.output, {}), `panel:${a.id}`);
        if (!group) continue;
        const list = el("div", "md");
        list.append(group);
        keepFocus(p, () => p.replaceChildren(el("h3", null, uiText("proposed_changes")),
          el("p", "lead", uiText("from_provider_answer", { provider: nice(a.provider) })), list));
        return;
      }
    }
    p.replaceChildren(el("h3", null, uiText("no_changes")), el("p", "lead", uiText("review_before_applying")));
    return;
  }
  const task = agents.find(t => t.id === tid) || S.tasks.find(t => t.id === tid);
  window.Review?.mount(p, tid, task ? LIVE.includes(task.status) : true);
}
function changeFiles(tid, files) {
  const id = `chat:${tid}:files`, detail = el("details", "change-files"), label = el("summary");
  label.dataset.k = id;
  const plus = files.reduce((n, f) => n + (f.plus || 0), 0);
  const minus = files.reduce((n, f) => n + (f.minus || 0), 0);
  label.append(`${uiText(files.length === 1 ? "files_count_one" : "files_count_other", { count: files.length })} `, changeDelta(plus, minus));
  const ul = el("ul", "files");
  for (const f of files) {
    const li = el("li");
    li.append(el("span", null, f.path), f.binary ? el("span", "delta", uiText("binary")) : changeDelta(f.plus || 0, f.minus || 0));
    li.title = f.path;
    ul.append(li);
  }
  detail.open = openAnswerDetails.has(id);
  detail.ontoggle = () => {
    if (detail.open) openAnswerDetails.add(id);
    else openAnswerDetails.delete(id);
  };
  detail.append(label, ul);
  return detail;
}
function backAt(w) {
  const t = w.resets_at ? Date.parse(w.resets_at) : NaN;
  if (isNaN(t)) return w.left ? uiText("resets_in", { left: w.left }) : "";
  const d = new Date(t), h = (t - Date.now()) / 36e5;
  if (h < 20) return uiText("resets_at_time", { time: d.toLocaleTimeString(globalThis.synodiaLocale.language, { hour: "2-digit", minute: "2-digit" }) });
  return uiText("resets_on_day", { day: d.toLocaleDateString(globalThis.synodiaLocale.language, { weekday: "long" }) });
}
function windowText(w) {
  const name = w.window === "semanal" ? uiText("window_weekly") : /5/.test(w.window) ? uiText("window_five_hours") : w.window;
  const r = Math.round(w.remaining), back = r >= 100 ? "" : backAt(w);
  return `${r >= 100 ? uiText("window_full", { name }) : uiText("window_remaining", { name, remaining: r })}${back ? `, ${back}` : ""}`;
}
let metricsDays = 7;
const metricsCache = {};
let metricsSeq = 0;
async function loadMetrics(days, force) {
  const key = `${days}:${S?.seq || 0}`;
  if (!force && metricsCache[key]) return metricsCache[key];
  const my = ++metricsSeq;
  const [code, data] = await api("/api/metrics?days=" + encodeURIComponent(days));
  if (my !== metricsSeq) return null;
  const res = code === 200 ? data : { error: data.error || uiText("metrics_failed") };
  metricsCache[key] = res;
  paintMetrics();
  return res;
}
function paintMetrics() {
  const box = $("metricsBox");
  if (!box) return;
  box.textContent = "";
  const key = `${metricsDays}:${S?.seq || 0}`;
  const m = metricsCache[key];
  if (!m) {
    box.append(el("p", "muted", uiText("metrics_loading")));
    return;
  }
  if (m.error) {
    const err = el("p", "note", m.error);
    err.classList.add("err");
    box.append(err);
    return;
  }
  const q = m.quality || {}, bal = m.balance || {};
  if (!q.real_tasks && !(m.providers || []).length && !(m.fixed_costs || []).length) {
    box.append(el("p", "muted", uiText("metrics_empty", { days: m.days })));
    return;
  }
  const grid = el("div", "mgrid");
  const card = (label, value, sub) => {
    const c = el("div", "mcard");
    c.append(el("span", "mk", label), el("span", "mv", value));
    if (sub) c.append(el("span", "ms", sub));
    return c;
  };
  grid.append(
    card(
      uiText("metrics_accepted_rate"),
      q.accept_rate_pct != null ? `${q.accept_rate_pct} %` : "—",
      q.judged ? uiText("metrics_reviewed", { accepted: q.accepted, judged: q.judged }) : uiText("metrics_no_verdicts"),
    ),
    card(
      uiText("metrics_local_share"),
      bal.local_share_pct != null ? `${bal.local_share_pct} %` : "—",
      uiText("metrics_local_vs_paid", { local: bal.local_calls || 0, paid: bal.paid_calls || 0 }),
    ),
    card(
      uiText("metrics_paid_tokens"),
      kfmt(q.commercial_in_total || 0),
      q.commercial_in_per_accepted != null ? uiText("metrics_per_accepted", { tokens: kfmt(q.commercial_in_per_accepted) }) : "",
    ),
    card(
      uiText("metrics_tasks"),
      String(q.real_tasks || 0),
      q.unreviewed ? uiText("metrics_unreviewed", { count: q.unreviewed }) : "",
    ),
  );
  box.append(grid);
  if (bal.local_share_pct != null) {
    const bar = el("div", "splitbar");
    const locSeg = el("span", "loc"), paidSeg = el("span", "paid");
    locSeg.style.width = `${bal.local_share_pct}%`;
    paidSeg.style.width = `${100 - bal.local_share_pct}%`;
    bar.append(locSeg, paidSeg);
    bar.title = uiText("metrics_local_vs_paid", { local: bal.local_calls || 0, paid: bal.paid_calls || 0 });
    box.append(bar);
  }
  if ((m.providers || []).length) {
    box.append(el("h4", "msub", uiText("metrics_by_provider")));
    const ul = el("ul", "files ctxl");
    const maxTok = Math.max(1, ...m.providers.map(r => r.total_tokens || 0));
    for (const r of m.providers) {
      const li = el("li");
      li.style.setProperty("--w", `${Math.round(100 * (r.total_tokens || 0) / maxTok)}%`);
      const calls = uiText(r.attempts === 1 ? "metrics_calls_one" : "metrics_calls_other", { count: r.attempts });
      const kind = uiText(r.commercial ? "metrics_kind_paid" : "metrics_kind_local");
      li.append(
        el("span", null, nice(r.name)),
        el("span", "num", kfmt(r.total_tokens || 0)),
        el("span", "m", uiText("metrics_provider_row", { calls, tokens: kfmt(r.total_tokens || 0), kind })),
      );
      ul.append(li);
    }
    box.append(ul);
  }
  if ((m.modes || []).length) {
    box.append(el("h4", "msub", uiText("metrics_by_mode")));
    const ul = el("ul", "est-list");
    for (const r of m.modes) {
      const li = el("li");
      const calls = uiText(r.n === 1 ? "metrics_calls_one" : "metrics_calls_other", { count: r.n });
      li.append(
        el("span", "est-nm", `${r.mode_label} · ${nice(r.provider)}`),
        el("span", "est-dt", uiText("metrics_mode_row", { calls, med: kfmt(r.input_median || 0), out: kfmt(r.output_sum || 0) })),
      );
      ul.append(li);
    }
    box.append(ul);
  }
  if ((m.fixed_costs || []).length) {
    box.append(el("h4", "msub", uiText("metrics_fixed_cost")));
    const ul = el("ul", "est-list");
    for (const fc of m.fixed_costs) {
      const li = el("li");
      li.append(
        el("span", "est-nm", nice(fc.provider)),
        el("span", "est-dt", uiText("metrics_fixed_row", { tokens: kfmt(fc.tokens), count: fc.n })),
      );
      ul.append(li);
    }
    box.append(ul);
  }
}
function switchComposerProvider(name) {
  picked = [name];
  paintModels();
  say(uiText("quota_switched_say", { provider: nice(name) }));
}
function panelQuotas(p) {
  p.append(el("h3", null, uiText("quotas")));
  const loc = installed().filter(x => !x.commercial);
  const comms = commercial();
  if (S.policy && S.policy.allow_commercial === false) {
    const g = el("div", "qguide");
    g.append(el("div", "qt", uiText("quota_paid_off_note")));
    const acts = el("div", "qacts");
    const sb = el("button", "chip", uiText("setup_guide"));
    sb.type = "button";
    sb.dataset.k = "pq:setup";
    sb.onclick = () => { closePanel(); openWelcome(view.project); };
    acts.append(sb);
    g.append(acts);
    p.append(g);
  }
  const list = el("div", "qlist");
  for (const x of comms) {
    const r = remaining(x), q = el("div", "qitem"), d = el("div", "dial");
    if (isLow(r)) d.classList.add("low");
    d.append(dialSvg(r), el("b", null, r == null ? "—" : `${Math.round(r)} %`));
    const info = el("div"); info.append(el("div", "nm", nice(x.name)));
    const w = el("div", "w");
    if ((x.windows || []).length) x.windows.forEach((win, i) => { if (i) w.append(el("br")); w.append(windowText(win) + (Number.isFinite(win.age_min) ? ` · ${uiText("time_min_ago", { count: Math.max(0, win.age_min) })}` : "")); });
    else w.append(uiText("no_official_quota"));
    info.append(w);
    const u = (S.usage7d || {})[x.name] || {};
    q.title = uiText("usage_week_calls", { count: u.attempts || 0 }) + (x.fixed ? uiText("fixed_tokens_per_call", { tokens: kfmt(x.fixed.tokens) }) : "");

    if (x.confirmed === false) {
      const warn = el("div", "w", uiText("account_unconfirmed"));
      warn.classList.add("warn");
      info.append(warn);
      const g = el("div", "qguide");
      g.append(el("div", "qt", uiText("quota_confirm_account_help")));
      const acts = el("div", "qacts");
      const accProv = x.name === "agy-claude" ? "agy" : x.name;
      for (const [val, labelKey] of [["personal", "quota_label_personal"], ["work", "quota_label_work"]]) {
        const cb = el("button", "chip", uiText(labelKey));
        cb.type = "button";
        cb.dataset.k = `pq:acc:${x.name}:${val}`;
        cb.onclick = () => run("account", { provider: accProv, label: val }, () => {
          say(uiText("quota_account_confirmed_say", { provider: nice(x.name), label: uiText(labelKey) }));
        });
        acts.append(cb);
      }
      const ob = el("button", "chip", uiText("quota_label_other"));
      ob.type = "button";
      ob.dataset.k = `pq:acc:${x.name}:other`;
      ob.onclick = () => Palette.open({ command: "account", onSuccess: refresh, args: { provider: accProv } });
      acts.append(ob);
      g.append(acts);
      info.append(g);
    }

    const isLimited = (r != null && r <= 0) || (x.windows || []).some(win => win.remaining <= 0);
    if (isLimited || x.reserve) {
      if (!isLimited && x.confirmed !== false) {
        const warn = el("div", "w", uiText("reserve_only_requested"));
        warn.classList.add("warn");
        info.append(warn);
      }
      const g = el("div", "qguide");
      g.append(el("div", "qt", uiText(isLimited ? "quota_limited_title" : "quota_reserve_title")));
      const limWin = (x.windows || []).find(win => win.remaining <= 0) || (x.windows || []).find(win => win.remaining <= 5);
      const resetWhen = limWin ? backAt(limWin) : "";
      if (resetWhen) g.append(el("div", "w", uiText("quota_resets_hint", { when: resetWhen })));
      const acts = el("div", "qacts");
      const altPaid = comms.find(o => o.name !== x.name && o.installed && !o.reserve
        && o.confirmed !== false && !o.quota_needs_confirmation && (remaining(o) == null || remaining(o) > 10));
      if (altPaid) {
        const sb = el("button", "chip", uiText("quota_switch_to", { provider: nice(altPaid.name) }));
        sb.type = "button";
        sb.dataset.k = `pq:sw:${x.name}:${altPaid.name}`;
        sb.onclick = () => switchComposerProvider(altPaid.name);
        acts.append(sb);
      }
      if (loc.length) {
        const lb = el("button", "chip", uiText("quota_use_local", { provider: nice(loc[0].name) }));
        lb.type = "button";
        lb.dataset.k = `pq:loc:${x.name}`;
        lb.onclick = () => switchComposerProvider(loc[0].name);
        acts.append(lb);
      } else {
        const sb = el("button", "chip", uiText("quota_setup_local"));
        sb.type = "button";
        sb.dataset.k = `pq:setup:${x.name}`;
        sb.onclick = () => { closePanel(); openWelcome(view.project); };
        acts.append(sb);
      }
      g.append(acts);
      info.append(g);
    }

    if (x.name === "claude") {
      const cw = el("div", "w", x.quota_needs_confirmation ? uiText("claude_quota_unconfirmed") : uiText("claude_direct_use_note"));
      cw.classList.add("warn");
      info.append(cw, el("div", "w", uiText("refresh_note_codex_agy")),
        ghostBtn(uiText(x.quota_needs_confirmation ? "quota_update_claude" : "fix_quota"), () => Palette.open({
          command: "quota-set", onSuccess: refresh,
          args: { provider: "claude", window: "Weekly Limit Remaining" },
        }), "pq:claude"));
    }
    q.append(d, info); list.append(q);
  }
  if (loc.length) {
    const q = el("div", "qitem"), d = el("div", "dial"), s = sv("svg", { viewBox: "0 0 62 38", "aria-hidden": "true" });
    s.append(sv("path", { d: "M6 34 A25 25 0 0 1 56 34", fill: "none", stroke: "#a89a7c", "stroke-width": 3, "stroke-dasharray": "3 4" }));
    const b = el("b", null, uiText("free")); b.style.color = "var(--muted)"; d.append(s, b);
    const info = el("div"); info.append(el("div", "nm", uiText("local_title")), el("div", "w", uiText("local_list_no_quota", { providers: loc.map(x => nice(x.name)).join(", ") })));
    q.append(d, info); list.append(q);
  }
  p.append(list);
  const b = mainBtn(uiText("check_now"), async () => {
    b.disabled = true; b.textContent = uiText("reading");
    try {
      const [st, r] = await api("/api/run", { id: "models", args: { refresh: true } });
      const warnings = (r.out || "").split("\n").filter(line => line.startsWith("aviso:") || line.startsWith("warning:"));
      if (st !== 200 || !r.ok) showErr(r.error ? r : {error: (r.out || "").split("\n").slice(-2).join(" ") || uiText("quota_read_failed")});
      else if (warnings.length) say(warnings.join(" · "), true);
      await refresh();
    } catch (e) { showErr({ error: String(e.message || e) }); }
    finally { b.disabled = false; b.textContent = uiText("check_now"); }
  }, "", "pq:leer");
  b.style.width = "100%"; b.style.marginTop = "18px"; p.append(b);

  const mHead = el("div", "mhead"), mSeg = el("div", "seg");
  mHead.append(el("h3", null, uiText("metrics_heading")));
  for (const [days, key] of [[7, "metrics_7d"], [30, "metrics_30d"]]) {
    const tb = el("button", null, uiText(key));
    tb.type = "button";
    tb.dataset.k = `pq:days:${days}`;
    tb.setAttribute("aria-pressed", String(metricsDays === days));
    tb.onclick = () => {
      if (metricsDays === days) return;
      metricsDays = days;
      renderPanel();
    };
    mSeg.append(tb);
  }
  mHead.append(mSeg);
  const mBox = el("div");
  mBox.id = "metricsBox";
  p.append(mHead, mBox);
  paintMetrics();
  loadMetrics(metricsDays, false);
}

/* =====================================================================================================
   Inicio del proyecto y ajustes
   ===================================================================================================== */
let pageSeq = 0;
async function renderPage() {
  const box = $("v-page");
  if (box.dataset.k === `${view.kind}:${view.project}` && box.contains(document.activeElement) && document.activeElement.tagName === "TEXTAREA") return;
  const my = ++pageSeq;
  if (view.kind === "home") {
    const [code, d] = await api("/api/project?project=" + encodeURIComponent(view.project));
    if (my !== pageSeq || view.kind !== "home") return;
    keepFocus(box, () => { box.textContent = ""; box.append(homeEl(code === 200 ? d : { instrucciones: "", conocimiento: [], error: d.error })); });
    paintProjectFolder(view.project, false);
  } else if (view.kind === "welcome") {
    if (box.dataset.k === `welcome:${view.project}` && box.querySelector(".wizard")) return;
    keepFocus(box, () => { box.textContent = ""; box.append(welcomeEl()); });
  } else {           // D46: se dibuja al momento; el sondeo no la rehace (perdía lo que tocabas); la salud llega después
    if (box.dataset.k === `settings:${view.project}` && box.querySelector(".settings")) { paintHealth(); return; }
    keepFocus(box, () => { box.textContent = ""; box.append(settingsEl()); });
    loadHealth(false);
  }
  box.dataset.k = `${view.kind}:${view.project}`;
}
function welcomeEl() {
  const project = view.project, wrap = el("div", "wizard");
  const head = el("div", "whead");
  head.append(el("h2", null, uiText("welcome_title")), el("p", "desc", uiText("welcome_subtitle")));
  const banner = el("div", "wbanner", uiText("checking_providers"));
  const body = el("div");
  const statusNote = el("p", "note");
  const foot = el("div", "wfoot");
  wrap.append(head, banner, body, statusNote, foot);

  const paint = async (initial) => {
    statusNote.className = "note";
    statusNote.textContent = initial ? "" : uiText("checking_providers");
    const data = initial || await loadProviderSetup();
    body.textContent = "";
    foot.textContent = "";
    if (!data) {
      banner.className = "wbanner";
      banner.textContent = uiText("setup_unavailable");
      statusNote.className = "note err";
      statusNote.textContent = uiText("setup_unavailable");
      foot.append(
        ghostBtn(uiText("check_again"), () => paint(), "w:refresh"),
        ghostBtn(uiText("welcome_skip"), () => openHome(project), "w:skip"),
      );
      return;
    }
    statusNote.textContent = "";
    const readyCount = data.ready.length;
    banner.className = "wbanner";
    if (readyCount > 0) banner.classList.add("ok");
    banner.textContent = readyCount === 1
      ? uiText("welcome_ready_banner_one")
      : readyCount > 1
        ? uiText("welcome_ready_banner_other", { count: readyCount })
        : uiText("welcome_need_one");

    const save = async payload => {
      statusNote.className = "note";
      statusNote.textContent = "";
      const [code, result] = await api("/api/provider-setup", { ...payload, project });
      if (code !== 200) {
        statusNote.className = "note err";
        statusNote.textContent = result.error || uiText("save_failed");
        return;
      }
      await Promise.all([refresh(), ensureSettings(project, true)]);
      await paint();
    };

    const steps = el("ol", "wsteps");

    // Step 1: Language
    const s1 = el("li", "wstep"), s1Body = el("div", "wbody");
    s1.classList.add("ok");
    s1Body.append(el("h3", null, uiText("welcome_step_lang")), el("p", "wdesc", uiText("welcome_step_lang_desc")), languageSegment(statusNote));
    s1.append(el("span", "dot", "1"), s1Body);
    steps.append(s1);

    // Step 2: Free local models
    const s2 = el("li", "wstep"), s2Body = el("div", "wbody");
    const hasLocalReady = data.local.some(x => x.ready);
    if (hasLocalReady) s2.classList.add("ok");
    else if (data.detected.length) s2.classList.add("on");
    s2Body.append(el("h3", null, uiText("welcome_step_local")), el("p", "wdesc", uiText("welcome_step_local_desc")));
    const configuredModels = new Set(data.local.filter(x => x.style === "ollama").map(x => x.model));
    if (data.local.length) {
      const list = el("div", "wclients");
      for (const local of data.local) {
        const row = el("div", "wclient");
        const st = el("span", "wst", `${local.model} · ${local.ready ? uiText("ready") : uiText("unavailable")}`);
        st.classList.add(local.ready ? "ok" : "warn");
        row.append(el("span", "wname", local.name), st);
        list.append(row);
      }
      s2Body.append(list);
    }
    if (data.detected.length) {
      s2Body.append(el("p", "note", uiText("welcome_ollama_pick")));
      const chips = el("div", "chain");
      for (const model of data.detected) {
        const added = configuredModels.has(model);
        const btn = el("button", "chip");
        btn.type = "button";
        btn.dataset.k = "w:ollama:" + model;
        btn.setAttribute("aria-pressed", String(added));
        btn.disabled = added;
        btn.append(el("span", "ord", added ? "✓" : "+"), model);
        if (added) btn.append(" · ", uiText("welcome_ollama_added"));
        else btn.onclick = () => save({ action: "local", model });
        chips.append(btn);
      }
      s2Body.append(chips);
    } else if (!data.local.length) {
      const none = el("p", "note");
      none.append(uiText("welcome_ollama_none"), " ", el("code", "wcode", uiText("welcome_ollama_cmd")));
      s2Body.append(none);
    }
    s2.append(el("span", "dot", "2"), s2Body);
    steps.append(s2);

    // Step 3: Paid plans
    const s3 = el("li", "wstep"), s3Body = el("div", "wbody");
    const hasPaidReady = data.clients.some(c => c.status === "ready" && c.enabled);
    const hasPaidSignedIn = data.clients.some(c => c.status === "ready");
    if (hasPaidReady) s3.classList.add("ok");
    else if (hasPaidSignedIn) s3.classList.add("on");
    s3Body.append(el("h3", null, uiText("welcome_step_paid")), el("p", "wdesc", uiText("welcome_step_paid_desc")));
    const clist = el("div", "wclients");
    for (const provider of data.clients) {
      const row = el("div", "wclient");
      row.append(el("span", "wname", nice(provider.name)));
      const st = el("span", "wst");
      if (provider.status === "ready" && provider.enabled) {
        st.classList.add("ok");
        st.textContent = `✓ ${uiText("ready")}`;
      } else if (provider.status === "ready") {
        st.classList.add("warn");
        st.textContent = `! ${uiText("paid_disabled")}`;
      } else if (provider.status === "signed_out") {
        st.classList.add("warn");
        st.append(`! ${uiText("welcome_run_login")} `, el("code", "wcode", provider.login));
      } else if (provider.status === "missing") {
        const link = el("a", null, uiText("install_instructions"));
        link.href = provider.install; link.target = "_blank"; link.rel = "noopener noreferrer";
        st.append(`○ ${uiText("welcome_not_installed")} · `, link);
      } else {
        st.textContent = `! ${uiText("status_unknown")}`;
      }
      row.append(st);
      clist.append(row);
    }
    s3Body.append(clist);
    const paidRow = el("div", "acts-row"), gateSlot = el("div");
    if (data.allow_commercial) {
      s3Body.append(el("p", "note", uiText("welcome_paid_active")));
      paidRow.append(ghostBtn(uiText("welcome_disable_paid"), () => save({ action: "paid", enabled: false }), "w:paid:off"));
    } else {
      paidRow.append(mainBtn(uiText("welcome_enable_paid"), () => {
        gateSlot.textContent = "";
        gateSlot.append(paidConfirmGate(
          () => save({ action: "paid", enabled: true }),
          () => { gateSlot.textContent = ""; },
        ));
      }, "", "w:paid:on"));
    }
    s3Body.append(paidRow, gateSlot);
    s3.append(el("span", "dot", "3"), s3Body);
    steps.append(s3);

    body.append(steps);

    const startBtn = mainBtn(uiText("welcome_start_chat"), () => newChat(project), "go", "w:start");
    startBtn.disabled = readyCount === 0;
    foot.append(
      startBtn,
      ghostBtn(uiText("check_again"), () => paint(), "w:refresh"),
      ghostBtn(uiText("welcome_skip"), () => openHome(project), "w:skip"),
    );
  };
  paint(providerSetup);
  return wrap;
}
const initCache = {};
const initSelection = {};
async function loadProjectInit(folder, force) {
  if (!folder) return null;
  if (!force && initCache[folder]) return initCache[folder];
  const [code, data] = await api("/api/project-init?path=" + encodeURIComponent(folder));
  if (code !== 200) return { error: data.error || uiText("init_err_path") };
  initCache[folder] = data;
  return data;
}
function projectFolderEl(project) {
  const sec = el("div", "proj-folder");
  sec.id = "projFolderBox";
  sec.dataset.project = project;
  return sec;
}
async function paintProjectFolder(project, force) {
  const box = $("projFolderBox");
  if (!box || box.dataset.project !== project) return;
  const folder = store.get("orqFolder:" + project, null);
  box.textContent = "";
  const head = el("h2", null, uiText("project_folder_heading"));
  const pickBtn = el("button", "ghost", uiText(folder ? "change_folder" : "link_folder"));
  pickBtn.type = "button";
  pickBtn.dataset.k = "h:folder";
  pickBtn.setAttribute("aria-haspopup", "true");
  pickBtn.setAttribute("aria-expanded", "false");
  pickBtn.onclick = async e => { e.stopPropagation(); await openFolderPicker(pickBtn); };
  head.append(pickBtn);
  if (folder) head.append(ghostBtn(uiText("check_folder"), () => paintProjectFolder(project, true), "h:folder-check"));
  box.append(head);
  if (!folder) {
    box.append(el("p", "muted", uiText("no_folder_linked")));
    return;
  }
  const pathRow = el("div", "init-path");
  pathRow.title = folder;
  pathRow.append(el("bdi", null, folder));
  const content = el("div", "init-box");
  content.append(el("p", "note", uiText("init_checking")));
  box.append(pathRow, content);

  const diag = await loadProjectInit(folder, force);
  if (!box.isConnected || box.dataset.project !== project || store.get("orqFolder:" + project, null) !== folder) return;
  content.textContent = "";
  if (!diag || diag.error) {
    const err = el("p", "note", (diag && diag.error) || uiText("init_err_path"));
    err.classList.add("err");
    content.append(err);
    return;
  }
  const stRow = el("div", "init-head");
  const badge = el("span", "init-badge", diag.status_label);
  badge.classList.add(diag.status === "ordenada" ? "ok" : "warn");
  stRow.append(badge);
  content.append(stRow);

  const okCount = diag.findings.filter(f => f.ok).length;
  const det = el("details");
  det.append(el("summary", null, uiText("init_findings_toggle", { ok: okCount, total: diag.findings.length })));
  const checks = el("div", "checks");
  for (const f of diag.findings) {
    checks.append(el("div", f.ok ? "ok" : "warn", `${f.ok ? "✓" : "!"} ${f.text}`));
  }
  det.append(checks);
  content.append(det);

  if (!diag.proposals.length) {
    const okMsg = el("p", "note", `✓ ${uiText("init_tidy_ready")}`);
    okMsg.classList.add("ok");
    content.append(okMsg);
    return;
  }

  content.append(el("p", "note", uiText("init_proposals_heading")));
  const propList = el("div", "init-props");
  const validNums = new Set(diag.proposals.map(x => x.n));
  const savedSel = initSelection[folder];
  const selected = savedSel
    ? new Set([...savedSel].filter(n => validNums.has(n)))
    : new Set(diag.proposals.filter(x => x.type !== "mover").map(x => x.n));
  initSelection[folder] = selected;
  const resMsg = el("p", "note");
  const applyBtn = mainBtn(uiText("init_apply_selected", { count: selected.size }), async () => {
    if (!selected.size) {
      resMsg.className = "note err";
      resMsg.textContent = uiText("init_select_one");
      return;
    }
    applyBtn.disabled = true;
    applyBtn.textContent = uiText("init_applying");
    resMsg.className = "note";
    resMsg.textContent = "";
    try {
      const [code, res] = await api("/api/project-init", {
        path: folder,
        approved: [...selected].sort((a, b) => a - b),
        confirm: true,
      });
      if (code !== 200) {
        resMsg.className = "note err";
        resMsg.textContent = res.error || uiText("error_generic");
        applyBtn.disabled = false;
        applyBtn.textContent = uiText("init_apply_selected", { count: selected.size });
        return;
      }
      initCache[folder] = res.diagnosis;
      delete initSelection[folder];
      const done = (res.results || []).filter(r => r.done).length;
      await paintProjectFolder(project, false);
      const refreshedBox = $("projFolderBox");
      if (refreshedBox) {
        const doneMsg = el("p", "note", uiText("init_applied_summary", { done, total: (res.results || []).length }));
        doneMsg.classList.add("ok");
        refreshedBox.append(doneMsg);
      }
    } catch (e) {
      resMsg.className = "note err";
      resMsg.textContent = String(e.message || e);
      applyBtn.disabled = false;
      applyBtn.textContent = uiText("init_apply_selected", { count: selected.size });
    }
  }, "go", "h:init-apply");
  const syncApply = () => {
    applyBtn.disabled = selected.size === 0;
    applyBtn.textContent = uiText("init_apply_selected", { count: selected.size });
  };
  for (const prop of diag.proposals) {
    const row = el("label", "init-item"), chk = el("input"), txt = el("span");
    chk.type = "checkbox";
    chk.checked = selected.has(prop.n);
    chk.onchange = () => {
      if (chk.checked) selected.add(prop.n); else selected.delete(prop.n);
      syncApply();
    };
    txt.append(prop.type_label, " ", el("code", null, prop.path), el("span", "muted", prop.reason));
    row.append(chk, txt);
    propList.append(row);
  }
  syncApply();
  const acts = el("div", "acts-row");
  acts.append(applyBtn);
  content.append(propList, acts, resMsg);
}
const openHidden = new Set();
const FICHA_HEADINGS = [
  [/^##\s+Objetivo\s*$/gm, "brief_sec_goal"],
  [/^##\s+Decisiones\s*$/gm, "brief_sec_decisions"],
  [/^##\s+Hecho\s*$/gm, "brief_sec_done"],
  [/^##\s+Pendiente\s*$/gm, "brief_sec_pending"],
  [/^##\s+Archivos clave\s*$/gm, "brief_sec_files"],
  [/^##\s+Reglas\s*$/gm, "brief_sec_rules"],
];
function localizeFichaText(text) {
  let out = text || "";
  for (const [re, key] of FICHA_HEADINGS) out = out.replace(re, () => "## " + uiText(key));
  return out;
}
function projectFicha(project, data) {
  const section = el("section", "project-ficha"), title = el("h2", null, uiText("where_we_are"));
  const text = data.ficha || "";
  const shown = localizeFichaText(text);
  const body = shown ? answerEl(shown, false) : el("p", "muted", uiText("no_project_brief"));
  title.append(ghostBtn(uiText("edit"), () => {
    const form = el("form"), input = el("textarea"), status = el("p", "note");
    input.value = shown || ["brief_sec_goal", "brief_sec_decisions", "brief_sec_done", "brief_sec_pending", "brief_sec_files", "brief_sec_rules"]
      .map(key => "## " + uiText(key)).join("\n\n");
    input.maxLength = 2500; input.rows = 12; input.setAttribute("aria-label", uiText("project_brief_label"));
    const save = el("button", "btn go", uiText("save")); save.type = "submit";
    const cancel = ghostBtn(uiText("cancel"), () => form.replaceWith(body), "ficha:cancelar");
    const acts = el("div", "acts-row");
    acts.append(save, cancel);
    form.append(input, acts, status);
    form.onsubmit = async event => {
      event.preventDefault();
      save.disabled = true;
      try {
        const [code, result] = await api("/api/ficha", { project, texto: input.value, anterior: text });
        if (code !== 200) { status.textContent = result.error; return; }
        input.blur();
        if (view.kind === "home" && view.project === project) await renderPage();
      } catch (e) { status.textContent = String(e.message || e); }
      finally { save.disabled = false; }
    };
    if (body.isConnected) { body.replaceWith(form); input.focus(); }
  }, "ficha:editar"), ghostBtn(uiText("update_now"), () => {
    if (!chatsOf(project).length) { say(uiText("brief_no_chats_hint")); return; }
    return run("brief", { proyecto: project, accion: "update" },
      async () => { if (view.kind === "home" && view.project === project) await renderPage(); });
  }, "ficha:actualizar"));
  section.append(title, body);
  if (data.ficha_historial?.length) {
    const history = el("details"), versions = el("ul", "clist"), content = el("div");
    history.append(el("summary", null, uiText("brief_history")), versions, content);
    let request = 0;
    for (const { version, chars } of data.ficha_historial) {
      const item = el("li");
      item.append(ghostBtn(uiText("version_chars", { version, chars }), async () => {
        const my = ++request;
        const [code, result] = await api(`/api/ficha?project=${encodeURIComponent(project)}&version=${encodeURIComponent(version)}`);
        if (my === request) content.replaceChildren(code === 200 ? answerEl(result.texto, false) : el("p", "warn", result.error));
      }, `ficha:${version}`));
      versions.append(item);
    }
    section.append(history);
  }
  return section;
}
function homeEl(d) {
  const p = view.project, list = chatsOf(p), wrap = el("div", "home");
  const left = el("section");
  left.append(projectFicha(p, d));
  const plans = S.tasks.filter(t => t.project === p && t.kind === "plan").length, agents = S.tasks.filter(t => t.project === p && t.kind === "agent").length;
  const parts = [uiText(list.length === 1 ? "chats_count_one" : "chats_count_other", { count: list.length })];
  if (plans) parts.push(uiText(plans === 1 ? "plans_count_one" : "plans_count_other", { count: plans }));
  if (agents) parts.push(uiText(agents === 1 ? "agent_jobs_one" : "agent_jobs_other", { count: agents }));
  left.append(el("p", "desc", list.length ? uiText("recent_activity_summary", { summary: parts.join(", "), ago: ago(list[0].last) })
    : uiText("project_no_chats")));
  const h = el("h2", null, uiText("chats_heading")); h.append(ghostBtn(uiText("plus_new_chat"), async () => newChat(p), "h:nuevo")); left.append(h);
  const ul = el("ul", "clist");
  for (const s of list) {
    const li = el("li"); li.tabIndex = 0; li.setAttribute("role", "button"); li.dataset.k = `hc:${s.session}`;
    const rec = (s.recent || [])[0], live = liveSession(p, s.session);
    li.append(el("span", "ti", (s.pinned ? "◆ " : "") + (s.title || s.session)),
      el("span", "su", live ? uiText("model_working_now") : rec ? uiText("last_objective", { text: rec.objective }) : uiText(s.n === 1 ? "turns_one" : "turns_other", { count: s.n })),
      el("span", "wh", live ? uiText("time_now") : ago(s.last)));
    li.onclick = () => openChat(p, s.session);
    li.onkeydown = e => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); openChat(p, s.session); } };
    ul.append(li);
  }
  if (list.length) left.append(ul);
  for (const [estado, label, help] of [["archivado", uiText("archived"), uiText("archived_help")],
    ["eliminado", uiText("trash"), uiText("trash_help")]]) {
    const hid = hiddenOf(p, estado); if (!hid.length) continue;
    const det = el("details", "hidden-chats"), sm = el("summary"); sm.append(`${label} (${hid.length})`); det.append(sm, el("p", "muted", help));
    det.open = openHidden.has(estado);                   // el sondeo rehace la página: lo desplegado sigue desplegado
    det.ontoggle = () => { if (det.open) openHidden.add(estado); else openHidden.delete(estado); };
    const hl = el("ul", "clist");
    for (const s of hid) {
      const li = el("li", "off"); li.append(el("span", "ti", s.title || s.session), el("span", "su", `${uiText(s.n === 1 ? "turns_one" : "turns_other", { count: s.n })}, ${ago(s.last)}`));
      const r = el("span", "wh"); r.append(ghostBtn(uiText("restore"), () => chatState(p, s, null), `hr:${s.session}`));
      if (estado === "archivado") r.append(ghostBtn(uiText("move_to_trash"), () => chatState(p, s, "eliminado"), `hb:${s.session}`));
      li.append(r); hl.append(li);
    }
    det.append(hl); left.append(det);
  }
  const aside = el("section", "aside");
  aside.append(projectFolderEl(p));
  const hi = el("h2", null, uiText("instructions")), ip = el("p", "clamp", d.instrucciones || uiText("no_instructions"));
  if (!d.instrucciones) ip.classList.add("muted");
  hi.append(ghostBtn(uiText("edit_lower"), async () => {
    const ta = el("textarea"); ta.value = d.instrucciones || ""; ta.setAttribute("aria-label", uiText("project_instructions_label"));
    const msg = el("p", "note"), r = el("div", "acts-row");
    r.append(mainBtn(uiText("save"), async () => {
      const [c, x] = await api("/api/project", { project: p, instrucciones: ta.value });
      if (c !== 200) { msg.className = "note err"; msg.textContent = x.error || uiText("error_generic"); return; }
      d.instrucciones = ta.value; $("v-page").dataset.k = ""; renderPage();
    }, "go", "h:guardar"), mainBtn(uiText("cancel"), async () => { $("v-page").dataset.k = ""; renderPage(); }, "", "h:cancelar"));
    ip.replaceWith(ta); hi.lastChild.hidden = true; ta.after(r, msg); ta.focus();
  }, "h:editar"));
  aside.append(hi, ip);
  const hk = el("h2", null, uiText("knowledge")), kin = el("input"); kin.type = "file"; kin.multiple = true; kin.hidden = true;
  kin.accept = ".md,.txt,.py,.json,.csv,.toml,.yaml,.yml,.html,.js,.ts,.css,.sql";
  kin.onchange = () => { addKnowledge([...kin.files]); kin.value = ""; };
  hk.append(ghostBtn(uiText("add_lower"), async () => kin.click(), "h:anadir")); aside.append(hk, kin);
  for (const f of d.conocimiento || []) { const k = el("div", "kf"); k.append(el("span", null, f.nombre), el("span", null, f.bytes >= 1024 ? `${Math.round(f.bytes / 1024)} KB` : `${f.bytes} B`)); aside.append(k); }
  if (!(d.conocimiento || []).length) aside.append(el("p", "muted", uiText("no_knowledge_files")));
  aside.append(el("p", "note", "")); aside.lastChild.id = "knowMsg";
  const hw = el("h2", null, uiText("who_works")); hw.append(ghostBtn(uiText("change_lower"), async () => openSettings(p), "h:cambiar")); aside.append(hw, crewEl(p), projectBundleEl(p));
  wrap.append(left, aside);
  return wrap;
}
function projectBundleEl(project) {
  const sec = el("div", "bundle-box"), msg = el("p", "note"), slot = el("div");
  const head = el("h2", null, uiText("bundle_heading"));
  const fin = el("input");
  fin.type = "file"; fin.accept = ".zip,application/zip"; fin.hidden = true;
  fin.onchange = async () => {
    const f = fin.files && fin.files[0];
    fin.value = "";
    if (!f) return;
    msg.className = "note";
    msg.textContent = uiText("bundle_importing");
    try {
      const r = await fetch("/api/project-bundle/import?project=" + encodeURIComponent(project), {
        method: "POST",
        body: f,
        headers: { "Content-Type": "application/zip", "X-Synodia-Token": TOKEN },
      });
      const res = await r.json();
      if (r.status !== 200) throw new Error(res.error || uiText("error_generic"));
      await refresh();
      $("v-page").dataset.k = "";
      await renderPage();
      say(uiText("bundle_imported_ok", {
        knowledge: res.knowledge_added || 0,
        notes: res.notes_added || 0,
        turns: res.turns_added || 0,
      }));
    } catch (e) {
      msg.className = "note err";
      msg.textContent = String(e.message || e);
    }
  };
  const showPreview = async () => {
    slot.textContent = "";
    msg.className = "note";
    msg.textContent = uiText("bundle_exporting");
    const [code, prev] = await api("/api/project-bundle/preview?project=" + encodeURIComponent(project));
    msg.textContent = "";
    if (code !== 200) {
      msg.className = "note err";
      msg.textContent = prev.error || uiText("error_generic");
      return;
    }
    const card = el("div", "bundle-prev");
    card.append(el("div", "muted", uiText("bundle_preview_lead")));
    const row = (label, val) => {
      const r = el("div", "bp-row");
      r.append(el("span", null, label), el("span", null, val));
      return r;
    };
    const kBytes = (prev.knowledge || []).reduce((n, x) => n + (x.bytes || 0), 0);
    card.append(
      row(uiText("cli_bundle_brief"), prev.brief?.present ? uiText("cli_bundle_present_chars", { chars: prev.brief.chars }) : uiText("cli_bundle_absent")),
      row(uiText("cli_bundle_instructions"), prev.instructions?.present ? uiText("cli_bundle_present_chars", { chars: prev.instructions.chars }) : uiText("cli_bundle_absent")),
      row(uiText("cli_bundle_knowledge"), (prev.knowledge || []).length ? uiText("cli_bundle_knowledge_count", { count: prev.knowledge.length, bytes: kBytes }) : uiText("cli_bundle_absent")),
    );
    if ((prev.knowledge || []).length) {
      card.append(el("div", "bp-files", prev.knowledge.map(k => k.name).join(", ")));
    }
    card.append(
      row(uiText("cli_bundle_notes"), prev.notes?.count ? uiText("cli_bundle_notes_count", { count: prev.notes.count }) : uiText("cli_bundle_absent")),
      row(uiText("cli_bundle_chats"), prev.chats?.sessions ? uiText("cli_bundle_chats_count", { sessions: prev.chats.sessions, turns: prev.chats.turns, answers: prev.chats.answers }) : uiText("cli_bundle_absent")),
    );
    const red = prev.redactions || { secrets: 0, paths: 0 };
    const hasRed = (red.secrets || 0) + (red.paths || 0) > 0;
    card.append(el("div", hasRed ? "bp-warn" : "bp-ok", hasRed
      ? uiText("cli_bundle_redactions_summary", { secrets: red.secrets, paths: red.paths })
      : uiText("cli_bundle_redactions_clean")));
    for (const ex of prev.excluded_knowledge || []) {
      card.append(el("div", "bp-warn", `${ex.name}: ${ex.reason}`));
    }
    const acts = el("div", "acts-row");
    if (prev.empty) {
      card.append(el("p", "muted", uiText("bundle_empty_note")));
    } else {
      acts.append(mainBtn(uiText("bundle_download_btn"), async () => {
        const r = await fetch(`/api/project-bundle?project=${encodeURIComponent(project)}&confirm=1`, {
          headers: { "X-Synodia-Token": TOKEN },
        });
        if (r.status !== 200) {
          const err = await r.json().catch(() => ({}));
          msg.className = "note err";
          msg.textContent = err.error || uiText("error_generic");
          return;
        }
        const blob = await r.blob(), url = URL.createObjectURL(blob), a = el("a");
        a.href = url; a.download = `${project.replace(/[^\w.-]+/g, "_")}-synodia.zip`;
        document.body.append(a); a.click(); a.remove();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
        slot.textContent = "";
        msg.className = "note ok";
        msg.textContent = uiText("bundle_exported_ok", { project });
      }, "go", "h:bundle-dl"));
    }
    acts.append(ghostBtn(uiText("cancel"), () => { slot.textContent = ""; }, "h:bundle-cancel"));
    card.append(acts);
    slot.append(card);
  };
  const btnRow = el("div", "acts-row");
  btnRow.append(
    mainBtn(uiText("bundle_export_btn"), showPreview, "", "h:bundle-exp"),
    ghostBtn(uiText("bundle_import_btn"), () => fin.click(), "h:bundle-imp"),
  );
  sec.append(head, el("p", "muted", uiText("bundle_help")), btnRow, fin, slot, msg);
  return sec;
}
function crewEl(p) {
  const s = settingsCache[p], box = el("div", "crew");
  if (!s) { box.append(el("span", "muted", uiText("reading"))); return box; }
  const chip = n => { const x = el("span", "p"), o = icon("o-proj"); o.style.color = n === s.orquestacion.cadena[0] ? "#f0b046" : (S.providers.find(q => q.name === n) || {}).commercial ? "#c9a45c" : "#a89a7c"; x.append(o, nice(n)); return x; };
  const r1 = el("div"); r1.append(el("em", null, uiText("orchestrates_cap")));
  const [first, ...rest] = s.orquestacion.cadena;
  if (first) { const c = el("button", "p pick"); c.type = "button"; c.id = "crewOrch"; c.dataset.k = "crew:orch"; c.title = uiText("change_orchestrator_short");
    const o = icon("o-proj"); o.style.color = "#f0b046"; c.append(o, nice(first), icon("i-down"));
    c.onclick = e => { e.stopPropagation(); orchMenu(c, p); }; r1.append(c); }
  if (rest.length) { r1.append(el("span", null, uiText("if_no_quota"))); rest.forEach((n, i) => r1.append(el("span", "p", nice(n) + (i < rest.length - 1 ? "," : "")))); }
  const r2 = el("div"); r2.append(el("em", null, uiText("executors_cap"))); s.orquestacion.ejecutores.forEach(n => r2.append(chip(n)));
  const r3 = el("div"); r3.append(el("em", null, uiText("permissions")), permLabel(s.permisos.modo));
  box.append(r1, r2, r3); return box;
}
async function addKnowledge(list) {
  const out = [];
  for (const f of list) { try { await uploadText(f, view.project); out.push(uiText("file_added", { name: f.name })); } catch (e) { out.push(String(e.message || e)); } }
  $("v-page").dataset.k = ""; await renderPage();
  const n = $("knowMsg"); if (n) n.textContent = out.join(" · ");
}
const PERM = { preguntar: "perm_ask", lectura: "perm_read", edicion: "perm_edit", plan: "perm_plan" };
const PERM_HELP = { preguntar: "perm_help_ask", lectura: "perm_help_read", edicion: "perm_help_edit", plan: "perm_help_plan" };
const permLabel = m => PERM[m] ? uiText(PERM[m]) : m;
const permHelp = m => PERM_HELP[m] ? uiText(PERM_HELP[m]) : "";
let healthCache = null, healthBusy = false;
async function loadHealth(force) {
  if (healthBusy || (healthCache && !force && Date.now() - healthCache.at < 60000)) { paintHealth(); return; }
  healthBusy = true; paintHealth();
  try { const [code, h] = await api("/api/health"); healthCache = { at: Date.now(), h: code === 200 ? h : null }; }
  finally { healthBusy = false; paintHealth(); }
}
function paintHealth() {
  const box = $("healthBox"); if (!box) return;
  box.textContent = "";
  const h = healthCache && healthCache.h;
  const head = el("h2", null, uiText("health_heading"));
  head.append(ghostBtn(healthBusy ? uiText("checking") : uiText("check_again_lower"), async () => loadHealth(true), "s:salud"));
  box.append(head);
  if (!h) { box.append(el("p", "muted", healthBusy ? uiText("checking_health_detail") : uiText("health_check_failed"))); return; }
  const ch = el("div", "checks");
  for (const c of h.checks) ch.append(el("div", c.s === "ok" ? "ok" : c.s === "fallo" ? "bad" : "warn", `${c.s === "ok" ? "✓" : c.s === "fallo" ? "✗" : "!"} ${c.what}: ${c.detail}`));
  box.append(ch, el("h2", null, uiText("proposed_memory_heading", { count: h.pending.length })));
  if (!h.pending.length) box.append(el("p", "muted", uiText("nothing_pending")));
  for (const n of h.pending) {
    const d = el("div", "prop");
    const kindLabel = MEMO_KIND[n.kind] ? uiText(MEMO_KIND[n.kind]) : n.kind;
    d.append(el("div", "muted", uiText("proposal_meta", { kind: kindLabel, project: n.project, source: n.source || "?" })), el("div", null, n.text));
    const rr = el("div", "acts-row");
    rr.append(mainBtn(uiText("accept"), () => memoryAct(n.id, "accept"), "", `m${n.id}:si`), mainBtn(uiText("reject"), () => memoryAct(n.id, "reject"), "", `m${n.id}:no`));
    d.append(rr); box.append(d);
  }
}
function settingsEl() {
  const p = view.project, wrap = el("div", "home one settings"), sec = el("section");
  if (!settingsCache[p]) { sec.append(el("p", "muted", uiText("reading_settings"))); ensureSettings(p).then(() => { $("v-page").dataset.k = ""; renderPage(); }); wrap.append(sec); return wrap; }
  const msg = el("p", "note");
  const info = n => S.providers.find(q => q.name === n) || {};
  const sorted = () => [...settingsCache[p].proveedores].sort((a, b) => !!info(b).commercial - !!info(a).commercial
    || (remaining(info(b)) ?? -1) - (remaining(info(a)) ?? -1) || nice(a).localeCompare(nice(b)));
  const save = async (body, text) => {           // cada cambio se guarda al momento, sin botón «Guardar»
    const [c, x] = await api("/api/settings", Object.assign({ project: p }, body));
    if (c !== 200) { msg.className = "note err"; msg.textContent = x.error || uiText("error_generic"); return; }
    settingsCache[p] = x; msg.className = "note ok"; msg.textContent = uiText("saved_detail", { detail: text(x) });
    paint();
  };
  const body = el("div");
  const paint = () => keepFocus(body, () => {
    body.textContent = "";
    const s = settingsCache[p], cad = s.orquestacion.cadena, cur = cad[0];
    // 1. quién orquesta: una tarjeta por modelo, un clic
    const h1 = el("h2", null, uiText("who_orchestrates"));
    body.append(h1, el("p", "desc", uiText("orchestrator_desc")));
    const g = el("div", "orchs");
    for (const n of sorted()) {
      const pr = info(n), r = remaining(pr), b = el("button", "ocard"); b.type = "button"; b.dataset.k = "so:" + n;
      b.setAttribute("aria-pressed", String(n === cur));
      const d = el("span", "dial" + (isLow(r) ? " low" : "")); d.append(dialSvg(pr.commercial ? r : null, 34, 21));
      const t = el("span"); t.append(el("span", "nm", nice(n)), el("span", "sb", n === cur ? uiText("orchestrating_now") : pr.commercial ? (r != null ? uiText("quota_percent_inline", { remaining: Math.round(r) }) : uiText("paid")) : uiText("local_no_quota")));
      b.append(d, t);
      b.onclick = () => n !== cur && save({ cadena: [n, ...cad.filter(x => x !== n)] }, x => uiText("provider_orchestrates", { provider: nice(x.orquestacion.cadena[0]) }));
      g.append(b);
    }
    body.append(g);
    // 2. relevo
    body.append(el("h2", null, uiText("if_out_of_quota")), el("p", "desc", uiText("relay_desc")));
    const rl = el("ol", "relay");
    cad.slice(1).forEach((n, i) => {
      const li = el("li"); li.append(el("span", "ord", `${i + 2}.`), el("span", "nm", nice(n)));
      if (i > 0) li.append(ghostBtn(uiText("move_up"), () => { const c = [...cad]; [c[i], c[i + 1]] = [c[i + 1], c[i]]; return save({ cadena: c }, x => uiText("relay_saved", { list: x.orquestacion.cadena.slice(1).map(nice).join(" → ") })); }, `rl:up:${n}`));
      li.append(ghostBtn(uiText("remove_lower"), () => save({ cadena: cad.filter(x => x !== n) }, x => uiText("relay_saved", { list: x.orquestacion.cadena.slice(1).map(nice).join(" → ") || uiText("none") })), `rl:x:${n}`));
      rl.append(li);
    });
    if (cad.length < 2) rl.append(el("li", "muted", uiText("no_relay")));
    body.append(rl);
    const add = sorted().filter(n => !cad.includes(n));
    if (add.length) { const a = el("div", "tchips"); a.append(el("span", "lbl", uiText("add_colon")));
      for (const n of add) { const c = el("button", "chip"); c.type = "button"; c.dataset.k = "ra:" + n; c.append("+ " + nice(n));
        c.onclick = () => save({ cadena: [...cad, n] }, x => uiText("relay_saved", { list: x.orquestacion.cadena.slice(1).map(nice).join(" → ") })); a.append(c); }
      body.append(a); }
    // 3. ejecutores
    body.append(el("h2", null, uiText("who_executes_steps")), el("p", "desc", uiText("executors_desc")));
    const ex = el("div", "tchips");
    for (const n of sorted()) { const e = el("button", "chip"); e.type = "button"; e.dataset.k = "se:" + n; e.append(nice(n));
      const on = s.orquestacion.ejecutores.includes(n); e.setAttribute("aria-pressed", String(on));
      e.onclick = () => { const list = on ? s.orquestacion.ejecutores.filter(x => x !== n) : [...s.orquestacion.ejecutores, n];
        if (!list.length) { msg.className = "note err"; msg.textContent = uiText("keep_at_least_one"); return; }
        save({ ejecutores: list }, x => uiText("executors_saved", { list: x.orquestacion.ejecutores.map(nice).join(", ") })); };
      ex.append(e); }
    body.append(ex);
    // 4. permisos, umbral, avisos
    const grid = el("div", "set");
    const sm = el("div", "seg");
    for (const m of s.modos) { const b = el("button", null, permLabel(m)); b.type = "button"; b.dataset.k = "sm:" + m;
      b.setAttribute("aria-pressed", String(s.permisos.modo === m)); b.onclick = () => save({ modo: m }, x => permLabel(x.permisos.modo)); sm.append(b); }
    const mb = el("div"); mb.append(sm, el("span", "help", permHelp(s.permisos.modo)));
    const su = el("div", "seg"), steps = [null, 5000, 20000, 50000, 100000], u = s.permisos.umbral_tokens ?? null;
    if (u != null && !steps.includes(u)) steps.push(u);
    for (const v of steps) { const b = el("button", null, v == null ? uiText("no_threshold") : kfmt(v)); b.type = "button"; b.dataset.k = "su:" + v;
      b.setAttribute("aria-pressed", String(u === v)); b.onclick = () => save({ umbral_tokens: v }, x => x.permisos.umbral_tokens == null ? uiText("no_threshold") : uiText("threshold_saved", { count: kfmt(x.permisos.umbral_tokens) })); su.append(b); }
    const ub = el("div"); ub.append(su, el("span", "help", uiText("threshold_help")));
    const nt = el("div"), nl = el("label"), nc = el("input"); nc.type = "checkbox"; nc.checked = notifyOn; nc.style.accentColor = "var(--brass)";
    nc.onchange = async () => {
      if (nc.checked && "Notification" in window && Notification.permission !== "granted") await Notification.requestPermission();
      notifyOn = nc.checked && "Notification" in window && Notification.permission === "granted";
      nc.checked = notifyOn; store.set("orqNotify", notifyOn);
    };
    nl.append(nc, " ", uiText("notify_when_hidden")); nt.append(nl);
    const lab = t => el("span", null, t);
    grid.append(lab(uiText("permissions")), mb, lab(uiText("spend_threshold")), ub, lab(uiText("notifications")), nt);
    const testBox = el("div", "test-cfg"), testRow = el("div", "acts-row"), argv = el("textarea"), timeout = el("input");
    argv.value = s.permisos.pruebas ? JSON.stringify(s.permisos.pruebas) : "";
    argv.setAttribute("aria-label", uiText("test_cmd_aria"));
    argv.placeholder = '["python", "-B", "-m", "unittest", "discover", "-s", "tests", "-q"]';
    timeout.type = "number"; timeout.min = 1; timeout.max = 3600;
    timeout.value = s.permisos.pruebas_timeout_s ?? 600;
    timeout.setAttribute("aria-label", uiText("test_timeout_aria"));
    testRow.append(timeout, " ", uiText("seconds"), mainBtn(uiText("save_command"), async () => {
      let args;
      try { args = argv.value.trim() ? JSON.parse(argv.value) : null; }
      catch { msg.textContent = uiText("test_cmd_json_err"); return; }
      await save({ pruebas: args, pruebas_timeout_s: Number(timeout.value) }, () => uiText("test_command_saved"));
    }, "", "settings:pruebas"));
    testBox.append(argv, testRow);
    body.append(el("h2", null, uiText("permissions_and_notifications")), grid, el("h2", null, uiText("project_tests")), testBox);
  });
  paint();
  const hb = el("div"); hb.id = "healthBox";
  sec.append(el("p", "desc", uiText("settings_lead", { project: p })), providerControls(p), body, msg, hb);
  wrap.append(sec); return wrap;
}
async function memoryAct(id, action) {
  const [code, r] = await api("/api/memory", { id, action }); if (code !== 200) showErr(r);
  loadHealth(true);
}
$("settingsBtn").onclick = () => openSettings();
$("palBtn").onclick = () => { if (window.Palette) Palette.open({}); };
$("newChat").onclick = () => newChat();

/* =====================================================================================================
   Atajos y avisos
   ===================================================================================================== */
const KEYS = [["Enter", uiText("key_send")], ["Esc", uiText("key_esc")], ["Ctrl K", uiText("key_palette")],
  ["Alt N", uiText("key_new_chat")], ["Ctrl Shift F", uiText("key_search")], ["Ctrl B", uiText("key_panel")], ["Ctrl ,", uiText("key_settings")], ["F1", uiText("key_help")]];
for (const [k, d] of KEYS) { const tr = el("tr"), td = el("td"); td.append(el("kbd", null, k)); tr.append(td, el("td", null, d)); $("keysT").append(tr); }
function stopCurrent() {
  if (view.kind !== "chat") return;
  const live = turns.filter(t => LIVE.includes(t.status));
  if (live.length) cancel(live[live.length - 1].id);
}
let keysPrevFocus = null;
function openKeys() {
  keysPrevFocus = document.activeElement;
  $("keys").hidden = false;
  $("keysClose").focus();
}
function closeKeys() {
  $("keys").hidden = true;
  if (keysPrevFocus && keysPrevFocus.isConnected && keysPrevFocus.focus) keysPrevFocus.focus();
  keysPrevFocus = null;
}
$("keysClose").onclick = closeKeys;
document.addEventListener("keydown", e => {
  if (e.defaultPrevented || document.querySelector(".rv-dr:not(.rv-inline)") || document.querySelector("#synodia-palette[open]")) return;
  const k = e.key.length === 1 ? e.key.toLowerCase() : e.key, ctrl = e.ctrlKey || e.metaKey;
  if (ctrl && !e.altKey && !e.shiftKey && k === "k") { e.preventDefault(); if (window.Palette) Palette.open({}); }
  else if (ctrl && e.shiftKey && !e.altKey && k === "f") { e.preventDefault(); $("q").focus(); $("q").select(); }
  else if (e.altKey && !ctrl && k === "n") { e.preventDefault(); newChat(); }
  else if (ctrl && !e.altKey && k === "b") { e.preventDefault(); $("toggle").click(); }
  else if (ctrl && !e.altKey && k === ",") { e.preventDefault(); openSettings(); }
  else if (k === "F1") { e.preventDefault(); $("keys").hidden ? openKeys() : closeKeys(); }
  else if (k === "Escape") {
    if (!$("keys").hidden) { closeKeys(); return; }
    if (["menu", "fmenu", "moreMenu", "ctx"].some(m => !$(m).hidden)) {
      const opener = !$("ctx").hidden ? ctxAnchor : !$("fmenu").hidden ? (folderAnchor || $("folder")) : !$("moreMenu").hidden ? $("moreBtn") : $("mbtn");
      hideMenus();
      if (opener && opener.isConnected && opener.focus) opener.focus();
      return;
    }
    if (!$("gate").hidden) { closeGate(); return; }
    if ($("panel").contains(document.activeElement)) { closePanel(); return; }
    const a = document.activeElement;
    if (a === document.body || a === $("prompt")) stopCurrent();
  }
});
let notifyOn = store.get("orqNotify", false) && "Notification" in window && Notification.permission === "granted";
let wasLive = null;
function notifyDone() {
  const live = new Set(S.attempts.filter(a => LIVE.includes(a.status)).map(a => a.task_id));
  if (wasLive && notifyOn && document.hidden)
    for (const id of wasLive) {
      const t = S.tasks.find(x => x.id === id);
      if (live.has(id) || !t) continue;
      const n = new Notification(`Synodia · ${DONE.includes(t.status) ? uiText("complete") : t.status}`, { body: (t.objective || "").slice(0, 140), tag: id });
      n.onclick = () => { window.focus(); if (t.session) openChat(t.project || "general", t.session); n.close(); };
    }
  wasLive = live;
}

/* arranque */
setMode(mode);
paintChips();
bootAuth().then(() => refresh()).then(async () => {
  paintFolder(); paintHint(); poll();
  if (!sessions.length && (await loadProviderSetup())?.ready.length === 0 && view.kind !== "settings" && view.kind !== "welcome") openWelcome();
}).catch(e => { if (e.message !== "403") $("where").textContent = uiText("connection_failed"); });
