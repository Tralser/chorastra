"use strict";
/* What is being written belongs to its chat: it waits there when you leave, also after closing the app.
   And before a question is sent, the answer may already be in another chat. */
const DRAFTS_KEPT = 40, DRAFT_MAX = 40000;
let drafts = store.get("orqDrafts", {}), draftOf = null, draftTimer = null;
const chatKey = (project, session) => `${project}\u0000${session}`;
function draftKey(v) {                    // chats that do not exist yet share one draft per project, so it is never lost
  const fresh = v.kind !== "chat" || (!sessions.some(s => s.project === v.project && s.session === v.session)
    && /^\d{4}-\d\d-\d\d \d\d:\d\d$/.test(v.session));
  return chatKey(v.project, fresh ? "" : v.session);
}
const hasDraft = (project, session) => Boolean(drafts[chatKey(project, session)]);
function saveDraft() {
  clearTimeout(draftTimer); draftTimer = null;
  if (draftOf == null || editing) return;
  const text = $("prompt").value.slice(0, DRAFT_MAX);
  if (text.trim() || imgs.length || files.length) drafts[draftOf] = { text, imgs, files, at: Date.now() };
  else delete drafts[draftOf];
  const old = Object.keys(drafts).sort((a, b) => drafts[b].at - drafts[a].at).slice(DRAFTS_KEPT);
  for (const k of old) delete drafts[k];
  store.set("orqDrafts", drafts);
}
function swapDraft(v) {                   // called on every change of view
  const key = draftKey(v);
  if (key === draftOf) return;
  saveDraft();
  editing = null; draftOf = key;
  const d = drafts[key] || {};
  $("prompt").value = d.text || ""; imgs = d.imgs || []; files = d.files || [];
  paintChips(); autoGrow(); lookAsked();
}
function sentDraft() {                    // the message went out: from now on the composer belongs to its chat
  if (draftOf != null) delete drafts[draftOf];
  draftOf = view.kind === "chat" ? chatKey(view.project, view.session) : draftKey(view);
  delete drafts[draftOf];
  store.set("orqDrafts", drafts);
  lookAsked();
}
$("prompt").addEventListener("input", () => { clearTimeout(draftTimer); draftTimer = setTimeout(saveDraft, 400); lookAsked(); });
addEventListener("pagehide", saveDraft);
document.addEventListener("visibilitychange", () => { if (document.hidden) saveDraft(); });

/* ↑ in an empty composer brings back the last message of this chat, to correct it or send it again */
$("prompt").addEventListener("keydown", e => {
  if (e.key !== "ArrowUp" || e.shiftKey || e.ctrlKey || e.altKey || $("prompt").value || editing || view?.kind !== "chat") return;
  const last = turns.filter(t => ["ask", "council", "plan"].includes(t.kind) && t.objective && !t.orq?.automatic_audit).at(-1);
  if (!last) return;
  e.preventDefault();
  const t = $("prompt"); t.value = last.objective; t.setSelectionRange(t.value.length, t.value.length);
  autoGrow(); paintHint(); saveDraft();
});

/* the same question, already answered: reading it again is free */
let askedTimer = null, askedSeq = 0, askedNo = "";
function hideAsked() { $("asked").hidden = true; $("asked").textContent = ""; }
function lookAsked() {
  clearTimeout(askedTimer);
  const text = $("prompt").value.trim(), my = ++askedSeq;
  if (text.length < 12 || text.length > 1500 || text === askedNo || !chatMode() || editing || imgs.length || files.length) { hideAsked(); return; }
  askedTimer = setTimeout(async () => {
    const [code, hits] = await api(`/api/similar?q=${encodeURIComponent(text)}&project=${encodeURIComponent(view.project)}`).catch(() => [0]);
    if (my !== askedSeq) return;
    hideAsked();
    if (code !== 200 || !hits.length) return;
    const h = hits[0], box = $("asked"), line = el("span"), when = ago(h.at), who = h.providers.map(nice).join(", ");
    line.append(uiText(h.project === view.project ? "asked_before" : "asked_before_in", { when, project: h.project, providers: who }), " ", el("q", null, autoTitle(h.question)));
    const no = ghostBtn("", () => { askedNo = text; hideAsked(); }, "asked:no");
    no.append(icon("i-x")); no.setAttribute("aria-label", uiText("asked_dismiss")); no.title = uiText("asked_dismiss");
    box.append(line, ghostBtn(uiText("asked_open"), () => openTurn(h.project, h.session, h.task), "asked:open"), no);
    box.hidden = false;
  }, 450);
}
