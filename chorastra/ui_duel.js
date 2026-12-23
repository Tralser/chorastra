"use strict";
/* Duel: two or three agents do the same task in their own copies, and one card compares the results. */
const DUEL_MAX = 3;
let duelWanted = false;
const duelOn = () => mode === "agente" && (duelWanted || picked.length > 1);
const duelOf = t => (t.orq || {}).duel || null;
const duelCache = {};

function duelCandidates() {              // agents that can work now, highest quota first
  return installed().filter(p => AGENTS.includes(p.name) && !p.access && !modelBlock(p.name))
    .sort((a, b) => (remaining(b) ?? 50) - (remaining(a) ?? 50)).map(p => p.name);
}
function setDuel(on) {
  duelWanted = on;
  const pick = on ? [...new Set([...picked, ...duelCandidates()])].slice(0, 2) : picked.slice(0, 1);
  if (on || pick.length) chooseModels({ ...emptyModelChoice(), providers: pick });
  else paintModels();
  paintHint();
}
function duelSeg() {
  const row = el("div", "mrow"), s = el("div", "seg");
  row.append(el("span", null, uiText("duel_seg")));
  for (const [on, key] of [[false, "duel_one"], [true, "duel_several"]]) {
    const b = el("button", null, uiText(key)); b.type = "button"; b.dataset.k = `duel:${on}`;
    b.setAttribute("aria-pressed", String(duelOn() === on));
    b.onclick = () => setDuel(on);
    s.append(b);
  }
  row.append(s);
  return row;
}

async function loadDuel(id, key) {
  const old = duelCache[id];
  if (old && old.key === key) return;
  duelCache[id] = { key, data: old && old.data };
  const [code, data] = await api(`/api/duel?id=${encodeURIComponent(id)}&project=${encodeURIComponent(view.project)}`);
  if (duelCache[id].key !== key) return;
  duelCache[id].data = code === 200 ? data : null;
  if (view.kind === "chat") renderLog(false);
}
function duelResult(row, box) {          // the facts that decide, one per line
  const line = (label, value, cls) => {
    const d = el("div", "dfact"), v = el("b", null, value);
    if (cls) v.classList.add(cls);
    d.append(el("span", null, label), v); box.append(d);
  };
  line(uiText("duel_fact_tests"), row.tests == null ? uiText("duel_untested") : uiText(row.tests ? "verify_badge_ok" : "verify_badge_fail"),
    row.tests == null ? "" : row.tests ? "ok" : "bad");
  line(uiText("duel_fact_files"), String(row.files));
  line(uiText("duel_fact_lines"), `+${row.plus} −${row.minus}`);
  if (row.tokens) line(uiText("duel_fact_tokens"), kfmt(row.tokens));
  if (row.duration_s) line(uiText("duel_fact_time"), dur(row.duration_s));
}
function duelCard(t, row, suggested, decided) {
  const a = t.attempts.at(-1) || {}, o = t.orq || {}, run = LIVE.includes(t.status), ok = a.status === "succeeded";
  const mine = o.verdict === "aceptada";
  const c = el("article", "card " + (run ? "on" : ok ? "ok" : "bad") + (mine || (suggested && !decided) ? " chosen" : ""));
  const h = el("header"), body = el("div", "cb"), f = el("footer");
  h.append(el("span", "nm", nice(a.provider)));
  if (!run) h.append(el("span", "st", mine ? uiText("duel_winner") : suggested ? uiText("duel_suggested") : ""));
  if (run) body.append(progressBar({ provider: nice(a.provider), aid: a.id || t.id, tid: t.id, start: startOf(a) || t.created_at,
    status: a.status || t.status, kind: "agent", compact: true, activity: liveAgentEvent[t.id] || "" }));
  else if (!ok) body.append(failEl(a, t.status));
  else if (row) duelResult(row, body);
  if (!run && ok && row?.files) {
    f.append(ghostBtn(uiText("review_changes"), () => openComparison(t.id), `${t.id}:cambios`));
    if (o.applied) f.append(el("span", "pick", uiText("duel_applied")));
    else if (!decided) f.append(ghostBtn(uiText("duel_choose"), async () => { await verdict(t.id, "accepted"); openComparison(t.id); }, `${t.id}:choose`));
  } else if (!run && ok && row) body.append(el("p", "muted", uiText("duel_no_changes")));
  c.append(h, body);
  if (f.childNodes.length) c.append(f);
  return c;
}
function duelEls(group) {
  const first = group[0], live = group.some(t => LIVE.includes(t.status));
  const [you, yb] = entry(first.created_at, "you"), by = byLine(uiText("you"));
  by.append(el("span", "tag", uiText("tag_duel")));
  yb.append(by, el("div", "body", agentHead(first.objective)));
  you.dataset.tid = first.id;
  const id = duelOf(first), [e, b] = entry(first.created_at, "consilio");
  e.dataset.aid = group.map(t => t.id).join(",");
  const names = group.map(t => nice(t.attempts.at(-1)?.provider)).join(uiText("duel_versus"));
  b.append(byLine(live ? uiText("duel_running", { names }) : uiText("duel_of", { names }), live ? "var(--live)" : "var(--brass)",
    live ? null : costSpan(group.flatMap(t => t.attempts))));
  const key = JSON.stringify(group.map(t => [t.id, t.status, t.orq?.verdict, !!t.orq?.applied, !!t.orq?.discarded, t.orq?.pruebas?.copia?.rc]));
  if (!live) loadDuel(id, key);
  const data = duelCache[id]?.data, decided = group.some(t => t.orq?.verdict === "aceptada");
  const grid = el("div", "cards");
  for (const t of group) grid.append(duelCard(t, data?.rows.find(r => r.task === t.id), !live && data?.suggested === t.id, decided));
  b.append(grid);
  if (!live && data) {
    if (!data.tested) {
      const note = el("p", "chelp", uiText("duel_no_tests"));
      note.append(" ", ghostBtn(uiText("duel_set_tests"), () => openSettings(view.project), `${id}:tests`));
      b.append(note);
    } else if (!data.suggested) b.append(el("p", "chelp", uiText("duel_none_pass")));
    const wins = Object.entries(data.record || {});
    if (wins.length) b.append(el("p", "cost-line", uiText("duel_record", { list: wins.map(([n, w]) => `${nice(n)} ${w}`).join(", ") })));
  }
  return [you, e];
}
