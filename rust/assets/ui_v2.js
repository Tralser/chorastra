"use strict";
/* =====================================================================================================
   Project home and settings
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
  } else if (view.kind === "today") {
    const [code, d] = await api("/api/today");
    if (my !== pageSeq || view.kind !== "today") return;
    keepFocus(box, () => { box.replaceChildren(code === 200 ? todayEl(d) : el("p", "empty", d.error)); });
  } else if (view.kind === "welcome") {
    if (box.dataset.k === `welcome:${view.project}` && box.querySelector(".wizard")) return;
    keepFocus(box, () => { box.textContent = ""; box.append(welcomeEl()); });
  } else {           // drawn at once; polling does not rebuild it (that would lose what you were touching); health arrives later
    if (box.dataset.k === `settings:${view.project}` && box.querySelector(".settings")) { paintHealth(); return; }
    keepFocus(box, () => { box.textContent = ""; box.append(settingsEl()); });
    loadHealth(false);
  }
  box.dataset.k = `${view.kind}:${view.project}`;
}

$("settingsBtn").onclick = () => openSettings();
$("palBtn").onclick = () => { if (window.Palette) Palette.open({}); };
$("newChat").onclick = () => newChat();
$("skyBtn").onclick = e => { e.stopPropagation(); ctxMenu($("skyBtn"), SKIES.map(sky => ({ label: uiText(`sky_${sky}`), hint: sky === currentSky() ? uiText("sky_current") : "",
  fn: () => { chooseSky(sky); if (view.kind === "settings") { $("v-page").dataset.k = ""; renderPage(); } } }))); };

/* =====================================================================================================
   Atajos y avisos
   ===================================================================================================== */
const KEYS = [["Enter", uiText("key_send")], ["Esc", uiText("key_esc")], ["Ctrl K", uiText("key_palette")],
  ["Alt N", uiText("key_new_chat")], ["Alt T", uiText("today_title")], ["↑", uiText("key_last_message")], ["Ctrl Shift F", uiText("key_search")], ["Ctrl B", uiText("key_panel")], ["Ctrl ,", uiText("key_settings")], ["F1", uiText("key_help")]];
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
  if (e.defaultPrevented || document.querySelector(".rv-dr:not(.rv-inline)") || document.querySelector("dialog[open]")) return;
  const k = e.key.length === 1 ? e.key.toLowerCase() : e.key, ctrl = e.ctrlKey || e.metaKey;
  if (ctrl && !e.altKey && !e.shiftKey && k === "k") { e.preventDefault(); if (window.Palette) Palette.open({}); }
  else if (ctrl && e.shiftKey && !e.altKey && k === "f") { e.preventDefault(); $("q").focus(); $("q").select(); }
  else if (e.altKey && !ctrl && k === "n") { e.preventDefault(); newChat(); }
  else if (e.altKey && !ctrl && k === "t") { e.preventDefault(); openToday(); }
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
let wasLive = null, wasSinging = [];
function notifyDone() {
  const running = S.attempts.filter(a => LIVE.includes(a.status)).map(a => a.id);
  if (singOn) { const done = S.attempts.filter(a => wasSinging.includes(a.id) && DONE.includes(a.status)); if (done.length) singDone(done); }
  wasSinging = running;
  const live = new Set(S.attempts.filter(a => LIVE.includes(a.status)).map(a => a.task_id));
  if (wasLive && notifyOn && document.hidden)
    for (const id of wasLive) {
      const t = S.tasks.find(x => x.id === id);
      if (live.has(id) || !t) continue;
      const n = new Notification(`Chorastra · ${DONE.includes(t.status) ? uiText("complete") : t.status}`, { body: (t.objective || "").slice(0, 140), tag: id });
      n.onclick = () => { window.focus(); if (t.session) openChat(t.project || "general", t.session); n.close(); };
    }
  wasLive = live;
}

/* startup */
setMode(mode);
paintChips();
bootAuth().then(() => refresh()).then(async () => {
  if (view && !$("prompt").value) swapDraft(view);
  paintFolder(); paintHint(); poll();
  if (!sessions.length && (await loadProviderSetup())?.ready.length === 0 && view.kind !== "settings" && view.kind !== "welcome") openWelcome();
}).catch(e => { if (e.message !== "403") $("where").textContent = uiText("connection_failed"); });
