"use strict";
const uiText = (key, values) => globalThis.chorastraLocale.text(key, values);
/* Chorastra UI: logic for ui_v2.html.
   - Data enters as text or nodes, never as HTML.
   - No drawing timers at rest; polling (1.2–4 s) only runs while the window is visible, and the
     "N s" clock only while something is working.
   - Whatever can be chosen is never typed: projects, chats, models, folders, and settings are picked.
   - `api`, `poll`, and `showErr` are global on purpose: review.js and palette.js use them. */

// The one-time startup code arrives in #code=… (never the permanent token); it is exchanged once and removed from the URL.
let TOKEN = sessionStorage.getItem("orqToken") || "";
let authReady = false;
async function bootAuth() {
  const m = location.hash.match(/code=([\w-]+)/);
  if (m) authReady = false;
  try {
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
            noToken = false;
            sessionStorage.setItem("orqToken", TOKEN);
          }
        }
      } catch (e) { /* handled as missing token by refresh */ }
    }
  } finally {
    authReady = true;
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
function emptyState(symbol, message, hint) {
  const row = el("p", "empty-state"), text = el("span", null, message);
  if (hint) text.append(el("small", null, hint));
  row.append(icon(symbol), text);
  return row;
}
const pct = n => (Math.round(n) / 100).toLocaleString(globalThis.chorastraLocale.language, { style: "percent" });      // "57%" or "57 %"
const store = { get: (k, d) => { try { const v = localStorage.getItem(k); return v == null ? d : JSON.parse(v); } catch (e) { return d; } },
  set: (k, v) => { try { localStorage.setItem(k, JSON.stringify(v)); } catch (e) { /* browser storage quota */ } } };

const LIVE = ["running", "starting", "queued"];
const DONE = ["succeeded", "completed"];
const QUOTA = ["rate_limited", "waiting_quota"];
const NAMES = { claude: "Claude", codex: "Codex", agy: "Gemini", "agy-claude": "Agy Claude", ollama: "Ollama", "qwen-4b": "Qwen 4B", "gpt-oss": "GPT-OSS",
  "qwen-iq4": "Qwen IQ4", strata: "Strata" };
const nice = p => NAMES[p] || (p && p.startsWith("fake") ? p : p ? p.charAt(0).toUpperCase() + p.slice(1) : "?");
const AGENTS = ["claude", "agy", "codex"];

/* ---------- formatting ---------- */
const kfmt = n => n == null ? "?" : n >= 1000 ? (n / 1000).toLocaleString(globalThis.chorastraLocale.language, { maximumFractionDigits: n >= 10000 ? 0 : 1 }) + " K" : String(Math.round(n));
const dur = s => s == null ? "" : s < 60 ? `${Math.round(s)} s` : `${Math.round(s / 60)} min`;
const hhmm = t => new Date(t * 1000).toLocaleTimeString(globalThis.chorastraLocale.language, { hour: "2-digit", minute: "2-digit" });
const today = t => new Date(t * 1000).toDateString() === new Date().toDateString();
const dshort = t => new Date(t * 1000).toLocaleDateString(globalThis.chorastraLocale.language, { day: "numeric", month: "short" });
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

/* ---------- state ---------- */
let S = null, sessions = [], seq = 0, stateAt = 0, turns = [], turnsKey = "";
let view = store.get("orqView", null);           // {kind: chat|home|settings, project, session?}
let mode = store.get("orqMode", "chat");
let picked = [];                                  // chosen providers; empty = Auto
let opts = Object.assign({ data: "personal", effort: "", budget: "", memory: false, pool: "todos" }, store.get("orqOpts", {}));
let panelTab = "plan", panelTask = null;
const settingsCache = Object.create(null);                         // proyecto → /api/settings
const changesCache = {};                          // agent task → /api/changes
const liveText = {};
const liveStreaming = {};
const liveAgentEvent = {};
const agentStreamOffset = {};
let imgs = [], files = [], gateReq = null;

/* ---------- API (global: review.js and palette.js use it) ---------- */
async function api(path, body) {
  const raw = body instanceof Blob;
  const opt = body ? { method: "POST", headers: { "Content-Type": raw ? (body.type || "application/octet-stream") : "application/json",
    "X-Chorastra-Token": TOKEN }, body: raw ? body : JSON.stringify(body) } : { headers: { "X-Chorastra-Token": TOKEN } };
  const r = await fetch(path, opt);
  if (r.status === 403) {        // token from another `chorastra app` run: not reused
    if (authReady) {
      sessionStorage.removeItem("orqToken"); noToken = true;
      $("where").textContent = uiText("no_token_app");
    }
    throw new Error("403");
  }
  let data;
  try { data = await r.json(); } catch (e) { data = { error: uiText("invalid_server_response", { status: r.status }) }; }
  return [r.status, data];
}
function showErr(r) { say((r && (r.error || r.out)) || uiText("error_generic"), true); }
let hintTimer = null;
function say(text, bad) {           // messages in the help line under the composer; it returns to the mode's help on its own
  const h = $("hint"); clearTimeout(hintTimer);
  h.textContent = text; h.classList.toggle("err", !!bad);
  hintTimer = setTimeout(paintHint, bad ? 9000 : 5000);
}

/* ---------- polling: a single chain, only while the window is visible ---------- */
let refreshSeq = 0, noToken = false;      // without a valid token there is no point in polling
async function refresh() {
  const my = ++refreshSeq;
  const [c1, st] = await api("/api/state");
  const [c2, rows] = await api("/api/sessions");
  if (my !== refreshSeq || c1 !== 200) return;          // an old response never overwrites a newer one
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
  if (noToken || !authReady || !TOKEN) return;
  if (polling) { pollAgain = true; return; }
  polling = true; clearTimeout(pollTimer);
  try {
    const [, evs] = await api("/api/events?since=" + seq);
    if (evs.length) { for (const e of evs) seq = Math.max(seq, e.seq); lastChange = performance.now(); await refresh(); }
    else if (Date.now() - stateAt > ((S.cuotas_auto || {}).pendiente ? 3000 : 20000)) {
      await refresh();                                           // quotas read automatically, and their age
    }
  } catch (e) { if (e.message !== "403") $("where").textContent = uiText("connection_failed"); } finally { polling = false; }
  if (pollAgain) { pollAgain = false; return poll(); }
  if (document.hidden && !(notifyOn && busy())) return;          // hidden: no polling, except to announce completion
  const recent = performance.now() - lastChange < 30000;
  pollTimer = setTimeout(poll, document.hidden ? 5000 : busy() || recent ? 1200 : 4000);
}
document.addEventListener("visibilitychange", () => { if (!document.hidden && authReady && TOKEN && !noToken) poll(); });

// "N s" clock: a 1 s interval only while something is working; none at rest.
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
  view = v; store.set("orqView", v); swapDraft(v); hideMenus(); closeGate(); showSide(false);
  $("v-page").dataset.k = ""; $("v-page").scrollTop = 0;     // entering a page redraws it with current data
  if (v.kind === "chat") store.set("orqLast", Object.assign(store.get("orqLast", {}), { [v.project]: v.session }));
  if (v.kind !== "chat") { turns = []; turnsKey = ""; }
  const ready = Promise.all([ensureSettings(v.project), v.kind === "chat" ? loadTurns() : null]).then(() => { renderAll(true); paintHint(); });
  if (v.kind === "chat") { turns = turnsKey === `${v.project}\u0000${v.session}` ? turns : []; }
  renderAll(true);
  return ready;
}
const openChat = (project, session) => go({ kind: "chat", project, session });
async function openTurn(project, session, task) {       // a chat, at one of its turns
  if (view.kind !== "chat" || view.project !== project || view.session !== session) await openChat(project, session);
  if (task) goToTurn(task);
}
const openHome = project => go({ kind: "home", project });
const openSettings = project => go({ kind: "settings", project: project || view.project });
const openWelcome = project => go({ kind: "welcome", project: project || view.project });

