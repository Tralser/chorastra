"use strict";
/* Send later: the message waits for a time or for a plan to renew. Also what the pace of each plan suggests. */
const clockAt = t => new Date(t * 1000).toLocaleTimeString(globalThis.chorastraLocale.language, { hour: "2-digit", minute: "2-digit" });
function whenText(t) {
  const d = new Date(t * 1000), now = new Date();
  if (d.toDateString() === now.toDateString()) return uiText("later_today", { time: clockAt(t) });
  now.setDate(now.getDate() + 1);
  if (d.toDateString() === now.toDateString()) return uiText("later_next", { time: clockAt(t) });
  return uiText("later_day", { day: d.toLocaleDateString(globalThis.chorastraLocale.language, { weekday: "long" }), time: clockAt(t) });
}
const resetOf = w => { const t = w.resets_at ? Date.parse(w.resets_at) / 1000 : NaN; return t > Date.now() / 1000 ? t : null; };
function renewalOf(p) {                   // same rule as later.renewal: the last spent window, or the nearest renewal
  const wins = (p.windows || []).map(w => [w.remaining, resetOf(w)]).filter(x => x[1]);
  const spent = wins.filter(x => x[0] <= (S.policy?.reserve_pct ?? 5)).map(x => x[1]);
  return spent.length ? Math.max(...spent) : wins.length ? Math.min(...wins.map(x => x[1])) : null;
}
function laterTimes() {
  const at = (days, hour) => { const d = new Date(); d.setDate(d.getDate() + days); d.setHours(hour, 0, 0, 0); return d.getTime() / 1000; };
  const now = Date.now() / 1000, out = [[uiText("later_hour"), now + 3600]];
  if (at(0, 22) - now > 3600) out.push([uiText("later_tonight"), at(0, 22)]);
  out.push([uiText("later_tomorrow"), at(1, 8)]);
  return out;
}
function laterItems(names, send) {
  const paid = commercial().filter(p => !p.access && (!names.length || names.includes(p.name)));
  const items = paid.map(p => [p, renewalOf(p)]).filter(x => x[1]).map(([p, t]) =>
    ({ label: uiText("later_renews", { provider: nice(p.name) }), hint: whenText(t), fn: () => send({ provider: p.name }) }));
  if (items.length) items.push("-");
  for (const [label, t] of laterTimes()) items.push({ label, hint: whenText(t), fn: () => send({ at: t }) });
  return items;
}
async function addLater(kind, body, when) {
  const [code, r] = await api("/api/later", { action: "add", project: view.project, session: view.session, kind, body, when });
  if (code !== 200) { showErr(r); return false; }
  say(uiText("later_saved", { when: whenText(r.due_at) }));
  await refresh();
  return true;
}
$("laterBtn").onclick = e => {
  e.stopPropagation();
  if (!$("prompt").value.trim()) { say(uiText("later_write_first")); $("prompt").focus(); return; }
  const saved = modelUnavailable ? modelPreference() : null;
  ctxMenu($("laterBtn"), laterItems(saved ? saved.providers : picked, when => send(when)));
};
function laterCard(x) {
  const [e, b] = entry(x.due_at, "you"), failed = x.state === "failed";
  e.dataset.tid = `later-${x.id}`;
  b.append(byLine(failed ? uiText("later_failed") : uiText("later_goes_out", { when: whenText(x.due_at) }), failed ? "var(--bad)" : "var(--amber)"),
    el("div", "body", x.objective));
  if (x.error) b.append(el("p", "muted", x.error));
  const act = action => async () => {
    const [code, r] = await api("/api/later", { action, id: x.id });
    if (code !== 200) showErr(r);
    lastChange = performance.now(); await refresh(); poll();
  };
  const row = el("div", "acts-row");
  row.append(ghostBtn(uiText(failed ? "later_retry" : "later_now"), act("now"), `later:${x.id}:now`),
    ghostBtn(uiText(failed ? "later_remove" : "later_cancel"), act("cancel"), `later:${x.id}:cancel`));
  if (!failed) row.append(el("span", "muted", uiText("later_open_note")));
  b.append(row);
  return e;
}
const laterHere = () => (S?.later || []).filter(x => x.project === view.project && x.session === view.session);
function paintLaterList() {               // waiting messages of any chat, one click away
  const b = $("laterList"), list = S.later || [];
  b.hidden = !list.length;
  b.textContent = uiText(list.length === 1 ? "later_count_one" : "later_count_other", { count: list.length });
  b.onclick = e => { e.stopPropagation(); ctxMenu(b, list.map(x => ({ label: String(x.objective).slice(0, 48),
    hint: x.state === "failed" ? uiText("later_failed") : whenText(x.due_at), fn: () => openChat(x.project, x.session) }))); };
}

/* the pace of a plan, in words: only when it changes what to do */
function paceText(w) {
  const p = w.pace || {};
  if (p.out_at) return uiText("pace_out", { when: whenText(p.out_at) });
  return w.window === "semanal" && p.left_at_reset >= 25 ? uiText("pace_left", { pct: pct(p.left_at_reset) }) : "";
}
function paceAdvice() {
  let out = null, spare = null;
  for (const p of S ? commercial() : []) if (!p.access) for (const w of p.windows || []) {
    const reset = resetOf(w), pace = w.pace || {};
    if (!reset || p.name === "agy-claude") continue;
    if (pace.out_at && (!out || pace.out_at < out.at)) out = { p, w, at: pace.out_at, reset };
    if (w.window === "semanal" && pace.left_at_reset >= 40 && reset - Date.now() / 1000 < 3 * 86400
        && (!spare || pace.left_at_reset > spare.left)) spare = { p, left: pace.left_at_reset, reset };
  }
  const box = el("div", "advice");
  if (out) box.append(el("p", null, uiText("advice_out", { provider: nice(out.p.name), window: windowName(out.w).toLowerCase(), when: whenText(out.at), reset: whenText(out.reset) })));
  if (spare && spare.p !== out?.p) {
    const line = el("p", null, uiText("advice_spare", { provider: nice(spare.p.name), pct: pct(spare.left), reset: whenText(spare.reset) }));
    line.append(" ", ghostBtn(uiText("advice_use", { provider: nice(spare.p.name) }), () => { switchComposerProvider(spare.p.name); $("prompt").focus(); }, "advice:use"));
    box.append(line);
  }
  return box.childNodes.length ? box : null;
}
