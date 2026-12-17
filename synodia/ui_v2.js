"use strict";
const uiText = (key, values) => globalThis.synodiaLocale.text(key, values);
/* Synodia · interfaz v2, dirección «Planetario» (D43). Lógica de la página ui_v2.html.
   - Los datos entran como texto o nodos, nunca como HTML.
   - Sin animaciones: en reposo no hay temporizadores de dibujo; el sondeo (1,2–4 s) solo corre con la ventana
     visible, y el reloj de «N s» solo mientras algo trabaja.
   - Nada que se pueda elegir se escribe: proyectos, chats, modelos, carpetas y ajustes se eligen.
   - `api`, `poll` y `showErr` son globales a propósito: review.js y palette.js los usan. */

// El token llega en el fragmento (#t=…), que el navegador no envía al servidor; se guarda en la pestaña.
const TOKEN = (() => {
  const m = location.hash.match(/t=([\w-]+)/);
  if (m) { sessionStorage.setItem("orqToken", m[1]); history.replaceState(null, "", location.pathname + location.search); }
  return sessionStorage.getItem("orqToken") || "";
})();
addEventListener("hashchange", () => { if (/t=[\w-]+/.test(location.hash)) location.reload(); });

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
  if (s < 120) return "ahora";
  if (s < 3600) return `hace ${Math.round(s / 60)} min`;
  if (today(t)) return `hace ${Math.round(s / 3600)} h`;
  if (new Date(t * 1000).toDateString() === new Date(Date.now() - 864e5).toDateString()) return "ayer";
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
let imgs = [], files = [], gateReq = null;

/* ---------- API (global: la usan review.js y palette.js) ---------- */
async function api(path, body) {
  const raw = body instanceof Blob;
  const opt = body ? { method: "POST", headers: { "Content-Type": raw ? (body.type || "application/octet-stream") : "application/json",
    "X-Synodia-Token": TOKEN }, body: raw ? body : JSON.stringify(body) } : { headers: { "X-Synodia-Token": TOKEN } };
  const r = await fetch(path, opt);
  if (r.status === 403) {        // token de otra ejecución de `synodia app`: no se reutiliza
    sessionStorage.removeItem("orqToken"); noToken = true;
    $("where").textContent = "sin token: abre la ventana con `synodia app`"; throw new Error("403"); }
  let data;
  try { data = await r.json(); } catch (e) { data = { error: `respuesta no válida del servidor (${r.status})` }; }
  return [r.status, data];
}
function showErr(r) { say((r && (r.error || r.out)) || "error", true); }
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
let providerSetup = null;
async function loadProviderSetup() {
  const [status, data] = await api("/api/provider-setup");
  if (status === 200) providerSetup = data;
  return providerSetup;
}
function providerControls(project) {
  const block = el("section"), output = el("p", "note");
  block.append(el("h2", null, uiText("model_settings")), output);
  const localeRow = el("label", "acts-row"), localeSelect = el("select");
  for (const [value, key] of [["en", "english"], ["es", "spanish"]]) {
    const option = el("option", null, uiText(key));
    option.value = value;
    localeSelect.append(option);
  }
  localeSelect.value = globalThis.synodiaLocale.language;
  localeSelect.onchange = async () => {
    localeSelect.disabled = true;
    try {
      const [code, result] = await api("/api/provider-setup", { action: "language", language: localeSelect.value });
      if (code !== 200) throw Error(result.error || uiText("save_failed"));
      location.reload();
    } catch (error) {
      output.textContent = error.message;
      localeSelect.value = globalThis.synodiaLocale.language;
      localeSelect.disabled = false;
    }
  };
  localeRow.append(uiText("language"), localeSelect);
  block.append(localeRow);
  const paint = async (initial) => {
    block.querySelector(".provider-options")?.remove();
    output.textContent = uiText("checking_providers");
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
      const paid = el("label"), check = el("input");
      check.type = "checkbox"; check.checked = data.allow_commercial;
      check.onchange = async () => {
        if (check.checked && !confirm(uiText("confirm_paid"))) { check.checked = false; return; }
        await save({ action: "paid", enabled: check.checked });
      };
      paid.append(check, " ", uiText("allow_paid"));
      options.append(paid);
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
      options.append(ghostBtn(uiText("check_again"), () => paint(), "setup:refresh"));
      block.append(options);
    } catch (e) { output.textContent = e.message; }
  };
  block.append(ghostBtn(uiText("configure_models"), () => paint(), "setup:open"));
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
    b.title = `Abrir ${p}`;
    b.onclick = () => lastChat(p) ? openChat(p, lastChat(p)) : openHome(p);     // D46: un clic entra; las opciones, en «⋯»
    const row = el("div", "prow"); row.append(b, wheel("pw:" + p, `Opciones del proyecto ${p}`, () => projectItems(p))); box.append(row);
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
        li.append(cb, wheel(`sw:${p}/${s.session}`, uiText("chat_options"), () => chatItems(p, s))); ul.append(li);
      }
      if (list.length > shown.length) {
        const li = el("li"), mb = el("button", "more"); mb.type = "button"; mb.dataset.k = "more:" + p;
        mb.append(el("span", null, `los ${list.length} chats`)); mb.onclick = () => openHome(p); li.append(mb); ul.append(li);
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
      if (!NAME_OK.test(v)) { say("Nombre no válido: letras, números, espacios, «.», «:» o «-», hasta 60.", true); return; }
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
  box.title = "Cuotas restantes (la ventana que más limita). Abre el detalle.";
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
    if (code !== 200 || !Array.isArray(hits)) { box.append(el("div", "none", (hits && hits.error) || "Error al buscar.")); return; }
    if (!hits.length) { box.append(el("div", "none", "Sin resultados.")); return; }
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
    if (on >= 0) return `plan en el paso ${on + 1} de ${pl.steps.length}`;
    const left = pl.steps.filter(s => s.valido && s.state === "wait").length;
    if (left && pl.steps.some(s => s.state === "ok")) return `plan, ${left} paso${left > 1 ? "s" : ""} por hacer`;
  }
  const live = [...new Set(turns.flatMap(t => t.attempts.filter(a => LIVE.includes(a.status)).map(a => nice(a.provider))))];
  if (live.length) return `${live.join(" y ")} ${live.length > 1 ? "trabajan" : "trabajando"}`;
  if (pl && !pl.approvedAt && pl.valid) return uiText("plan_waits_approval");
  return turns.length ? `${turns.length} turno${turns.length > 1 ? "s" : ""}` : uiText("status_new_chat");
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
    $("where").textContent = `proyecto, ${n} chat${n === 1 ? "" : "s"}`;
  } else {
    $("title").textContent = uiText("settings"); $("title").title = "";
    $("where").textContent = `del proyecto ${view.project}`;
  }
  $("moreBtn").hidden = view.kind !== "chat" || !curSession().n;
  const away = view.kind !== "chat", hb = $("homeBtn");      // fuera del chat, el mismo botón vuelve al planetario
  hb.textContent = ""; hb.append(icon(away ? "o-proj" : "i-proj"), away ? uiText("back_to_chat") : uiText("project"));
  hb.title = away ? uiText("back_to_project_chat") : `Inicio del proyecto ${view.project}`;
  document.title = view.kind === "chat" ? `${$("title").textContent} · Synodia` : `${view.project} · Synodia`;
}
$("homeBtn").onclick = () => view.kind === "chat" ? openHome(view.project) : backToChat(view.project);