function lastChat(p) {                  // the project's last open chat if still listed; otherwise the most recent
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
  const noComposer = ["welcome", "settings", "today"].includes(view.kind);
  $("composer").hidden = noComposer;
  $("hint").hidden = noComposer;
  if (chat) { renderScore(); renderLog(scroll); } else renderPage();
  renderPanel(); paintModels(); clock();
}

/* =====================================================================================================
   Sidebar: projects and chats, search, quota moons
   ===================================================================================================== */
function keepFocus(box, build) {         // rebuild a container without losing focus (found again by data-k)
  const a = document.activeElement, k = a && box.contains(a) ? a.dataset.k : null;
  build();
  if (k) { const n = [...box.querySelectorAll("[data-k]")].find(x => x.dataset.k === k); if (n) n.focus({ preventScroll: true }); }
}
function projects() {
  const out = [];
  for (const s of sessions) if (!out.includes(s.project)) out.push(s.project);
  for (const p of [...store.get("orqProjects", []), ...(S?.template_projects || [])]) {
    if (!out.includes(p)) out.push(p);
  }
  if (view && view.project && !out.includes(view.project)) out.unshift(view.project);
  return out;
}
const liveSession = (p, s) => S.tasks.some(t => t.project === p && t.session === s && LIVE.includes(t.status));
const hiddenOf = (p, estado) => sessions.filter(s => s.project === p && s.estado === estado).sort((a, b) => b.last - a.last);
function chatsOf(p) {
  return sessions.filter(s => s.project === p && !s.estado).sort((a, b) => (b.pinned ? 1 : 0) - (a.pinned ? 1 : 0) || b.last - a.last);
}
function renderSide() {               // polling never overwrites a new project that is being typed
  if (!$("tree").querySelector("input.pname")) keepFocus($("tree"), buildTree);
  paintDials(); paintToday();
}
function buildTree() {
  const nav = $("tree"); nav.textContent = "";
  nav.append(el("h2", null, uiText("projects")));
  for (const p of projects()) {
    const box = el("div", "proj"), cur = view.project === p, list = chatsOf(p);
    const b = el("button", "pb" + (cur ? " cur" : "")); b.type = "button"; b.dataset.k = "p:" + p;
    const o = sigil(p, "sigil o");
    b.append(o, el("span", null, p), el("span", "n", String(list.length || "")));
    b.title = uiText("open_project", { project: p });
    b.onclick = () => lastChat(p) ? openChat(p, lastChat(p)) : openHome(p);     // one click enters; the options live in "⋯"
    const row = el("div", "prow"); row.append(b, wheel("pw:" + p, uiText("project_options", { project: p }), () => projectItems(p))); box.append(row);
    if (cur) {
      const ul = el("ul", "chats");
      const sel = view.kind === "chat" ? view.session : null;
      let shown = list.slice(0, 4);
      if (sel && !shown.some(s => s.session === sel)) {      // the open chat is always visible
        const open = list.find(s => s.session === sel) || { project: p, session: sel, title: null, n: 0 };
        shown = [open, ...shown.slice(0, 3)];
      }
      for (const s of shown) {
        const li = el("li"), cb = el("button"); cb.type = "button"; cb.dataset.k = `s:${p}/${s.session}`;
        cb.append(el("span", null, s.title || (s.n ? s.session : uiText("new_chat"))));
        cb.title = s.title && s.title !== s.session ? `${s.title} (${s.session})` : s.session;
        if (s.session === sel) cb.setAttribute("aria-current", "page");
        if (liveSession(p, s.session)) { const i = el("i", "live"); i.title = uiText("active_model"); cb.append(i); }
        else if (s.session !== sel && hasDraft(p, s.session)) cb.append(el("span", "pinmark", uiText("draft")));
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
  nb.append(el("span", "plus", "+"), el("span", null, uiText("new_project")));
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

const MOON = 17;                      // radius inside a 40-unit square
function moonSvg(value) {              // what is left of a quota is a waning moon: full = all of it, dark = none
  const s = sv("svg", { class: "moon", viewBox: "0 0 40 40", "aria-hidden": "true" });
  if (value == null) { s.append(sv("circle", { class: "none", cx: 20, cy: 20, r: MOON - .5 })); return s; }
  const left = Math.max(0, Math.min(100, value)) / 100;
  s.append(sv("circle", { class: "shade", cx: 20, cy: 20, r: MOON }));
  if (left > 0) s.append(sv("path", { class: "lit", d: `M20 ${20 - MOON}A${MOON} ${MOON} 0 0 0 20 ${20 + MOON}A${(MOON * Math.abs(2 * left - 1)).toFixed(2)} ${MOON} 0 0 ${left > .5 ? 0 : 1} 20 ${20 - MOON}Z` }));
  s.append(sv("circle", { class: "rim", cx: 20, cy: 20, r: MOON }));
  return s;
}
const remaining = p => {                // the tightest shared window; the limit of a single model does not stop the others
  const shared = (p.windows || []).filter(w => p.name !== "claude" || !/\bweekly (?!limit)/i.test(w.window));
  return shared.length ? Math.min(...shared.map(w => w.remaining)) : null;
};
const accessText = p => p && p.access ? uiText(`access_${p.access}`) : "";      // signed out or without a plan: Chorastra skips it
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
    voiced(d, p.name); d.append(moonSvg(r), el("b", null, r == null ? "—" : pct(r)), el("span", null, nice(p.name)));
    if (p.access) { d.classList.add("off"); d.title = `${nice(p.name)}: ${accessText(p)}`; }
    box.append(d);
  }
  box.hidden = !list.length;
  box.title = uiText("remaining_quotas_tooltip");
  paintLaterList();
}

/* narrow windows: the sidebar becomes a drawer */
function showSide(open) {
  document.body.classList.toggle("side-open", open);
  $("sideBtn").setAttribute("aria-expanded", String(open));
}
$("sideBtn").onclick = e => { e.stopPropagation(); showSide(true); $("newChat").focus(); };
$("main").addEventListener("pointerdown", e => { if (!e.target.closest("#sideBtn")) showSide(false); });
document.addEventListener("keydown", e => { if (e.key === "Escape") showSide(false); });

/* chat search: type the text, pick the result */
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
      const found = marked(h.fragmento || "", q);
      found.className = "su"; found.prepend(`${h.project}: `);
      b.append(el("span", "ti", (sessions.find(s => s.project === h.project && s.session === h.session) || {}).title || h.session), found);
      b.onclick = () => { clearSearch(); openTurn(h.project, h.session, h.task_id); };
      box.append(b);
    }
  }, 250);
});
const plain = s => s.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();
function marked(text, query) {            // the searched words stand out, with or without accents; it starts near the first one
  const words = plain(query).replace(/"/g, " ").split(/\s+/).filter(w => w.length > 1), out = el("span"), chars = [...text];
  const folded = chars.map(c => plain(c) || c), flat = folded.join(""), hit = new Uint8Array(flat.length);
  for (const w of words) for (let i = flat.indexOf(w); i >= 0; i = flat.indexOf(w, i + 1)) hit.fill(1, i, i + w.length);
  let at = 0, run = "", on = 0;
  const flush = () => { if (run) out.append(on ? el("mark", null, run) : run); run = ""; };
  const skip = Math.max(0, hit.indexOf(1) - 18);
  chars.forEach((c, i) => { const now = hit[at]; if (at >= skip) { if (now !== on) { flush(); on = now; } run += c; } at += folded[i].length; });
  flush();
  if (skip) out.prepend("…");
  return out;
}
function clearSearch() { clearTimeout(searchTimer); $("q").value = ""; $("results").hidden = true; $("tree").hidden = false; }
$("q").addEventListener("keydown", e => { if (e.key === "Escape") { e.stopPropagation(); clearSearch(); } });

/* =====================================================================================================
   Cabecera
   ===================================================================================================== */
const curSession = () => sessions.find(s => s.project === view.project && s.session === view.session) || {};
function planOf(list) {            // the chat's last plan and the state of its steps (from the tasks it launched)
  const plans = list.filter(t => t.kind === "plan");
  if (!plans.length) return null;
  const p = plans[plans.length - 1], pasos = ((p.orq || {}).plan || {}).pasos || [];
  const after = list.filter(t => t.created_at >= p.created_at && t.kind !== "plan");
  const resultByStep = new Map(((p.orq || {}).step_results || []).map(r => [r.step, r]));
  const byId = new Map(after.map(t => [t.id, t]));
  const steps = pasos.map(s => {
    const rec = resultByStep.get(s.n);
    const byRec = rec && rec.task_id ? byId.get(rec.task_id) || null : null;
    const suffix = `\n\nTask:\n${s.tarea}`;
    const runs = after.filter(t => t.objective === s.tarea || (s.tarea && String(t.objective || "").endsWith(suffix)));
    const last = runs[runs.length - 1];   // a step that is tried again counts by its last run
    const t = byRec && last && last.created_at > byRec.created_at ? last : byRec || last || null;
    return { ...s, task: t, state: !s.valido ? "bad" : !t ? "wait" : LIVE.includes(t.status) ? "on" : DONE.includes(t.status) ? "ok" : "bad" };
  });
  const started = steps.filter(s => s.task).map(s => s.task.created_at);
  return { task: p, steps, approvedAt: started.length ? Math.min(...started) : null,
    live: LIVE.includes(p.status), valid: steps.filter(s => s.valido).length };
}
function planResumeTargets(pl) {
  if (!pl || pl.live || !pl.approvedAt || pl.steps.some(s => s.state === "on")) return null;
  const failed = pl.steps.filter(s => s.valido && s.state === "bad").map(s => s.n);
  const waiting = pl.steps.filter(s => s.valido && s.state === "wait").map(s => s.n);
  const targets = [...failed, ...waiting].sort((a, b) => a - b);
  if (!targets.length) return null;
  const label = failed.length && !waiting.length
    ? (failed.length === 1 ? uiText("plan_retry_step", { step: failed[0] }) : uiText("plan_retry_failed", { count: failed.length }))
    : uiText("plan_run_remaining", { count: targets.length });
  return { steps: targets, label };
}
const planSelectedSteps = new Map();
function selectedPlanSteps(tid, validSteps) {
  let set = planSelectedSteps.get(tid);
  if (!set) {
    set = new Set(validSteps);
    planSelectedSteps.set(tid, set);
  }
  return set;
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
  if ($("title").querySelector("input")) return;          // being renamed: do not overwrite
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
  } else if (view.kind === "today") {
    $("title").textContent = uiText("today"); $("title").title = "";
    $("where").textContent = new Date().toLocaleDateString(globalThis.chorastraLocale.language, { weekday: "long", day: "numeric", month: "long" });
  } else {
    $("title").textContent = uiText("settings"); $("title").title = "";
    $("where").textContent = uiText("of_project", { project: view.project });
  }
  $("moreBtn").hidden = view.kind !== "chat" || !curSession().n;
  paintCompactionButton();
  const away = view.kind !== "chat", hb = $("homeBtn");      // outside the chat, the same button returns to the score
  hb.textContent = ""; hb.append(icon(away ? "i-back" : "i-proj"), away ? uiText("back_to_chat") : uiText("project"));
  hb.title = away ? uiText("back_to_project_chat") : uiText("project_home_title", { project: view.project });
  document.title = view.kind === "chat" ? `${$("title").textContent} · Chorastra` : view.kind === "today" ? `${uiText("today")} · Chorastra` : `${view.project} · Chorastra`;
}
$("homeBtn").onclick = () => view.kind === "chat" ? openHome(view.project) : backToChat(view.project);

/* chat "⋯" menu: rename, pin, export, classic view */
$("moreBtn").onclick = e => {
  e.stopPropagation();
  const m = $("moreMenu"), open = m.hidden; hideMenus();
  if (!open) return;
  m.textContent = "";
  fillMenu(m, [...chatItems(view.project, curSession()), "-", { label: uiText("open_classic_view"), fn: () => { location.href = "/clasica"; } }]);
  m.hidden = false; $("moreBtn").setAttribute("aria-expanded", "true");
  const first = m.querySelector("button"); if (first) first.focus();
};
/* option wheels: the same floating menu for projects and chats, in the sidebar and in the header */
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
  const x = r.left + w + 8 <= innerWidth ? r.left : r.right - w;      // to the right of the button when it fits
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
    { headers: { "X-Chorastra-Token": TOKEN } });
  if (!resp.ok) { say(uiText("export_failed", { status: resp.status }), true); return; }
  const url = URL.createObjectURL(await resp.blob()), a = el("a");
  a.href = url; a.download = `${p}-${s}.md`.replace(/[^\w.-]+/g, "_");
  document.body.append(a); a.click(); a.remove(); URL.revokeObjectURL(url);
}