/* menú «⋯» del chat: renombrar, fijar, exportar, vista clásica */
$("moreBtn").onclick = e => {
  e.stopPropagation();
  const m = $("moreMenu"), open = m.hidden; hideMenus();
  if (!open) return;
  m.textContent = "";
  fillMenu(m, [...chatItems(view.project, curSession()), "-", { label: "Abrir la vista clásica", fn: () => { location.href = "/clasica"; } }]);
  m.hidden = false; $("moreBtn").setAttribute("aria-expanded", "true");
  m.querySelector("button").focus();
};
/* ruedas de opciones: el mismo menú flotante para proyectos y chats, en la barra y en la cabecera (D44) */
let ctxAnchor = null;
function fillMenu(m, items) {
  for (const it of items) {
    if (it === "-") { m.append(el("hr")); continue; }
    const b = el("button", "mitem" + (it.bad ? " bad" : "")); b.type = "button";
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
  if (again) return;
  m.textContent = ""; fillMenu(m, items); m.hidden = false; ctxAnchor = anchor; anchor.setAttribute("aria-expanded", "true");
  const r = anchor.getBoundingClientRect(), w = m.offsetWidth, h = m.offsetHeight;
  const x = r.left + w + 8 <= innerWidth ? r.left : r.right - w;      // a la derecha del botón si cabe
  m.style.left = Math.max(8, Math.min(innerWidth - w - 8, x)) + "px";
  m.style.top = (r.bottom + h + 8 > innerHeight ? Math.max(8, r.top - h - 6) : r.bottom + 6) + "px";
  m.querySelector("button").focus();
}
function chatItems(p, s) {
  const here = view.kind === "chat" && view.project === p && view.session === s.session, out = [];
  if (!here) out.push({ label: "Abrir", fn: () => openChat(p, s.session) });
  if (s.n) out.push({ label: "Renombrar", fn: () => { if (!here) openChat(p, s.session); startRename(); } },
    { label: s.pinned ? "Quitar de fijados" : "Fijar arriba", fn: () => chatSet(p, s.session, { pinned: !s.pinned }) },
    { label: "Exportar a Markdown", fn: () => exportChat(p, s.session) },
    { label: "Bifurcar", hint: "un chat nuevo con su historial", fn: async () => {
      const last = (here ? turns : []).slice(-1)[0];
      if (!last) { openChat(p, s.session); say("Abre el chat y usa «Bifurcar» en el turno desde el que quieras seguir."); return; }
      branchHere(last); } },
    "-",
    { label: "Archivar", hint: "lo quita de la barra", fn: () => chatState(p, s, "archivado") },
    { label: "Eliminar", hint: "a la papelera", bad: true, fn: () => chatState(p, s, "eliminado") });
  return out;
}
function projectItems(p) {
  const arch = hiddenOf(p, "archivado").length, bin = hiddenOf(p, "eliminado").length;
  return [{ label: "Chat nuevo", hint: "Alt N", fn: () => newChat(p) },
    { label: "Inicio del proyecto", hint: "chats, instrucciones, conocimiento", fn: () => openHome(p) },
    { label: "Cambiar quién orquesta", fn: () => { openHome(p); setTimeout(() => orchMenu($("crewOrch") || $("homeBtn"), p), 0); } },
    { label: "Ajustes del proyecto", hint: "Ctrl ,", fn: () => openSettings(p) },
    ...(arch || bin ? ["-", { label: `Archivados y papelera (${arch + bin})`, fn: () => openHome(p) }] : [])];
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
  say(estado === "eliminado" ? `«${name}» está en la papelera; se restaura desde el inicio del proyecto.`
    : estado === "archivado" ? `«${name}» archivado; lo encuentras en el inicio del proyecto.` : `«${name}» vuelve a la barra.`);
}
function startRename() {
  const h = $("title"), inp = el("input", "rename"); inp.value = h.textContent; inp.maxLength = 120;
  inp.setAttribute("aria-label", "Título del chat"); h.textContent = ""; h.append(inp); inp.focus(); inp.select();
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
  if (!resp.ok) { say(`No se pudo exportar (${resp.status}).`, true); return; }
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
    if (state === "on") sub = last.step ? `paso ${last.step}, trabajando` : last.kind === "plan" ? "planificando" : "trabajando";
    else if (state === "ok") sub = last.kind === "plan" ? "planificó" : last.step ? `paso ${last.step} hecho`
      : last.kind === "agent" ? "trabajó en la copia" : `${x.atts.length} respuesta${x.atts.length > 1 ? "s" : ""}`;
    else if (state === "bad") sub = QUOTA.includes(last.status) ? "sin cuota" : last.status === "cancelled" ? "detenido" : "falló";
    else {
      const waiting = pl && pl.steps.some(s => s.ejecutor === n && s.valido && s.state === "wait");
      sub = waiting ? "en espera" : ring === 0 ? "orquesta" : "libre";
    }
    if (state === "idle" && isLow(remaining(p))) sub = "cuota baja";
    out.push({ name: n, ring, state, sub, orch: ring === 0, p });
  }
  if (!out.some(x => x.ring === 2) && S.providers.some(p => !p.commercial && p.installed))
    out.push({ name: "local", ring: 2, state: "free", sub: "Local libre", ghost: true });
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
  $("fold").title = folded ? uiText("unfold_planetarium") : uiText("fold_planetarium");
  const list = planets();
  const working = list.filter(x => x.state === "on").map(x => nice(x.name));
  $("fsum").hidden = !folded;
  $("fsum").textContent = working.length ? `${working.join(", ")} trabajando` : uiText("idle");
  $("orrery").classList.toggle("working", working.length > 0);   // el movimiento continuo, solo mientras alguien trabaja
  svg.append(skyEl());
  const g = sv("g", { transform: "translate(380 118)" });
  ORBITS.forEach((o, i) => g.append(sv("ellipse", { class: "ring" + (i === 1 ? " ticks" : ""), rx: o.rx, ry: o.ry })));
  g.append(sv("text", { class: "k", x: 96, y: -30 }, uiText("orchestrates")), sv("text", { class: "k", x: 176, y: -60 }, uiText("executors")),
    sv("text", { class: "k", x: 262, y: -80 }, "local"));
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
    pg.append(sv("title", null, `${x.ghost ? "Local" : nice(x.name)} · ${role}${rem != null ? ` · cuota ${Math.round(rem)} %` : ""} · ${x.sub}`));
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
  if (!s) { say("Leyendo los ajustes del proyecto…"); ensureSettings(p, true); return; }
  const cur = s.orquestacion.cadena[0], items = [];
  const info = n => S.providers.find(q => q.name === n) || {};
  const order = [...s.proveedores].sort((a, b) => (b === cur) - (a === cur) || !!info(b).commercial - !!info(a).commercial
    || (remaining(info(b)) ?? -1) - (remaining(info(a)) ?? -1) || nice(a).localeCompare(nice(b)));
  for (const n of order) {
    const pr = info(n), r = remaining(pr);
    if (pr.installed === false && pr.commercial) continue;
    items.push({ label: (n === cur ? "◆ " : "") + nice(n), hint: n === cur ? "orquesta ahora" : pr.commercial ? (r != null ? `cuota ${Math.round(r)} %` : "de pago") : "local, sin cuota",
      fn: () => setOrch(p, n) });
  }
  items.push("-", { label: "Orden de relevo y ejecutores…", fn: () => openSettings(p) });
  ctxMenu(anchor, items);
}
async function setOrch(p, n) {
  const s = settingsCache[p], cadena = [n, ...s.orquestacion.cadena.filter(x => x !== n)];
  const [c, x] = await api("/api/settings", { project: p, cadena });
  if (c !== 200) { showErr(x); return; }
  settingsCache[p] = x; renderAll();
  say(`${nice(n)} orquesta ahora «${p}»${cadena.length > 1 ? `; si le falta cuota, ${cadena.slice(1).map(nice).join(", luego ")}` : ""}.`);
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
  const c = el("span", "cost", [tok ? `${kfmt(tok)} tokens` : "", s ? dur(s) : ""].filter(Boolean).join(", "));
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
  if (!diff.plus && !diff.minus) content.append(el("div", "muted", "Los dos fragmentos son iguales."));
  for (const [op, text] of diff.plus || diff.minus ? diff.rows : []) {
    const cls = op === "+" ? "diff-add" : op === "−" ? "diff-del" : "";
    const line = el("div", cls);
    line.append(el("span", "proposal-sign", op), el("span", null, text));
    content.append(line);
  }
  const copies = el("div", "proposal-copy");
  for (const [label, block] of [["Antes", before], ["Después", after]]) {
    const button = block.querySelector(".copy");
    if (!button) continue;
    button.setAttribute("aria-label", `Copiar fragmento: ${label}`);
    const option = el("span", null, label);
    option.append(button);
    copies.append(option);
  }
  if (copies.childElementCount) content.append(copies);
  return content;
}
/* Fallos conocidos en palabras claras; el texto crudo del proveedor queda plegado como detalle técnico. */
const FAIL_HELP = {
  denied_tool: "Intentó usar una herramienta (ejecutar un comando o abrir un archivo) y en modo texto no tiene permiso, así que no respondió. Synodia ya le pide responder solo con texto: reintenta. Si el paso necesita tocar archivos, usa el modo Agente.",
  empty_output: "Respondió vacío. Reintenta o prueba con otro modelo.",
  rate_limited: "Se quedó sin cuota. Prueba con otro modelo o espera a que se renueve.",
  auth: "Su cliente no tiene la sesión iniciada. Inicia sesión en su app y reintenta.",
  admission: "Synodia no lo dejó salir: lo frenó la política, el presupuesto o la cuota de reserva.",
  policy: "Lo bloqueó la política de datos o de permisos.",
};
function failEl(a, fallback = "Sin texto.") {
  if (!a.error_class) return el("p", "muted", fallback);
  const help = FAIL_HELP[a.error_class];
  if (!help) return el("p", "muted", `${a.error_class}: ${(a.error || "").slice(0, 400)}`);
  const box = el("div", "fail");
  box.append(el("p", "muted", help));
  if (a.error) {
    const d = el("details", "tech");
    d.append(el("summary", null, "Detalle técnico"), el("pre", null, a.error.slice(0, 2000)));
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
      file.entries.push({ node: beforeLabel, label: `Archivo completo · ${count} línea${count === 1 ? "" : "s"}` });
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
    if (full) label.push(el("small", "proposal-meta", file.full === 1 ? full.label : `${file.full} archivos completos`));
    if (file.fragments) label.push(changeDelta(file.plus, file.minus));
    const card = proposalFold("proposal-file", `${key}:file:${path}`, ...label);
    for (const entry of file.entries) {
      const caption = entry.fragment && file.entries.length > 1 ? `Bloque ${entry.fragment} de ${file.fragments}`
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
  const summary = [el("span", null, `${files.size} archivo${files.size === 1 ? "" : "s"}`)];
  if (complete) summary.push(el("small", "proposal-meta", `${complete} completo${complete === 1 ? "" : "s"}`));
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
    label.append(diff ? "Diff " : `Código · ${lines.length} línea${lines.length === 1 ? "" : "s"}`);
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
function liveBox(aid, tid, text) {
  const b = text ? answerEl(text, true, aid) : el("div", "md muted", "Pensando…");
  b.dataset.stream = aid; b.dataset.task = tid; return b;
}
function elapsedEl(start) {
  const e = el("span", "cost elapsed");
  if (start) { e.dataset.start = start; e.textContent = dur(secs(start)); } else e.textContent = "en cola";
  return e;
}
const startOf = a => ((S && S.attempts.find(x => x.id === a.id)) || {}).started_at;
function orqTitle(t) {                // qué decidió Synodia: en la ayuda emergente del coste, no en el texto
  const o = t.orq || {}, ms = o.models || {}, parts = [];
  parts.push(t.attempts.map(a => nice(a.provider) + (a.model || (ms[a.provider] || {}).model ? ` (${a.model || ms[a.provider].model})` : "")).join(" + "));
  if (o.route && o.route.length) { const r = o.route.filter(x => String(x).startsWith("elegido")); if (r.length) parts.push("por regla: " + r.join("; ")); }
  const h = o.session_history;
  if (h && h.tasks && h.tasks.length) parts.push(`historial ${h.presupuesto || ""}: ${h.tasks.length} turno(s), ~${Math.round((h.chars || 0) / 4)} tokens`);
  if (o.memory) parts.push(`memoria de ${o.memory.project}`);
  if (o.selection) parts.push(`contexto: ${o.selection.chosen} fragmento(s)`);
  parts.push(`datos ${o.data || "?"}`); if (o.effort) parts.push(`esfuerzo ${o.effort}`);
  let i = 0, out = 0, c = 0; for (const a of t.attempts) { const u = a.usage || {}; i += u.input_total || 0; out += u.output || 0; c += u.input_cached || 0; }
  parts.push(`entrada ${kfmt(i)}${c ? ` (caché ${kfmt(c)})` : ""}, salida ${kfmt(out)}`);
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
  if (pl) for (const s of pl.steps) if (s.task) stepTask[s.task.id] = s;
  turns.forEach((t, i) => nodes.push(...turnEls(t, i + 1, stepTask[t.id], pl)));
  const keys = n => [n.dataset.tid, n.dataset.aid].filter(Boolean);
  if (seenKey !== turnsKey) { seenKey = turnsKey; seen = new Set(nodes.flatMap(keys)); }   // al abrir un chat, nada entra animado
  for (const n of nodes) if (keys(n).some(k => !seen.has(k))) n.classList.add("fresh");
  for (const n of nodes) keys(n).forEach(k => seen.add(k));
  if (!nodes.length) nodes.push(el("p", "empty", turnsKey ? uiText("empty_chat")
    : uiText("new_empty_chat")));
  keepFocus(log, () => { log.textContent = ""; log.append(...nodes); });
  if (scroll || keep) box.scrollTop = box.scrollHeight;
  if (!streamTimer && document.querySelector("[data-stream]")) streamTick();
}
function turnEls(t, n, step, pl) {
  const out = [], o = t.orq || {}, live = LIVE.includes(t.status);
  if (!step && !o.automatic_audit) { // los pasos de un plan no los escribió el usuario: solo se ve su resultado
    const [e, b] = entry(t.created_at, "you");
    const by = byLine("Tú");
    if (t.kind === "plan") by.append(el("span", "tag", "pide un plan"));
    if (t.kind === "agent") by.append(el("span", "tag", "al agente" + (changesCache[t.id] && changesCache[t.id].folder ? ` en ${baseName(changesCache[t.id].folder)}` : "")));
    if (t.from_session) by.append(el("span", "tag", `de ${t.from_session}`));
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
    const v = el("div", "verdict " + (o.verdict === "aceptada" ? "ok" : "bad"), `${o.verdict === "aceptada" ? "Te sirvió" : "No te sirvió"}${o.verdict_by && o.verdict_by !== "humano" ? ` (según ${o.verdict_by})` : ""}.`);
    out[out.length - 1].lastChild.append(v);
  }
  if (o.audit?.error && out.length) out[out.length - 1].lastChild.append(el("p", "warn", o.audit.error));
  else if (o.audit?.status === "pending" && t.status === "completed" && out.length)
    out.at(-1).lastChild.append(el("p", "muted", "Auditoría pendiente"));
  const mem = memoEl(t);
  if (mem && out.length) out[out.length - 1].lastChild.append(mem);
  if (live && !out.length) out.push(entry(t.created_at)[0]);
  if (out.length) out[0].dataset.tid = t.id;          // «Ir al turno» desde los hilos
  return out;
}
function answerEntry(t, a, step) {
  const run = LIVE.includes(a.status), ok = a.status === "succeeded";
  const [e, b] = entry(t.created_at); e.dataset.aid = a.id;
  const auditRole = t.orq?.automatic_audit ? "Auditoría" : t.orq?.audit ? "Solución" : "";
  let who = (auditRole ? auditRole + " · " : "") + nice(a.provider) + (a.simulated ? " (simulado)" : "");
  if (auditRole && a.model) who += ` · ${a.model}`;
  let color = run ? "var(--live)" : ok ? "var(--brass)" : "var(--bad)";
  if (step) who = run ? `${who} está en el paso ${step.n}` : ok ? `${who} terminó el paso ${step.n}` : `${who} no terminó el paso ${step.n}`;
  else if (run) who += " está respondiendo";
  else if (!ok) who += QUOTA.includes(a.status) ? " no tiene cuota" : a.status === "cancelled" ? " se detuvo" : " falló";
  b.append(byLine(who, color, run ? elapsedEl(startOf(a)) : costSpan([a], orqTitle(t))));
  if (run) b.append(liveBox(a.id, t.id, liveText[a.id] || ""));
  else if (a.output) b.append(answerEl(a.output, false, a.id));
  else b.append(failEl(a));
  if (t.attempts.length > 1 && ok) {            // consilio: veredicto por respuesta
    const av = ((t.orq || {}).attempt_verdicts || {})[a.id];
    if (av) b.append(el("div", "verdict " + (av.value === "aceptada" ? "ok" : "bad"), av.value === "aceptada" ? "Esta te sirvió." : "Esta no te sirvió."));
    else { const r = el("div", "tacts"); r.append(el("span", "lbl", "¿Sirve esta?"),
      ghostBtn("Sí", () => verdict(t.id, "aceptada", a.id), `${a.id}:si`), ghostBtn("No", () => verdict(t.id, "rechazada", a.id), `${a.id}:no`)); b.append(r); }
  }
  return e;
}
function consilioEntry(t) {
  const live = t.attempts.some(a => LIVE.includes(a.status)), [e, b] = entry(t.created_at, "consilio");
  e.dataset.aid = t.attempts.map(a => a.id).join(",");
  const done = t.attempts.filter(a => !LIVE.includes(a.status)).length;
  b.append(byLine(live ? `Consilio de ${t.attempts.length}: ${done} de ${t.attempts.length} han respondido` : `Consilio de ${t.attempts.length}`,
    live ? "var(--live)" : "var(--brass)", live ? elapsedEl(startOf(t.attempts[0])) : costSpan(t.attempts, orqTitle(t))));
  const grid = el("div", "cards"), avs = (t.orq || {}).attempt_verdicts || {};
  const chosen = Object.values(avs).some(v => v && v.value === "aceptada");
  if (!live && !chosen && t.attempts.some(a => a.status === "succeeded" && !avs[a.id]))     // qué hacer con varias respuestas, en una línea
    b.append(el("p", "chelp", "Respondieron a la vez. Si una es mejor, márcala con «Es la mejor»: Auto aprende qué modelo elegir."));
  for (const a of t.attempts) {
    const run = LIVE.includes(a.status), ok = a.status === "succeeded", av = avs[a.id];
    const c = el("article", "card " + (run ? "on" : ok ? "ok" : "bad") + (av && av.value === "aceptada" ? " chosen" : ""));
    const h = el("header"); h.append(el("span", "nm", nice(a.provider) + (a.simulated ? " (simulado)" : "")));
    h.append(run ? elapsedEl(startOf(a)) : el("span", "st", ok ? (tokens([a]) ? `${kfmt(tokens([a]))} tokens` : "")
      : QUOTA.includes(a.status) ? "sin cuota" : a.status === "cancelled" ? "detenido" : "falló"));
    const body = el("div", "cb");
    if (run) body.append(liveBox(a.id, t.id, liveText[a.id] || ""));
    else if (a.output) body.append(answerEl(a.output, false, a.id));
    else body.append(failEl(a));
    c.append(h, body);
    const f = el("footer");
    if (ok && !chosen && !av) { const bb = ghostBtn("Es la mejor", () => verdict(t.id, "aceptada", a.id), `${a.id}:si`);
      bb.title = "Marca esta respuesta como la mejor. Auto lo tiene en cuenta al elegir modelo la próxima vez."; f.append(bb); }
    else if (av) f.append(el("span", "pick", av.value === "aceptada" ? "◆ la mejor" : "descartada"));
    if (ok && a.output && a.output.length > 900) { const vb = ghostBtn(c.classList.contains("full") ? "Ver menos" : "Ver entera",
      async () => { c.classList.toggle("full"); vb.textContent = c.classList.contains("full") ? "Ver menos" : "Ver entera"; }, `${a.id}:full`);
      vb.title = "Mostrar la respuesta completa en la tarjeta"; f.append(vb); }
    if (f.childNodes.length) c.append(f);
    grid.append(c);
  }
  b.append(grid); return e;
}
function planEntry(t, pl) {
  const [e, b] = entry(t.created_at), a = t.attempts[t.attempts.length - 1] || {}, o = t.orq || {};
  const who = nice(o.orquestador || a.provider);
  if (LIVE.includes(t.status)) {
    b.append(byLine(`${who} prepara el plan`, "var(--live)", elapsedEl(startOf(a))));
    b.append(el("p", "muted", "El orquestador propone los pasos y quién hace cada uno. Nada se ejecuta sin tu aprobación."));
    return e;
  }
  const pasos = (o.plan || {}).pasos || [];
  if (!pasos.length) {
    b.append(byLine(`${who} no devolvió pasos`, "var(--bad)", costSpan(t.attempts, orqTitle(t))));
    b.append(a.output ? answerEl(a.output, false, a.id) : failEl(a));
    return e;
  }
  b.append(byLine(`${who} propone un plan`, "var(--amber)", costSpan(t.attempts, orqTitle(t))));
  const ol = el("ol", "steps");
  for (const s of (pl ? pl.steps : pasos.map(p => ({ ...p, state: p.valido ? "wait" : "bad" })))) {
    const li = el("li", s.state === "wait" ? "" : s.state, s.tarea || "(sin tarea)");
    const m = !s.valido ? `no válido: ${s.motivo || "?"}` : s.state === "on" ? `${nice(s.ejecutor)}, trabajando`
      : s.state === "ok" ? `${nice(s.ejecutor)}, hecho` : s.state === "bad" ? `${nice(s.ejecutor)}, falló` : nice(s.ejecutor);
    li.append(el("span", "who", m)); ol.append(li);
  }
  b.append(ol);
  const riesgos = (o.plan || {}).riesgos;
  if (riesgos) b.append(el("p", "cost-line", `Riesgos: ${riesgos}`));
  if (pl && pl.approvedAt) b.append(el("div", "cost-line", `Aprobado a las ${hhmm(pl.approvedAt)}.`));
  else if (pl && pl.valid) {
    b.append(el("div", "cost-line", "Nada se ejecuta sin tu aprobación. Cada paso gasta la cuota de su ejecutor."));
    const r = el("div", "acts-row");
    r.append(mainBtn("Aprobar y ejecutar", () => approvePlan(t.id), "go", `${t.id}:aprobar`),
      mainBtn("Ver en el panel", () => openPanel("plan"), "", `${t.id}:panel`));
    b.append(r);
  }
  return e;
}
function agentEntry(t) {
  const [e, b] = entry(t.created_at), a = t.attempts[t.attempts.length - 1] || {}, o = t.orq || {};
  const who = nice(a.provider), planMode = ["plan", "preguntar", "lectura"].includes(o.modo);
  if (LIVE.includes(t.status)) {
    b.append(byLine(`${who} trabaja en la copia de la carpeta`, "var(--live)", elapsedEl(startOf(a))));
    const r = el("div", "acts-row"); r.append(mainBtn("Ver lo que hace", () => openComparison(t.id), "", `${t.id}:ver`)); b.append(r);
    return e;
  }
  if (!DONE.includes(t.status) && a.status !== "succeeded") {
    b.append(byLine(`${who} no terminó`, "var(--bad)", costSpan(t.attempts, orqTitle(t))));
    b.append(failEl(a, t.status));
    return e;
  }
  b.append(byLine(planMode ? `${who} propone cómo hacerlo` : `${who} terminó en la copia`, planMode ? "var(--amber)" : "var(--brass)", costSpan(t.attempts, orqTitle(t))));
  if (a.output) b.append(answerEl(a.output, false, a.id));
  const r = el("div", "acts-row"), c = changesCache[t.id];
  if (planMode && !o.discarded) {
    r.append(mainBtn("Aprobar y ejecutar", () => approveAgentPlan(t.id), "go", `${t.id}:aprobar`));
  } else if (o.discarded) r.append(el("span", "muted", "Copia descartada; la carpeta real no cambió."));
  else if (o.applied) {
    r.append(el("span", "muted", `Aplicado a la carpeta: ${(o.applied.applied || []).length} archivo(s).`));
    if (o.applied.applied?.length && window.Review) {
      b.append(Review.testAction(t.id, "real", o.pruebas?.real), Review.commitAction(t.id, t.objective, o.commit));
    }
  }
  else {
    if (c?.files?.length) b.append(changeFiles(t.id, c.files));
    else if (!c) loadChanges(t.id);
    r.append(mainBtn("Revisar cambios", () => openComparison(t.id), "go", `${t.id}:cambios`));
  }
  b.append(r);
  return e;
}
function turnActs(t, n, step) {
  const o = t.orq || {}, live = LIVE.includes(t.status), r = el("div", "tacts");
  if (live) { r.classList.add("keep"); r.append(ghostBtn("Detener", () => cancel(t.id), `${t.id}:detener`)); return r; }
  // D46: todo en un solo «⋯» discreto; nada de preguntas debajo de cada respuesta
  const items = [];
  if (!o.verdict && ["completed", "partial"].includes(t.status) && t.kind !== "plan")
    items.push({ label: "Me sirvió", hint: "mejora la elección de Auto", fn: () => verdict(t.id, "aceptada") },
      { label: "No me sirvió", fn: () => verdict(t.id, "rechazada") });
  if (t.kind === "ask" && !step) items.push(...(items.length ? ["-"] : []),
    { label: "Editar el mensaje", fn: () => startEdit(t, n) }, { label: "Reintentar", fn: () => retry(t) },
    { label: "Bifurcar desde aquí", hint: "un chat nuevo", fn: () => branchHere(t) });
  if (!items.length) return null;
  r.append(wheel(`ta:${t.id}`, "Opciones de este turno", () => items));
  return r;
}
const baseName = p => String(p || "").replace(/[\\/]+$/, "").split(/[\\/]/).pop() || p;

/* texto en vivo de las respuestas (V5b): solo mientras hay cajas vivas */
let streamTimer = null, streaming = false;
async function streamTick() {
  clearTimeout(streamTimer); streamTimer = null;
  if (streaming) return;
  const boxes = [...document.querySelectorAll("[data-stream]")];
  if (!boxes.length) return;
  if (document.hidden) { streamTimer = setTimeout(streamTick, 2000); return; }
  streaming = true;
  try {
    for (const tid of new Set(boxes.map(b => b.dataset.task))) {
      const [code, r] = await api("/api/ask/stream?task=" + encodeURIComponent(tid));
      if (code !== 200) continue;
      for (const a of r.attempts) {
        if (!a.live || !a.text || liveText[a.id] === a.text) continue;
        liveText[a.id] = a.text;
        const box = document.querySelector(`[data-stream="${CSS.escape(a.id)}"]`);
        if (!box) continue;
        const sc = $("scroll"), keep = sc.scrollHeight - sc.scrollTop - sc.clientHeight < 80;
        box.replaceWith(liveBox(a.id, tid, a.text));
        if (keep) sc.scrollTop = sc.scrollHeight;
      }
    }
  } catch (e) { /* sin conexión: el sondeo general lo indica */ } finally { streaming = false; }
  if (document.querySelector("[data-stream]")) streamTimer = setTimeout(streamTick, 700);
}

/* acciones de un turno */
// D45: lo que el modelo propone recordar (líneas MEMORIA(...)) se decide aquí mismo y queda en el proyecto del chat
const MEMO_KIND = { decision: "decisión", next: "pendiente", blocker: "bloqueo", evidence: "dato", rule: "regla" };
function memoEl(t) {
  const ns = t.memoria || []; if (!ns.length) return null;
  const box = el("div", "memo");
  box.append(el("div", "memo-h", "Propone recordar en el proyecto:"));
  for (const n of ns) {
    const r = el("div", "memo-r " + n.state);
    r.append(el("span", "memo-k", MEMO_KIND[n.kind] || n.kind), el("span", "memo-t", n.text));
    if (n.state === "proposed")
      r.append(ghostBtn("Recordar", () => memoChat(n.id, "accept"), `mem${n.id}:si`), el("span", "dot", "·"),
        ghostBtn("Descartar", () => memoChat(n.id, "reject"), `mem${n.id}:no`));
    else r.append(el("span", "memo-s", n.state === "active" ? "recordado" : "descartado"));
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
  ask(`Reintentar con ${provs.map(nice).join(" y ")}`, "Se crea una rama del chat hasta el turno anterior y se vuelve a preguntar: gasta la cuota de nuevo.",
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
function ask(title, preview, onYes, yesLabel) {
  const g = $("gate"); g.textContent = "";
  g.append(el("h4", null, title));
  if (preview) g.append(el("pre", null, preview));
  const r = el("div", "acts-row");
  const no = mainBtn("Cancelar", async () => closeGate(), "", "gate:no");
  const yes = mainBtn(yesLabel || "Confirmar", async () => { closeGate(); await onYes(); }, "go", "gate:si");
  r.append(yes, no); g.append(r); g.hidden = false; yes.focus();
}
function closeGate() { $("gate").hidden = true; $("gate").textContent = ""; }
// /api/run: lo que gasta o es irreversible responde primero con {confirm, preview}; el segundo clic lo ejecuta.
async function run(id, args, after) {
  const [code, r] = await api("/api/run", { id, args });
  if (code === 200 && r.confirm) {
    ask(r.title || id, r.preview || "", async () => {
      const [c2, r2] = await api("/api/run", { id, args, confirm: true });
      if (c2 === 202 || (c2 === 200 && r2.ok !== false)) { if (after) await after(r2); lastChange = performance.now(); await refresh(); poll(); }
      else showErr(r2.error ? r2 : { error: (r2.out || "").split("\n").slice(-3).join(" ") || "error" });
    }, r.risk === "irreversible" ? "Confirmar" : "Confirmar y gastar");
    return;
  }
  if (code === 202 || (code === 200 && r.ok !== false)) { if (after) await after(r); lastChange = performance.now(); await refresh(); poll(); }
  else showErr(r.error ? r : { error: (r.out || "").split("\n").slice(-3).join(" ") || "error" });
}
const approvePlan = tid => run("plan-ejecutar", { tarea: tid });
function approveAgentPlan(tid) {
  ask("Aprobar el plan del agente", "Se ejecuta en modo edición, en una copia nueva de la carpeta. Gasta la cuota del agente.", async () => {
    const [code, r] = await api("/api/approve-plan", { task: tid });
    if (code !== 202) showErr(r); await refresh(); poll();
  }, "Confirmar y gastar");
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
const WORK = /^(implementa|crea|construye|haz|añade|agrega|refactoriza|migra|arregla|corrige|diseña|prepara|monta|organiza|automatiza|integra|reescribe|quiero que|necesito que|hay que)\b/i;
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
    h.append(`Editando el turno ${editing.n}: al enviar se crea una rama del chat. `);
    const b = el("button", "suggest", "cancelar"); b.type = "button"; b.onclick = () => { editing = null; $("prompt").value = ""; paintHint(); };
    h.append(b); return;
  }
  if (mode === "chat" && looksLikeWork($("prompt").value)) {
    h.append("Parece un trabajo de varios pasos. ");
    const b = el("button", "suggest", "hacerlo como plan"); b.type = "button"; b.onclick = () => { setMode("plan"); $("prompt").focus(); };
    h.append(b); return;
  }
  if (mode === "agente") {
    h.append(folderOf() ? "Agente: para cambios en varios archivos de la carpeta; es el modo más caro. " : "Agente: elige primero la carpeta en «en …». ");
    const b = el("button", "suggest", "¿cuál uso?"); b.type = "button"; b.onclick = () => modeGuide(b); h.append(b); return;
  }
  if (opts.data === "work") { h.textContent = MODES[mode][1] + " Datos laborales: solo modelos locales."; return; }
  h.textContent = MODES[mode][1];
}
function modeGuide(anchor) {           // qué modo conviene, con un clic para cambiar
  ctxMenu(anchor, ["chat", "plan", "agente"].map(m => ({ label: { chat: "Chat", plan: "Plan", agente: "Agente" }[m] + (m === mode ? " ◆" : ""),
    hint: { chat: "una pregunta, un archivo", plan: "varios pasos o modelos", agente: "varios archivos de una carpeta" }[m],
    fn: () => { setMode(m); say(MODE_HELP[m]); $("prompt").focus(); } })));
}
$("prompt").addEventListener("input", () => { if (mode === "chat" && !editing) paintHint(); else scheduleContext(); autoGrow(); });
function autoGrow() { const t = $("prompt"); t.style.height = "auto"; t.style.height = Math.min(t.scrollHeight, innerHeight * .4) + "px"; }

/* selector de modelos: Auto, o uno o varios (varios = consilio) con su dial; abajo, datos, esfuerzo e historial */
const installed = () => S ? S.providers.filter(p => p.installed) : [];
const POOL_TXT = { pago: "de pago", local: "locales" };
const pool = () => mode === "agente" || opts.data === "work" ? "todos" : opts.pool || "todos";
function paidByQuota() {                 // los de pago instalados, con más cuota primero; nunca los que están en reserva
  return installed().filter(p => p.commercial && !p.reserve && !p.quota_needs_confirmation && p.confirmed !== false)
    .sort((a, b) => (remaining(b) ?? 50) - (remaining(a) ?? 50)).map(p => p.name);
}
function modelLabel() {
  if (!picked.length) return pool() === "todos" ? "Auto" : `Auto, ${POOL_TXT[pool()]}`;
  if (mode === "plan") return picked.map(nice).join(" → ");
  return picked.length === 1 ? nice(picked[0]) : `consilio de ${picked.length}`;
}
function paintModels() {
  $("mlabel").textContent = modelLabel();
  if (!$("menu").hidden) buildMenu();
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
  const txt = el("span"), sub = mode === "agente" && !AGENTS.includes(p.name) ? "no trabaja como agente"
    : opts.data === "work" && p.commercial ? "datos laborales: no"
    : p.commercial ? (p.default_model ? `${p.default_model} por regla` : p.name === "agy" ? "vía Antigravity"
      : p.name === "agy-claude" ? "Claude vía Antigravity" : "el modelo que elija su cliente")
    : "local, sin cuota";
  txt.append(el("span", "nm", nice(p.name)), el("span", "sb", sub));
  const q = el("span", "q" + (isLow(rem) ? " low" : ""), p.commercial ? (rem == null ? "sin dato" : `${Math.round(rem)} %`) : "libre");
  if (p.reserve) q.title = "en reserva";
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
    const at = el("span"); at.append(el("span", "nm", "Auto"), el("span", "sb", mode === "agente" ? "el agente con más cuota"
      : pl === "pago" ? (mode === "plan" ? "orquestan los de pago, el de más cuota primero" : "el de pago con más cuota")
      : pl === "local" ? (mode === "plan" ? "orquestan los locales" : "el mejor local medido, sin cuota")
      : mode === "plan" ? "la cadena del proyecto, con relevo si falta cuota" : "Synodia elige según la tarea y la cuota"));
    auto.append(ai, el("span"), at, el("span")); ai.onchange = () => { picked = []; paintModels(); };
    m.append(auto);
    if (mode !== "agente" && opts.data !== "work")      // D44: limitar a los de pago o a los locales, también con Auto
      m.append(seg("Usar", "pool", [["todos", "todos"], ["pago", "solo de pago"], ["local", "solo locales"]], "todos"));
    m.append(el("hr"), el("h4", null, mode === "plan" ? "Quién orquesta esta vez, en orden de relevo" : mode === "agente" ? "Quién trabaja en la carpeta"
      : "Uno o varios; varios responden en consilio"));
    if (pl !== "local") for (const p of commercial()) m.append(optRow(p, kind));
    const loc = pl === "pago" ? [] : installed().filter(x => !x.commercial);
    if (loc.length) {
      m.append(el("h4", null, "Locales, sin cuota"));
      const g = el("div", "locs");
      for (const p of loc) {
        const l = el("label"), i = el("input"); i.type = kind; i.name = "m"; i.value = p.name; i.dataset.k = "m:" + p.name;
        i.checked = picked.includes(p.name); i.disabled = mode === "agente";
        if (i.disabled) l.classList.add("off");
        i.onchange = () => { if (i.checked) picked = [...picked.filter(x => x !== p.name), p.name]; else picked = picked.filter(x => x !== p.name); paintModels(); };
        l.append(i, nice(p.name)); g.append(l);
        l.title = p.name === "qwen-iq4" ? "Qwen 35B en Strata: se enciende al usarlo (unos 35 s) y se apaga al terminar" : "local, sin cuota";
      }
      m.append(g);
    }
    m.append(el("hr"));
    m.append(seg("Datos", "data", [["personal", "personal"], ["public", "público"], ["synthetic", "sintético"], ["work", "laboral"]]));
    if (mode !== "plan") m.append(seg("Esfuerzo", "effort", [["", "por regla"], ["low", "bajo"], ["medium", "medio"], ["high", "alto"], ["max", "máx."]]));
    if (mode !== "agente") m.append(seg("Historial", "budget", [["economico", "económico"], ["normal", "normal"], ["profundo", "profundo"]],
      (settingsCache[view.project] || {}).presupuesto || "normal"));
  });
}
$("mbtn").onclick = e => {
  e.stopPropagation(); const open = $("menu").hidden; hideMenus();
  if (!open) return;
  buildMenu(); $("menu").hidden = false; $("mbtn").setAttribute("aria-expanded", "true");
  const f = $("menu").querySelector("input"); if (f) f.focus();
};
function hideMenus() {
  for (const [m, b] of [["menu", "mbtn"], ["fmenu", "folder"], ["moreMenu", "moreBtn"]]) { $(m).hidden = true; $(b).setAttribute("aria-expanded", "false"); }
  $("ctx").hidden = true; if (ctxAnchor) { ctxAnchor.setAttribute("aria-expanded", "false"); ctxAnchor = null; }
}
document.addEventListener("click", e => {
  if (!e.target.isConnected) return;        // el menú se rehízo bajo el clic (una opción cambiada): sigue abierto
  for (const [m, b] of [["menu", "mbtn"], ["fmenu", "folder"], ["moreMenu", "moreBtn"]])
    if (!$(m).hidden && !$(m).contains(e.target) && !$(b).contains(e.target)) { $(m).hidden = true; $(b).setAttribute("aria-expanded", "false"); }
  if (!$("ctx").hidden && !$("ctx").contains(e.target) && !(ctxAnchor && ctxAnchor.contains(e.target))) hideMenus();
});

/* carpeta del agente: se elige navegando con /api/dirs (solo lectura), nunca se escribe */
const folderKey = () => "orqFolder:" + (view ? view.project : "general");
const folderOf = () => store.get(folderKey(), null);
function paintFolder() {
  const f = folderOf();
  $("flabel").textContent = f ? baseName(f) : "elige la carpeta";
  $("folder").title = f || "Carpeta donde trabaja el agente (en una copia)";
  $("folder").classList.toggle("need", !f);
}
let fpath = null;
async function buildFolders(path) {
  const m = $("fmenu");
  const [code, d] = await api("/api/dirs" + (path ? "?path=" + encodeURIComponent(path) : ""));
  m.textContent = "";
  if (code !== 200) { m.append(el("p", "note err", d.error || "No se puede leer la carpeta.")); if (path) { const b = el("button", "mitem", "Volver a tu carpeta personal"); b.type = "button"; b.onclick = () => buildFolders(null); m.append(b); } return; }
  fpath = d.path;
  const recent = store.get("orqFolders", []).filter(x => x !== d.path).slice(0, 4);
  if (recent.length && !path) {
    m.append(el("h4", null, "Recientes"));
    for (const r of recent) { const b = el("button", "mitem dir"); b.type = "button"; b.append(el("span", "g", "◎"), el("span", null, r)); b.title = r; b.onclick = () => chooseFolder(r); m.append(b); }
    m.append(el("hr"));
  }
  const p = el("div", "fpath"), bd = el("bdi", null, d.path); p.append(bd); p.title = d.path; m.append(p);
  const list = el("div", "flist");
  if (d.parent) { const b = el("button", "mitem dir"); b.type = "button"; b.dataset.k = "f:.."; b.append(el("span", "g", "↑"), el("span", null, "carpeta superior")); b.onclick = () => buildFolders(d.parent); list.append(b); }
  for (const n of d.dirs) {
    const b = el("button", "mitem dir"); b.type = "button"; b.dataset.k = "f:" + n;
    b.append(el("span", "g", "▸"), el("span", null, n));
    b.onclick = () => buildFolders(d.path.replace(/[\\/]+$/, "") + (d.path.includes("\\") ? "\\" : "/") + n);
    list.append(b);
  }
  if (!d.dirs.length) list.append(el("p", "note", "Sin subcarpetas."));
  if (d.more) list.append(el("p", "note", "Hay más de 500 subcarpetas: se muestran las primeras."));
  m.append(list);
  const roots = el("div", "froots");
  for (const r of [d.home, ...d.roots]) { const b = el("button", null, r === d.home ? "personal" : r); b.type = "button"; b.title = r; b.onclick = () => buildFolders(r); roots.append(b); }
  m.append(roots);
  const use = mainBtn(`Usar «${baseName(d.path)}»`, async () => chooseFolder(d.path), "go", "f:usar");
  m.append(use);
  const f = m.querySelector("[data-k='f:usar']"); if (f && !path) f.focus();
}
function chooseFolder(p) {
  store.set(folderKey(), p);
  store.set("orqFolders", [p, ...store.get("orqFolders", []).filter(x => x !== p)].slice(0, 8));
  hideMenus(); paintFolder(); paintHint(); $("prompt").focus();
}
$("folder").onclick = async e => {
  e.stopPropagation(); const open = $("fmenu").hidden; hideMenus();
  if (!open) return;
  $("fmenu").hidden = false; $("folder").setAttribute("aria-expanded", "true");
  await buildFolders(folderOf());
};

/* adjuntos: imágenes por /api/image (D26) y texto por /api/attach (V5c); el envío solo lleva su hash */
const IMG_RE = /^image\/(png|jpeg|webp)$/;
function paintChips() {
  const box = $("chips"); box.textContent = "";
  for (const x of [...imgs.map(i => ({ ...i, img: true })), ...files]) {
    const b = el("button", null, `${x.img ? "▣" : "▤"} ${x.name} ×`); b.type = "button"; b.title = "Quitar " + x.name;
    b.onclick = () => { imgs = imgs.filter(i => i.sha !== x.sha); files = files.filter(f => f.sha !== x.sha); paintChips(); };
    box.append(b);
  }
  box.hidden = !box.childNodes.length;
}
async function uploadText(f, project) {
  if (f.size > 200000) throw new Error(`${f.name}: supera 200 KB`);
  const q = project ? "?project=" + encodeURIComponent(project) : "";
  const r = await fetch("/api/attach" + q, { method: "POST", body: f, headers: { "Content-Type": "application/octet-stream",
    "X-Synodia-Token": TOKEN, "X-Nombre": encodeURIComponent(f.name || "") } });
  let d; try { d = await r.json(); } catch (e) { d = { error: `respuesta no válida (${r.status})` }; }
  if (r.status !== 200) throw new Error(`${f.name}: ${d.error || "rechazado"}`);
  return d;
}
async function addFiles(list) {
  for (const f of list) {
    try {
      if (IMG_RE.test(f.type)) {
        if (imgs.length >= 4) { say("Máximo 4 imágenes.", true); continue; }
        if (f.size > 5000000) { say(`${f.name}: supera 5 MB.`, true); continue; }
        const [code, r] = await api("/api/image", f);
        if (code !== 200) { say(`${f.name}: ${r.error || "rechazada"}`, true); continue; }
        if (!imgs.some(x => x.sha === r.sha256_16)) imgs.push({ sha: r.sha256_16, name: f.name || "captura" });
      } else {
        if (files.length >= 5) { say("Máximo 5 archivos de texto.", true); continue; }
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
  const first = !p ? "Elige proveedor" : p.default_model ? `Predeterminado (${p.default_model})`
    : p.commercial ? "El que elija su cliente" : "Su modelo local";
  const key = [name, first, ...list].join(",");
  if (select.dataset.k === key) return;
  const old = select.value;
  select.dataset.k = key;
  select.replaceChildren(new Option(first, ""), ...list.map(m => new Option(m, m)));
  select.value = list.includes(old) ? old : "";
  select.disabled = !list.length;
}
$("auditProvider").onchange = () => paintAudit();
function paintAudit() {
  $("auditBtn").hidden = mode !== "chat";
  $("auditControls").hidden = !auditOn();
  const select = $("auditProvider"), old = select.value;
  const providers = installed().filter(p => opts.data !== "work" || !p.commercial);
  const key = providers.map(p => p.name).join(",");
  if (select.dataset.providers !== key) {
    select.dataset.providers = key;
    select.replaceChildren(new Option("Elegir proveedor", ""));
    for (const x of providers) select.add(new Option(nice(x.name), x.name));
    select.value = providers.some(x => x.name === old) ? old : "";
  }
  const solver = picked.length === 1 ? picked[0] : null, note = $("auditNote");
  fillModels($("solveModel"), solver);
  fillModels($("auditModel"), select.value || null);
  note.classList.toggle("need", !solver);
  note.textContent = !solver ? "Marca un solo modelo en «con»: ese resuelve y el auditor revisa su solución."
    : `Resuelve ${nice(solver)}${select.value ? `; audita ${nice(select.value)} con la solución y el mismo contexto` : "; elige quién audita"}.`;
}

/* enviar según el modo */
let sending = false;
async function send() {
  const text = $("prompt").value.trim();
  if (!text || sending) return;
  if (mode === "agente" && !folderOf()) { say("Elige la carpeta del agente en «en …».", true); $("folder").click(); return; }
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
      if (!picked.length && pl === "pago" && !paid.length) { say("No queda ningún modelo de pago con cuota. Elige uno local o «todos».", true); return; }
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
        if (picked.length !== 1 || !auditor) { say("Elige un ejecutor en «con» y un auditor.", true); return; }
        delete body.prefer;
        body.auditor = auditor;
        const model = $("solveModel").value, auditorModel = $("auditModel").value;
        if (model) body.model = model;
        if (auditorModel) body.auditor_model = auditorModel;
        if (picked[0] === auditor && (!model || !auditorModel || model === auditorModel)) {
          say("Con el mismo proveedor, indica dos modelos distintos.", true); return;
        }
        if (installed().some(p => p.commercial && [picked[0], auditor].includes(p.name))) {
          ask("Confirmar solución y auditoría", "Hasta dos llamadas. El auditor recibe la solicitud con su contexto y la solución.",
            async () => { try { await doSend(); } catch (e) { showErr({ error: String(e.message || e) }); } },
            "Confirmar y gastar");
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
        if (!args.cadena.length) { say("Ningún modelo de pago tiene cuota confirmada para Auto.", true); return; }
      }
      else if (pool() === "local") args.cadena = installed().filter(p => !p.commercial).map(p => p.name).slice(0, 3);
      await run("plan", args, async () => done());
    } else {
      const prov = picked[0] || autoAgent();
      if (!prov) { say("No hay ningún agente instalado (Claude o Gemini).", true); return; }
      const args = { carpeta: folderOf(), tarea_txt: text, provider: prov, proyecto: view.project, session: view.session, data: opts.data };
      if (opts.effort) args.effort = opts.effort;
      await run("agente", args, async () => done());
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
document.querySelectorAll(".tabs button").forEach(b => b.onclick = () => openPanel(b.dataset.tab));
$("dials").onclick = () => openPanel("cuotas");
function renderPanel() {
  document.querySelectorAll(".tabs button").forEach(b => b.setAttribute("aria-selected", String(b.dataset.tab === panelTab)));
  if (!$("panel").classList.contains("open") || !S) return;
  const p = $("pbody");
  $("panel").classList.toggle("reviewing", panelTab === "cambios");
  if (panelTab === "cambios") { panelChanges(p); return; }
  window.Review?.unmount(p);
  keepFocus(p, () => { p.textContent = ""; ({ plan: panelPlan, hilos: panelThreads, contexto: panelContext }[panelTab] || panelQuotas)(p); });
}
let contextKey, contextTimer, contextResult;
function scheduleContext() {
  if (!view) return;
  const badge = $("contextPreview");
  const args = { project: view.project, session: view.kind === "chat" && !editing ? view.session : null,
    prompt: $("prompt").value.trim(), mode, budget: opts.budget || null };
  const key = JSON.stringify([args, S?.seq]);
  if (key === contextKey) return;
  contextKey = key; contextResult = null;
  clearTimeout(contextTimer);
  badge.textContent = "Contexto";
  const panelOpen = () => panelTab === "contexto" && $("panel").classList.contains("open");
  if (!args.prompt && !panelOpen()) { contextKey = undefined; return; }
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
      badge.textContent = `Contexto · ${kfmt(contextResult.chars)}`;
      badge.title = `El modelo recibirá ${kfmt(contextResult.chars)} caracteres de contexto. Ábrelo para ver cada capa.`;
    }
    if (panelOpen()) renderPanel();
  }, 250);
}
$("contextPreview").onclick = () => openPanel("contexto");
function panelContext(p) {
  scheduleContext();
  p.append(el("h3", null, "Contexto"));
  if (!contextResult || contextResult.error) {
    p.append(el("p", "lead", contextResult?.error || "Calculando la vista previa…"));
    return;
  }
  const labels = {
    memoria: ["Memoria del proyecto", "Instrucciones, ficha y notas abiertas del proyecto."],
    resumen: ["Resumen del chat", "Los turnos antiguos, resumidos en local."],
    literales: ["Turnos recientes", "Los últimos turnos del chat, tal cual."],
    recuperados: ["Turnos recuperados", "Turnos antiguos que tratan lo mismo que tu mensaje."],
    conocimiento: ["Conocimiento relevante", "Fragmentos de los archivos de conocimiento que coinciden con tu mensaje."],
  };
  const total = contextResult.chars || 0, rows = Object.entries(contextResult.capas).filter(([, n]) => n > 0);
  p.append(el("p", "lead", total
    ? `Synodia añade ${kfmt(total)} caracteres (≈ ${kfmt(Math.round(total / 4))} tokens) a tu mensaje. Las capas vacías no se muestran.`
    : "Este envío no añade contexto: solo va tu mensaje."));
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
  if (contextResult.turnos_plegados) p.append(el("p", "muted",
    `${contextResult.turnos_plegados} turnos plegados sin copia literal.`));
  if (contextResult.plegado_estimado) p.append(el("p", "muted",
    "Resumen estimado en seco. Al enviar, el resumen local puede variar."));
  if (editing) p.append(el("p", "muted", "La rama se crea al enviar. La vista previa muestra la memoria del proyecto."));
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
  if (view.kind !== "chat") { p.append(el("h3", null, "Hilos"), el("p", "lead", "Abre un chat para ver qué hizo cada modelo.")); return; }
  const all = threadsOf(), who = [...new Set(all.map(x => x.a.provider))];
  const crew = crewOf(view.project);
  for (const n of [crew.cadena[0], ...crew.ejecutores]) if (n && !who.includes(n)) who.push(n);
  if (threadWho && !who.includes(threadWho)) who.unshift(threadWho);
  p.append(el("h3", null, "Hilos"), el("p", "lead", "Qué hizo cada modelo en este chat; toca un planeta para ir a su hilo."));
  const chips = el("div", "tchips");
  const chip = (n, label) => { const b = el("button", "chip"); b.type = "button"; b.dataset.k = "th:" + (n || "*");
    b.setAttribute("aria-pressed", String(threadWho === n)); b.append(label);
    const k = all.filter(x => !n || x.a.provider === n).length; if (k) b.append(el("span", "ord", String(k)));
    b.onclick = () => { threadWho = n; renderPanel(); }; return b; };
  chips.append(chip(null, "Todos")); for (const n of who) chips.append(chip(n, nice(n)));
  p.append(chips);
  if (!threadWho && all.length) {                  // el resumen del chat (lo que abre el núcleo del planetario)
    const tk = tokens(all.map(x => x.a)), secs = all.reduce((n, x) => n + (x.a.duration_s || 0), 0);
    const by = {}; for (const x of all) by[x.a.provider] = (by[x.a.provider] || 0) + 1;
    const sum = el("div", "csum");
    sum.append(el("div", null, `${turns.length} turno${turns.length === 1 ? "" : "s"}, ${all.length} respuesta${all.length === 1 ? "" : "s"}`),
      el("div", null, `${tk ? kfmt(tk) + " tokens" : "sin tokens medidos"}${secs ? `, ${dur(secs)} de trabajo` : ""}`),
      el("div", "muted", Object.entries(by).map(([n, k]) => `${nice(n)} ${k}`).join(" · ")));
    const acts = el("div", "acts-row");
    acts.append(mainBtn("Exportar", () => exportChat(), "", "cs:exp"), mainBtn("Proyecto", async () => openHome(view.project), "", "cs:home"));
    p.append(sum, acts);
  }
  if (threadWho) {                                 // la ficha del modelo: papel, cuota y lo que se puede hacer con él
    const pr = S.providers.find(q => q.name === threadWho) || { name: threadWho }, r = remaining(pr), card = el("div", "who");
    const role = threadWho === crew.cadena[0] ? "orquesta este proyecto" : crew.cadena.includes(threadWho) ? `relevo n.º ${crew.cadena.indexOf(threadWho)} del orquestador`
      : crew.ejecutores.includes(threadWho) ? "ejecuta en este proyecto" : pr.commercial === false ? "local, sin cuota" : "no está en el equipo del proyecto";
    const d = el("div", "dial" + (isLow(r) ? " low" : "")); d.append(dialSvg(pr.commercial === false ? null : r), el("b", null, pr.commercial === false ? "libre" : r == null ? "—" : `${Math.round(r)} %`));
    const info = el("div"); info.append(el("div", "nm", nice(threadWho)), el("div", "w", role));
    const w0 = (pr.windows || [])[0]; if (w0) info.append(el("div", "w", windowText(w0)));
    card.append(d, info); p.append(card);
    const acts = el("div", "acts-row");
    if (threadWho !== crew.cadena[0] && (settingsCache[view.project] || {}).proveedores?.includes(threadWho))
      acts.append(mainBtn("Que orqueste", () => setOrch(view.project, threadWho), "", "th:orq"));
    acts.append(mainBtn("Que responda el próximo", async () => { picked = [threadWho]; paintModels(); $("prompt").focus();
      say(`El próximo mensaje lo responde ${nice(threadWho)}. Vuelve a Auto en «con».`); }, "", "th:pick"));
    p.append(acts);
  }
  const rows = all.filter(x => !threadWho || x.a.provider === threadWho).reverse();
  if (!rows.length) { p.append(el("p", "muted", threadWho ? `${nice(threadWho)} aún no ha trabajado en este chat.` : "Este chat aún no tiene respuestas.")); return; }
  const list = el("div", "threads");
  for (const { t, a, step } of rows) {
    const it = el("details", "thr " + (LIVE.includes(a.status) ? "on" : DONE.includes(a.status) ? "ok" : "bad"));
    const sm = el("summary");
    const what = t.kind === "plan" ? "planificó" : step ? `paso ${step}` : t.kind === "agent" ? "agente" : "respuesta";
    const st = LIVE.includes(a.status) ? "trabajando" : DONE.includes(a.status) ? "" : QUOTA.includes(a.status) ? "sin cuota" : a.status === "cancelled" ? "detenido" : "falló";
    sm.append(el("span", "when", hhmm(t.created_at)), el("span", "nm", threadWho ? what : `${nice(a.provider)}, ${what}`));
    if (st) sm.append(el("span", "st", st));
    const tok = tokens([a]); if (tok) sm.append(el("span", "tk", kfmt(tok)));
    it.append(sm);
    const body = el("div", "tb");
    body.append(el("p", "q", t.objective || ""));
    const text = LIVE.includes(a.status) ? (liveText[a.id] || "Pensando…") : a.output || FAIL_HELP[a.error_class] || (a.error ? `${a.error_class || "error"}: ${a.error.slice(0, 400)}` : "Sin texto.");
    const answer = answerEl(text, false, `thread:${a.id}`);
    if (text.length > 1600 && !answer.querySelector(".code-fold")) {
      const detail = el("details", "thread-answer"), heading = el("summary", null, "Respuesta completa");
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
    if (t.kind === "agent") body.append(ghostBtn("Revisar cambios", () => openComparison(t.id), `td:${a.id}`));
    const go = ghostBtn("Ir al turno", async () => { const n = document.querySelector(`[data-tid="${t.id}"]`); if (n) n.scrollIntoView({ block: "center" }); }, `tg:${a.id}`);
    body.append(go); it.append(body);
    it.open = thrOpen[a.id] ?? (rows.length === 1 || (a.id === rows[0].a.id && !!threadWho));
    it.ontoggle = () => { thrOpen[a.id] = it.open; };
    list.append(it);
  }
  p.append(list);
}
function panelPlan(p) {
  const pl = view.kind === "chat" ? planOf(turns) : null;
  if (!pl) { p.append(el("h3", null, "Sin plan"), el("p", "lead", "Este chat no tiene plan. Elige el modo Plan abajo y describe el objetivo.")); return; }
  const t = pl.task, n = pl.steps.length, on = pl.steps.findIndex(s => s.state === "on");
  p.append(el("h3", null, t.objective.length > 90 ? t.objective.slice(0, 88) + "…" : t.objective));
  p.append(el("p", "lead", pl.live ? "El orquestador lo está preparando" : !n ? "El orquestador no devolvió pasos"
    : pl.approvedAt ? `${on >= 0 ? `Paso ${on + 1} de ${n}` : pl.steps.every(s => !s.valido || s.state === "ok") ? "Terminado" : `${n} pasos`}, aprobado a las ${hhmm(pl.approvedAt)}`
    : `${n} pasos, pendiente de tu aprobación`));
  const ol = el("ol", "track");
  pl.steps.forEach((s, i) => {
    const li = el("li", s.state === "wait" ? "" : s.state), x = el("div");
    let m = nice(s.ejecutor);
    if (!s.valido) m = `no válido: ${s.motivo || "?"}`;
    else if (s.state === "ok") { const a = s.task.attempts || (S.attempts.filter(y => y.task_id === s.task.id));
      m += `, ${[kfmt(tokens(a)) + " tokens", dur(a.reduce((k, y) => k + (y.duration_s || 0), 0))].filter(Boolean).join(", ")}`; }
    else if (s.state === "on") m += `, trabajando desde las ${hhmm(s.task.created_at)}`;
    else if (s.state === "bad") m += ", falló";
    else m += ", en espera";
    x.append(el("div", "t", s.tarea || "(sin tarea)"), el("div", "m", m));
    li.append(el("span", "dot", String(s.n || i + 1)), x); ol.append(li);
  });
  p.append(ol);
  if (!pl.approvedAt && pl.valid) p.append(mainBtn("Aprobar y ejecutar", () => approvePlan(t.id), "go", "pp:aprobar"));
  const live = pl.steps.filter(s => s.state === "on");
  if (live.length) { const b = mainBtn("Detener el plan", async () => { for (const s of live) await cancel(s.task.id); }, "stop", "pp:detener"); b.style.width = "100%"; p.append(b); }
}
async function loadChanges(tid) {
  if (changesCache[tid] && (changesCache[tid].loading || changesCache[tid].files)) return;
  changesCache[tid] = { loading: true };
  try {
    const [code, d] = await Review.fetchChanges(tid);
    changesCache[tid] = code === 200 ? d : { error: d.error || "error", files: [] };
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
          el("p", "lead", `De una respuesta de ${nice(a.provider)} en este chat.`), list));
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
  label.append(`${files.length} archivo${files.length === 1 ? "" : "s"} `, changeDelta(plus, minus));
  const ul = el("ul", "files");
  for (const f of files) {
    const li = el("li");
    li.append(el("span", null, f.path), f.binary ? el("span", "delta", "binario") : changeDelta(f.plus || 0, f.minus || 0));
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
  if (isNaN(t)) return w.left ? `vuelve en ${w.left}` : "";
  const d = new Date(t), h = (t - Date.now()) / 36e5;
  if (h < 20) return `vuelve a las ${d.toLocaleTimeString(globalThis.synodiaLocale.language, { hour: "2-digit", minute: "2-digit" })}`;
  return `vuelve el ${d.toLocaleDateString(globalThis.synodiaLocale.language, { weekday: "long" })}`;
}
function windowText(w) {
  const name = w.window === "semanal" ? "semana" : /5/.test(w.window) ? "ventana de 5 horas" : w.window;
  const r = Math.round(w.remaining), back = r >= 100 ? "" : backAt(w);
  return `${name} ${r >= 100 ? "completa" : `al ${r} %`}${back ? `, ${back}` : ""}`;
}
function panelQuotas(p) {
  p.append(el("h3", null, "Cuotas"));
  const list = el("div", "qlist");
  for (const x of commercial()) {
    const r = remaining(x), q = el("div", "qitem"), d = el("div", "dial" + (isLow(r) ? " low" : ""));
    d.append(dialSvg(r), el("b", null, r == null ? "—" : `${Math.round(r)} %`));
    const info = el("div"); info.append(el("div", "nm", nice(x.name)));
    const w = el("div", "w");
    if ((x.windows || []).length) x.windows.forEach((win, i) => { if (i) w.append(el("br")); w.append(windowText(win) + (Number.isFinite(win.age_min) ? ` · hace ${Math.max(0, win.age_min)} min` : "")); });
    else w.append("sin dato oficial de cuota");
    info.append(w);
    const u = (S.usage7d || {})[x.name] || {};
    q.title = `7 días: ${u.attempts || 0} llamadas${x.fixed ? `; ~${kfmt(x.fixed.tokens)} tokens fijos por llamada` : ""}`;
    if (x.confirmed === false) info.append(el("div", "w warn", "cuenta sin confirmar"));
    else if (x.reserve) info.append(el("div", "w warn", "en reserva: solo si lo pides"));
    if (x.name === "claude") {
      info.append(el("div", "w warn", x.quota_needs_confirmation
        ? "Cuota por confirmar. Auto omite Claude hasta tener una lectura reciente."
        : "El uso directo en Claude puede cambiar esta cuota."),
        el("div", "w", "«Leer ahora» consulta Codex y Antigravity."),
        ghostBtn("Corregir cuota", () => Palette.open({ command: "quota-set", onSuccess: refresh,
          args: { provider: "claude", window: "Weekly Limit Remaining" } }), "pq:claude"));
    }
    q.append(d, info); list.append(q);
  }
  const loc = installed().filter(x => !x.commercial);
  if (loc.length) {
    const q = el("div", "qitem"), d = el("div", "dial"), s = sv("svg", { viewBox: "0 0 62 38", "aria-hidden": "true" });
    s.append(sv("path", { d: "M6 34 A25 25 0 0 1 56 34", fill: "none", stroke: "#a89a7c", "stroke-width": 3, "stroke-dasharray": "3 4" }));
    const b = el("b", null, "libre"); b.style.color = "var(--muted)"; d.append(s, b);
    const info = el("div"); info.append(el("div", "nm", "Local"), el("div", "w", `${loc.map(x => nice(x.name)).join(", ")}, sin cuota`));
    q.append(d, info); list.append(q);
  }
  p.append(list);
  const b = mainBtn("Leer ahora", async () => {
    b.disabled = true; b.textContent = "Leyendo…";
    try {
      const [st, r] = await api("/api/run", { id: "models", args: { refresh: true } });
      const warnings = (r.out || "").split("\n").filter(line => line.startsWith("aviso:"));
      if (st !== 200 || !r.ok) showErr(r.error ? r : {error: (r.out || "").split("\n").slice(-2).join(" ") || "No se pudo leer la cuota."});
      else if (warnings.length) say(warnings.join(" · "), true);
      await refresh();
    } catch (e) { showErr({ error: String(e.message || e) }); }
    finally { b.disabled = false; b.textContent = "Leer ahora"; }
  }, "", "pq:leer");
  b.style.width = "100%"; b.style.marginTop = "18px"; p.append(b);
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
  } else {           // D46: se dibuja al momento; el sondeo no la rehace (perdía lo que tocabas); la salud llega después
    if (box.dataset.k === `settings:${view.project}` && box.querySelector(".settings")) { paintHealth(); return; }
    keepFocus(box, () => { box.textContent = ""; box.append(settingsEl()); });
    loadHealth(false);
  }
  box.dataset.k = `${view.kind}:${view.project}`;
}
const openHidden = new Set();
function projectFicha(project, data) {
  const section = el("section", "project-ficha"), title = el("h2", null, "Dónde estamos");
  const text = data.ficha || "";
  const body = text ? answerEl(text, false) : el("p", "muted", "El proyecto aún no tiene ficha.");
  title.append(ghostBtn("Editar", () => {
    const form = el("form"), input = el("textarea"), status = el("p", "note");
    input.value = text || ["Objetivo", "Decisiones", "Hecho", "Pendiente", "Archivos clave", "Reglas"]
      .map(section => "## " + section).join("\n\n");
    input.maxLength = 2500; input.rows = 12; input.setAttribute("aria-label", "Ficha del proyecto");
    const save = el("button", null, "Guardar"); save.type = "submit";
    const cancel = ghostBtn("Cancelar", () => form.replaceWith(body), "ficha:cancelar");
    form.append(input, save, cancel, status);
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
  }, "ficha:editar"), ghostBtn("Actualizar ahora", () => run("ficha", { proyecto: project, accion: "actualizar" },
    async () => { if (view.kind === "home" && view.project === project) await renderPage(); }), "ficha:actualizar"));
  section.append(title, body);
  if (data.ficha_historial?.length) {
    const history = el("details"), versions = el("ul", "clist"), content = el("div");
    history.append(el("summary", null, "Historial de la ficha"), versions, content);
    let request = 0;
    for (const { version, chars } of data.ficha_historial) {
      const item = el("li");
      item.append(ghostBtn(`${version} · ${chars} caracteres`, async () => {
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
  left.append(el("p", "desc", list.length ? `${list.length} chat${list.length > 1 ? "s" : ""}${plans ? `, ${plans} plan${plans > 1 ? "es" : ""}` : ""}${agents ? `, ${agents} trabajo${agents > 1 ? "s" : ""} de agente` : ""} recientes; última actividad ${ago(list[0].last)}.`
    : "Proyecto sin chats todavía. Escribe abajo para empezar el primero."));
  const h = el("h2", null, "Chats"); h.append(ghostBtn("+ chat nuevo", async () => newChat(p), "h:nuevo")); left.append(h);
  const ul = el("ul", "clist");
  for (const s of list) {
    const li = el("li"); li.tabIndex = 0; li.dataset.k = `hc:${s.session}`;
    const rec = (s.recent || [])[0], live = liveSession(p, s.session);
    li.append(el("span", "ti", (s.pinned ? "◆ " : "") + (s.title || s.session)),
      el("span", "su", live ? "Un modelo trabajando ahora" : rec ? `Último: ${rec.objective}` : `${s.n} turno${s.n === 1 ? "" : "s"}`),
      el("span", "wh", live ? "ahora" : ago(s.last)));
    li.onclick = () => openChat(p, s.session);
    li.onkeydown = e => { if (e.key === "Enter") openChat(p, s.session); };
    ul.append(li);
  }
  if (list.length) left.append(ul);
  for (const [estado, label, help] of [["archivado", "Archivados", "No salen en la barra; siguen enteros."],
    ["eliminado", "Papelera", "Fuera de la vista. El registro de gasto se conserva siempre; restaurar los devuelve tal cual."]]) {
    const hid = hiddenOf(p, estado); if (!hid.length) continue;
    const det = el("details", "hidden-chats"), sm = el("summary"); sm.append(`${label} (${hid.length})`); det.append(sm, el("p", "muted", help));
    det.open = openHidden.has(estado);                   // el sondeo rehace la página: lo desplegado sigue desplegado
    det.ontoggle = () => { if (det.open) openHidden.add(estado); else openHidden.delete(estado); };
    const hl = el("ul", "clist");
    for (const s of hid) {
      const li = el("li", "off"); li.append(el("span", "ti", s.title || s.session), el("span", "su", `${s.n} turno${s.n === 1 ? "" : "s"}, ${ago(s.last)}`));
      const r = el("span", "wh"); r.append(ghostBtn("Restaurar", () => chatState(p, s, null), `hr:${s.session}`));
      if (estado === "archivado") r.append(ghostBtn("A la papelera", () => chatState(p, s, "eliminado"), `hb:${s.session}`));
      li.append(r); hl.append(li);
    }
    det.append(hl); left.append(det);
  }
  const aside = el("section", "aside");
  const hi = el("h2", null, "Instrucciones"), ip = el("p", "clamp", d.instrucciones || "Sin instrucciones. Lo que escribas aquí acompaña a cada chat del proyecto.");
  if (!d.instrucciones) ip.classList.add("muted");
  hi.append(ghostBtn("editar", async () => {
    const ta = el("textarea"); ta.value = d.instrucciones || ""; ta.setAttribute("aria-label", "Instrucciones del proyecto");
    const msg = el("p", "note"), r = el("div", "acts-row");
    r.append(mainBtn("Guardar", async () => {
      const [c, x] = await api("/api/project", { project: p, instrucciones: ta.value });
      if (c !== 200) { msg.className = "note err"; msg.textContent = x.error || "error"; return; }
      d.instrucciones = ta.value; $("v-page").dataset.k = ""; renderPage();
    }, "go", "h:guardar"), mainBtn("Cancelar", async () => { $("v-page").dataset.k = ""; renderPage(); }, "", "h:cancelar"));
    ip.replaceWith(ta); hi.lastChild.hidden = true; ta.after(r, msg); ta.focus();
  }, "h:editar"));
  aside.append(hi, ip);
  const hk = el("h2", null, "Conocimiento"), kin = el("input"); kin.type = "file"; kin.multiple = true; kin.hidden = true;
  kin.accept = ".md,.txt,.py,.json,.csv,.toml,.yaml,.yml,.html,.js,.ts,.css,.sql";
  kin.onchange = () => { addKnowledge([...kin.files]); kin.value = ""; };
  hk.append(ghostBtn("añadir", async () => kin.click(), "h:anadir")); aside.append(hk, kin);
  for (const f of d.conocimiento || []) { const k = el("div", "kf"); k.append(el("span", null, f.nombre), el("span", null, f.bytes >= 1024 ? `${Math.round(f.bytes / 1024)} KB` : `${f.bytes} B`)); aside.append(k); }
  if (!(d.conocimiento || []).length) aside.append(el("p", "muted", "Sin archivos. Añade o suelta aquí archivos de texto; se rechazan credenciales."));
  aside.append(el("p", "note", "")); aside.lastChild.id = "knowMsg";
  const hw = el("h2", null, "Quién trabaja"); hw.append(ghostBtn("cambiar", async () => openSettings(p), "h:cambiar")); aside.append(hw, crewEl(p));
  wrap.append(left, aside);
  return wrap;
}
function crewEl(p) {
  const s = settingsCache[p], box = el("div", "crew");
  if (!s) { box.append(el("span", "muted", "Leyendo…")); return box; }
  const chip = n => { const x = el("span", "p"), o = icon("o-proj"); o.style.color = n === s.orquestacion.cadena[0] ? "#f0b046" : (S.providers.find(q => q.name === n) || {}).commercial ? "#c9a45c" : "#a89a7c"; x.append(o, nice(n)); return x; };
  const r1 = el("div"); r1.append(el("em", null, "Orquesta"));
  const [first, ...rest] = s.orquestacion.cadena;
  if (first) { const c = el("button", "p pick"); c.type = "button"; c.id = "crewOrch"; c.dataset.k = "crew:orch"; c.title = "Cambiar quién orquesta";
    const o = icon("o-proj"); o.style.color = "#f0b046"; c.append(o, nice(first), icon("i-down"));
    c.onclick = e => { e.stopPropagation(); orchMenu(c, p); }; r1.append(c); }
  if (rest.length) { r1.append(el("span", null, "si no hay cuota")); rest.forEach((n, i) => r1.append(el("span", "p", nice(n) + (i < rest.length - 1 ? "," : "")))); }
  const r2 = el("div"); r2.append(el("em", null, "Ejecutan")); s.orquestacion.ejecutores.forEach(n => r2.append(chip(n)));
  const r3 = el("div"); r3.append(el("em", null, "Permisos"), PERM[s.permisos.modo] || s.permisos.modo);
  box.append(r1, r2, r3); return box;
}
async function addKnowledge(list) {
  const out = [];
  for (const f of list) { try { await uploadText(f, view.project); out.push(`${f.name}: agregado`); } catch (e) { out.push(String(e.message || e)); } }
  $("v-page").dataset.k = ""; await renderPage();
  const n = $("knowMsg"); if (n) n.textContent = out.join(" · ");
}
const PERM = { preguntar: "pregunta antes de cada paso", lectura: "lectura automática", edicion: "edita solo en una copia", plan: "solo propone un plan" };
const PERM_HELP = { preguntar: "Cada paso pide tu aprobación.", lectura: "Solo lee; no escribe nada.",
  edicion: "Escribe en una copia que revisas antes de aplicar.", plan: "Propone qué haría, sin tocar nada." };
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
  const head = el("h2", null, "Salud, sin gastar tokens");
  head.append(ghostBtn(healthBusy ? "comprobando…" : "comprobar de nuevo", async () => loadHealth(true), "s:salud"));
  box.append(head);
  if (!h) { box.append(el("p", "muted", healthBusy ? "Comprobando la base, los clientes y las cuotas…" : "No se pudo comprobar.")); return; }
  const ch = el("div", "checks");
  for (const c of h.checks) ch.append(el("div", c.s === "ok" ? "ok" : c.s === "fallo" ? "bad" : "warn", `${c.s === "ok" ? "✓" : c.s === "fallo" ? "✗" : "!"} ${c.what}: ${c.detail}`));
  box.append(ch, el("h2", null, `Memoria propuesta por los agentes (${h.pending.length})`));
  if (!h.pending.length) box.append(el("p", "muted", "Nada pendiente."));
  for (const n of h.pending) {
    const d = el("div", "prop"); d.append(el("div", "muted", `${n.kind} · ${n.project} · de ${n.source || "?"}`), el("div", null, n.text));
    const rr = el("div", "acts-row");
    rr.append(mainBtn("Aceptar", () => memoryAct(n.id, "accept"), "", `m${n.id}:si`), mainBtn("Rechazar", () => memoryAct(n.id, "reject"), "", `m${n.id}:no`));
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
    if (c !== 200) { msg.className = "note err"; msg.textContent = x.error || "error"; return; }
    settingsCache[p] = x; msg.className = "note ok"; msg.textContent = "Guardado: " + text(x) + ".";
    paint();
  };
  const body = el("div");
  const paint = () => keepFocus(body, () => {
    body.textContent = "";
    const s = settingsCache[p], cad = s.orquestacion.cadena, cur = cad[0];
    // 1. quién orquesta: una tarjeta por modelo, un clic
    const h1 = el("h2", null, "Quién orquesta");
    body.append(h1, el("p", "desc", "El orquestador lee tu pedido, propone los pasos de un plan y elige quién hace cada uno. Toca uno para que orqueste este proyecto."));
    const g = el("div", "orchs");
    for (const n of sorted()) {
      const pr = info(n), r = remaining(pr), b = el("button", "ocard"); b.type = "button"; b.dataset.k = "so:" + n;
      b.setAttribute("aria-pressed", String(n === cur));
      const d = el("span", "dial" + (isLow(r) ? " low" : "")); d.append(dialSvg(pr.commercial ? r : null, 34, 21));
      const t = el("span"); t.append(el("span", "nm", nice(n)), el("span", "sb", n === cur ? "orquesta ahora" : pr.commercial ? (r != null ? `cuota ${Math.round(r)} %` : "de pago") : uiText("local_no_quota")));
      b.append(d, t);
      b.onclick = () => n !== cur && save({ cadena: [n, ...cad.filter(x => x !== n)] }, x => `${nice(x.orquestacion.cadena[0])} orquesta`);
      g.append(b);
    }
    body.append(g);
    // 2. relevo
    body.append(el("h2", null, "Si se queda sin cuota"), el("p", "desc", "Le releva el siguiente de esta lista, en orden. Conviene terminar con uno local, que no tiene cuota."));
    const rl = el("ol", "relay");
    cad.slice(1).forEach((n, i) => {
      const li = el("li"); li.append(el("span", "ord", `${i + 2}.`), el("span", "nm", nice(n)));
      if (i > 0) li.append(ghostBtn("subir", () => { const c = [...cad]; [c[i], c[i + 1]] = [c[i + 1], c[i]]; return save({ cadena: c }, x => "relevo " + x.orquestacion.cadena.slice(1).map(nice).join(" → ")); }, `rl:up:${n}`));
      li.append(ghostBtn("quitar", () => save({ cadena: cad.filter(x => x !== n) }, x => "relevo " + (x.orquestacion.cadena.slice(1).map(nice).join(" → ") || uiText("none"))), `rl:x:${n}`));
      rl.append(li);
    });
    if (cad.length < 2) rl.append(el("li", "muted", "Sin relevo: si se queda sin cuota, el plan espera."));
    body.append(rl);
    const add = sorted().filter(n => !cad.includes(n));
    if (add.length) { const a = el("div", "tchips"); a.append(el("span", "lbl", "añadir:"));
      for (const n of add) { const c = el("button", "chip"); c.type = "button"; c.dataset.k = "ra:" + n; c.append("+ " + nice(n));
        c.onclick = () => save({ cadena: [...cad, n] }, x => "relevo " + x.orquestacion.cadena.slice(1).map(nice).join(" → ")); a.append(c); }
      body.append(a); }
    // 3. ejecutores
    body.append(el("h2", null, "Quién hace los pasos"), el("p", "desc", "Los que el orquestador puede elegir para cada paso de un plan."));
    const ex = el("div", "tchips");
    for (const n of sorted()) { const e = el("button", "chip"); e.type = "button"; e.dataset.k = "se:" + n; e.append(nice(n));
      const on = s.orquestacion.ejecutores.includes(n); e.setAttribute("aria-pressed", String(on));
      e.onclick = () => { const list = on ? s.orquestacion.ejecutores.filter(x => x !== n) : [...s.orquestacion.ejecutores, n];
        if (!list.length) { msg.className = "note err"; msg.textContent = "Deja al menos uno."; return; }
        save({ ejecutores: list }, x => "ejecutan " + x.orquestacion.ejecutores.map(nice).join(", ")); };
      ex.append(e); }
    body.append(ex);
    // 4. permisos, umbral, avisos
    const grid = el("div", "set");
    const sm = el("div", "seg");
    for (const m of s.modos) { const b = el("button", null, PERM[m] || m); b.type = "button"; b.dataset.k = "sm:" + m;
      b.setAttribute("aria-pressed", String(s.permisos.modo === m)); b.onclick = () => save({ modo: m }, x => PERM[x.permisos.modo]); sm.append(b); }
    const mb = el("div"); mb.append(sm, el("span", "help", PERM_HELP[s.permisos.modo] || ""));
    const su = el("div", "seg"), steps = [null, 5000, 20000, 50000, 100000], u = s.permisos.umbral_tokens ?? null;
    if (u != null && !steps.includes(u)) steps.push(u);
    for (const v of steps) { const b = el("button", null, v == null ? "sin umbral" : kfmt(v)); b.type = "button"; b.dataset.k = "su:" + v;
      b.setAttribute("aria-pressed", String(u === v)); b.onclick = () => save({ umbral_tokens: v }, x => x.permisos.umbral_tokens == null ? "sin umbral" : `umbral ${kfmt(x.permisos.umbral_tokens)}`); su.append(b); }
    const ub = el("div"); ub.append(su, el("span", "help", "Si una llamada prevé gastar más, Synodia pregunta antes."));
    const nt = el("div"), nl = el("label"), nc = el("input"); nc.type = "checkbox"; nc.checked = notifyOn; nc.style.accentColor = "var(--brass)";
    nc.onchange = async () => {
      if (nc.checked && "Notification" in window && Notification.permission !== "granted") await Notification.requestPermission();
      notifyOn = nc.checked && "Notification" in window && Notification.permission === "granted";
      nc.checked = notifyOn; store.set("orqNotify", notifyOn);
    };
    nl.append(nc, " avisar cuando termine algo con la ventana oculta"); nt.append(nl);
    const lab = t => el("span", null, t);
    grid.append(lab("Permisos"), mb, lab("Umbral de gasto"), ub, lab("Avisos"), nt);
    const test = el("div", "acts-row"), argv = el("textarea"), timeout = el("input");
    argv.value = s.permisos.pruebas ? JSON.stringify(s.permisos.pruebas) : "";
    argv.setAttribute("aria-label", "Comando de pruebas como lista JSON");
    argv.placeholder = '["python", "-B", "-m", "unittest", "discover", "-s", "tests", "-q"]';
    timeout.type = "number"; timeout.min = 1; timeout.max = 3600;
    timeout.value = s.permisos.pruebas_timeout_s ?? 600;
    timeout.setAttribute("aria-label", "Tiempo límite de pruebas en segundos");
    test.append(argv, timeout, " segundos", mainBtn("Guardar comando", async () => {
      let args;
      try { args = argv.value.trim() ? JSON.parse(argv.value) : null; }
      catch { msg.textContent = "Escribe el comando como una lista JSON."; return; }
      await save({ pruebas: args, pruebas_timeout_s: Number(timeout.value) }, () => "comando de pruebas");
    }, "", "settings:pruebas"));
    body.append(el("h2", null, "Permisos y avisos"), grid, el("h2", null, "Pruebas del proyecto"), test);
  });
  paint();
  const hb = el("div"); hb.id = "healthBox";
  sec.append(el("p", "desc", `Ajustes del proyecto «${p}». Cada cambio se guarda al tocarlo.`), providerControls(p), body, msg, hb);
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
const KEYS = [["Enter", "enviar (Shift+Enter, salto de línea)"], ["Esc", "detener lo que trabaja en este chat, o cerrar"], ["Ctrl K", "todas las acciones"],
  ["Alt N", "chat nuevo"], ["Ctrl Shift F", "buscar en los chats"], ["Ctrl B", "panel"], ["Ctrl ,", "ajustes"], ["F1", "estos atajos"]];
for (const [k, d] of KEYS) { const tr = el("tr"), td = el("td"); td.append(el("kbd", null, k)); tr.append(td, el("td", null, d)); $("keysT").append(tr); }
function stopCurrent() {
  if (view.kind !== "chat") return;
  const live = turns.filter(t => LIVE.includes(t.status));
  if (live.length) cancel(live[live.length - 1].id);
}
document.addEventListener("keydown", e => {
  if (e.defaultPrevented || document.querySelector(".rv-dr:not(.rv-inline)") || document.querySelector("#synodia-palette[open]")) return;
  const k = e.key.length === 1 ? e.key.toLowerCase() : e.key, ctrl = e.ctrlKey || e.metaKey;
  if (ctrl && !e.altKey && !e.shiftKey && k === "k") { e.preventDefault(); if (window.Palette) Palette.open({}); }
  else if (ctrl && e.shiftKey && !e.altKey && k === "f") { e.preventDefault(); $("q").focus(); $("q").select(); }
  else if (e.altKey && !ctrl && k === "n") { e.preventDefault(); newChat(); }
  else if (ctrl && !e.altKey && k === "b") { e.preventDefault(); $("toggle").click(); }
  else if (ctrl && !e.altKey && k === ",") { e.preventDefault(); openSettings(); }
  else if (k === "F1") { e.preventDefault(); $("keys").hidden = !$("keys").hidden; }
  else if (k === "Escape") {
    if (!$("keys").hidden) { $("keys").hidden = true; return; }
    if (["menu", "fmenu", "moreMenu"].some(m => !$(m).hidden)) { hideMenus(); return; }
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
      const n = new Notification(`Synodia · ${DONE.includes(t.status) ? "terminado" : t.status}`, { body: (t.objective || "").slice(0, 140), tag: id });
      n.onclick = () => { window.focus(); if (t.session) openChat(t.project || "general", t.session); n.close(); };
    }
  wasLive = live;
}

/* arranque */
setMode(mode);
paintChips();
refresh().then(async () => {
  paintFolder(); paintHint(); poll();
  if (!sessions.length && (await loadProviderSetup())?.ready.length === 0 && view.kind !== "settings") openSettings();
}).catch(e => { if (e.message !== "403") $("where").textContent = uiText("connection_failed"); });
