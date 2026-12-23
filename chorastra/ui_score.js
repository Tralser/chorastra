"use strict";
/* =====================================================================================================
   The score: every model is a voice with its own line; every turn is a column of notes.
   Filled note = finished; open note = working; cross = failed. Several notes on one stem answered at once,
   and a beam joins the steps of a plan. It is drawn only when the data or the width changes.
   ===================================================================================================== */
const VOICE_OF = { claude: 1, codex: 2, agy: 3, "agy-claude": 4 }, LOCAL_VOICES = [5, 6, 7];
function voice(name) {                 // the color of whoever speaks, the same everywhere in the app
  if (VOICE_OF[name]) return `var(--v${VOICE_OF[name]})`;
  const local = (S?.providers || []).filter(p => !VOICE_OF[p.name]).map(p => p.name);
  return `var(--v${LOCAL_VOICES[Math.max(0, local.indexOf(name)) % LOCAL_VOICES.length]})`;
}
function crewOf(project) {
  const d = settingsCache[project];
  if (!d) return { cadena: [], ejecutores: [] };
  // What would work now: a model without a session or a plan gives way to the next, and the saved lists stay as they are.
  const { cadena, ejecutores } = d.orquestacion, can = n => !(S?.providers || []).find(p => p.name === n)?.access;
  return { cadena: [...cadena.filter(can), ...cadena.filter(n => !can(n))], ejecutores: ejecutores.some(can) ? ejecutores.filter(can) : ejecutores };
}
const voiced = (node, name) => { node.style.setProperty("--voice", voice(name)); return node; };
function voices() {                    // who is in this chat, from the top line down: orchestrator, executors, local models
  const crew = crewOf(view.project), prov = n => S.providers.find(p => p.name === n) || { name: n, commercial: !!VOICE_OF[n] };
  const pl = planOf(turns), stepOf = {};
  if (pl) for (const s of pl.steps) if (s.task) stepOf[s.task.id] = s.n;
  const by = {};
  for (const t of turns) for (const a of t.attempts) {
    const x = by[a.provider] || (by[a.provider] = { atts: [], plan: false });
    x.atts.push({ ...a, kind: t.kind, step: stepOf[t.id] });
    if (t.kind === "plan") x.plan = true;
  }
  const orch = crew.cadena[0], out = [];
  for (const n of new Set([orch, ...Object.keys(by), ...crew.ejecutores].filter(Boolean))) {
    const p = prov(n), x = by[n] || { atts: [], plan: false };
    if (!x.atts.length && !p.installed && !S.providers.some(q => q.name === n)) continue;
    const leads = n === orch || x.plan, last = x.atts[x.atts.length - 1];
    const state = !last ? "idle" : LIVE.includes(last.status) ? "on" : DONE.includes(last.status) ? "ok" : "bad";
    let sub;
    if (state === "on") sub = last.step ? uiText("voice_step_working", { step: last.step }) : last.kind === "plan" ? uiText("voice_planning") : uiText("working");
    else if (state === "ok") sub = last.kind === "plan" ? uiText("voice_planned") : last.step ? uiText("voice_step_done", { step: last.step })
      : last.kind === "agent" ? uiText("voice_worked_copy") : uiText(x.atts.length === 1 ? "answers_one" : "answers_other", { count: x.atts.length });
    else if (state === "bad") sub = QUOTA.includes(last.status) ? uiText("out_of_quota") : last.status === "cancelled" ? uiText("stopped") : uiText("failed_short");
    else {
      const waiting = pl && pl.steps.some(s => s.ejecutor === n && s.valido && s.state === "wait");
      sub = waiting ? uiText("waiting") : leads ? uiText("orchestrates") : uiText("free");
    }
    if (state === "idle" && isLow(remaining(p))) sub = uiText("low_quota");
    if (state !== "on" && p.access) sub = accessText(p);
    out.push({ name: n, rank: leads ? 0 : p.commercial ? 1 : 2, state, sub, p });
  }
  if (!out.some(x => x.rank === 2) && S.providers.some(p => !p.commercial && p.installed))
    out.push({ name: "local", rank: 2, state: "idle", sub: uiText("free"), rest: true });
  return out.sort((a, b) => a.rank - b.rank);
}
function scoreColumns(list) {          // one column per turn; a duel is one task played by several, so it is one column
  const line = new Map(list.map((v, i) => [v.name, i])), pl = planOf(turns), steps = new Set((pl?.steps || []).map(s => s.task?.id).filter(Boolean));
  const cols = [], duels = new Map();
  for (const t of turns) {
    const notes = t.attempts.filter(a => line.has(a.provider)).map(a => ({ voice: line.get(a.provider), name: a.provider,
      state: LIVE.includes(a.status) ? "on" : DONE.includes(a.status) ? "ok" : "bad" }));
    if (!notes.length) continue;
    const id = duelOf(t);
    if (id && duels.has(id)) { duels.get(id).notes.push(...notes); continue; }
    const col = { task: t, notes, step: steps.has(t.id) };
    if (id) duels.set(id, col);
    cols.push(col);
  }
  return cols;
}
const STAFF = { height: 176, top: 26, bottom: 150, bow: 20 };
const staffLine = (i, n) => n < 2 ? 2 : Math.round(i * (Math.max(5, n) - 1) / (n - 1));       // spread the voices over the lines
function staffShape(width, count) {    // the staff is a piece of sky: its lines bow like the path of a star
  const lines = Math.max(5, count), gap = (STAFF.bottom - STAFF.top - STAFF.bow) / (lines - 1);
  const small = width < 620, left = small ? 112 : 216;
  const y = (line, x) => STAFF.top + line * gap + STAFF.bow * ((x - width / 2) / (width / 2)) ** 2;
  return { lines, gap, left, small, first: left + (small ? 62 : 92), y };
}
const noteHead = (x, y, cls, color) => sv("ellipse", { class: "head " + cls, cx: x, cy: y, rx: 7.6, ry: 5.7, transform: `rotate(-20 ${x} ${y})`, style: `--voice:${color}` });
const press = fn => e => { if (e.type === "click" || e.key === "Enter" || e.key === " ") { e.preventDefault(); fn(); } };
let scoreWidth = 0, scoreNotes = [];   // the drawn columns, for listening: [{ el, lines }]
function renderScore() {
  const svg = $("sky"), box = $("score"), folded = store.get("orqFold", false);
  svg.textContent = ""; box.classList.toggle("folded", folded);
  $("fold").setAttribute("aria-pressed", String(folded));
  const foldLabel = uiText(folded ? "unfold_score" : "fold_score");
  $("fold").title = foldLabel; $("fold").setAttribute("aria-label", foldLabel);
  const list = voices(), working = list.filter(x => x.state === "on").map(x => nice(x.name));
  $("fsum").hidden = !folded;
  $("fsum").textContent = working.length ? uiText("working_summary", { providers: working.join(", ") }) : uiText("idle");
  box.classList.toggle("working", working.length > 0);   // continuous movement only while someone is working
  scoreWidth = Math.round(svg.getBoundingClientRect?.().width || 0);
  const W = Math.max(320, scoreWidth || 760), staff = staffShape(W, list.length), { y, left, first } = staff;
  svg.setAttribute("viewBox", `0 0 ${W} ${STAFF.height}`);
  for (let i = 0; i < staff.lines; i++) {                // a parabola through both ends is exactly one quadratic curve
    const x0 = left, x1 = W, slope = STAFF.bow * 8 * (x0 - W / 2) / (W * W);
    svg.append(sv("path", { class: "line", d: `M${x0} ${y(i, x0).toFixed(1)}Q${(x0 + x1) / 2} ${(y(i, x0) + slope * (x1 - x0) / 2).toFixed(1)} ${x1} ${y(i, x1).toFixed(1)}` }));
  }
  const lineOf = list.map((_, i) => staffLine(i, list.length));
  list.forEach((v, i) => svg.append(voiceLabel(v, y(lineOf[i], left), staff)));
  svg.append(clef(left + (staff.small ? 26 : 38), y((staff.lines - 1) / 2, left + 38), staff));
  const all = scoreColumns(list), room = W - first - 24, step = Math.min(76, Math.max(30, room / Math.max(1, all.length)));
  const cols = all.slice(-Math.max(1, Math.floor(room / step)));      // the latest that fit; the log keeps them all
  const place = cols.map((c, i) => ({ ...c, x: first + i * step,
    ys: c.notes.map(n => y(lineOf[n.voice], first + i * step)) }));
  const joined = beams(place);
  scoreNotes = place.map(c => { const g = columnEl(c, lineOf, place); svg.append(g); return { el: g, lines: c.notes.map(n => lineOf[n.voice]) }; });
  svg.append(...joined);
  if (!cols.length) svg.append(projectSky(W, first));
  $("listen").hidden = folded || !cols.length;
  const orch = crewOf(view.project).cadena[0], ob = $("orchBtn");
  ob.textContent = ""; ob.append(el("span", "k", uiText("orchestrator")), orch ? nice(orch) : uiText("none"), icon("i-down"));
  ob.title = uiText("change_orchestrator");
}
function voiceLabel(v, y, staff) {     // the name stands to the left of its line, as in a choir score
  const g = sv("g", { class: "voice " + v.state, tabindex: "0", role: "button", style: `--voice:${v.rest ? "var(--faint)" : voice(v.name)}` });
  const x = staff.left - 12, name = v.rest ? uiText("local_title") : nice(v.name);
  g.append(sv("rect", { class: "hit", x: 0, y: y - 12, width: staff.left - 4, height: 24, rx: 7 }));
  const text = sv("text", { class: "lbl", x, y: y + 5, "text-anchor": "end" }, name);
  if (!staff.small && v.sub) text.append(sv("tspan", { class: "sub", dx: 8 }, v.sub));
  g.append(text);
  const role = uiText(v.rest || v.rank === 2 ? "local_no_quota" : v.rank === 0 ? "orchestrates" : "executes"), rem = v.p ? remaining(v.p) : null;
  const label = [name, role, rem == null ? "" : uiText("quota_percent_inline", { remaining: Math.round(rem) }), v.sub].filter(Boolean).join(", ");
  g.setAttribute("aria-label", label); g.append(sv("title", null, label));
  g.onclick = g.onkeydown = press(() => v.rest ? openPanel("cuotas") : openThreads(v.name));
  return g;
}
function clef(x, y, staff) {           // Chorastra's own clef: its logo
  const core = sv("g", { class: "core", tabindex: "0", role: "button", "aria-label": uiText("chat_summary"),
    transform: `translate(${x} ${y.toFixed(1)}) scale(${staff.small ? .8 : 1.05})` });
  core.append(sv("circle", { class: "gap", r: 30 }), sv("circle", { class: "ring", r: 19.5 }), sv("circle", { class: "eye", r: 6.5 }),
    sv("circle", { class: "gap", cx: 16.6, cy: -16.6, r: 9.6 }), sv("circle", { class: "moonlet", cx: 16.6, cy: -16.6, r: 6.6 }),
    sv("title", null, uiText("chat_summary_details")));
  core.onclick = () => openThreads(null);                 // the clef is the whole chat
  core.onkeydown = press(() => openThreads(null));
  return core;
}
const stemTop = ys => Math.min(...ys) - 25;
function columnEl(c, lineOf) {
  const g = sv("g", { class: "col" }), t = c.task, top = c.beam ?? stemTop(c.ys);
  g.append(sv("rect", { class: "hit", x: c.x - 13, y: 2, width: 26, height: STAFF.height - 4, rx: 7 }));
  if (c.notes.some(n => n.state !== "bad")) g.append(sv("line", { class: "stem", x1: c.x + 6.9, x2: c.x + 6.9, y1: Math.max(...c.ys) - 2, y2: top }));
  c.notes.forEach((n, i) => {
    const y = +c.ys[i].toFixed(1);
    if (n.state === "bad") g.append(sv("path", { class: "head " + n.state, d: `M${c.x - 5} ${y - 5}l10 10m0-10l-10 10` }));
    else { if (n.state === "on") g.append(sv("circle", { class: "halo", cx: c.x, cy: y, r: 13, style: `--voice:${voice(n.name)}` }));
      g.append(noteHead(c.x, y, n.state, voice(n.name))); }
  });
  g.append(sv("title", null, `${c.notes.map(n => nice(n.name)).join(", ")}, ${hhmm(t.created_at)}\n${String(t.objective || "").slice(0, 120)}`));
  g.onclick = () => goToTurn(t.id);
  return g;
}
function beams(place) {                // consecutive steps of a plan are one phrase: their stems reach the same beam
  const out = [];
  for (let i = 0; i < place.length;) {
    let j = i; while (j + 1 < place.length && place[i].step && place[j + 1].step) j++;
    if (j > i) {
      const run = place.slice(i, j + 1), top = Math.max(4, stemTop(run.flatMap(c => c.ys)));
      for (const c of run) c.beam = top;
      out.push(sv("path", { class: "beam", d: `M${place[i].x + 6.2} ${top}H${place[j].x + 7.6}` }));
    }
    i = j + 1;
  }
  return out;
}
function goToTurn(id) {
  const n = [...$("log").querySelectorAll("[data-tid]")].find(x => x.dataset.tid === id);
  if (!n) return;
  n.scrollIntoView({ block: "start" }); n.classList.remove("found"); void n.offsetWidth; n.classList.add("found");
  setTimeout(() => n.classList.remove("found"), 1200);
}
function constellationEl(name, cls) {  // a project's own constellation, drawn from its name
  const { stars, links } = constellation(name), scale = cls ? .55 : 1, g = sv("g", { class: cls || "stars" });
  for (const [a, b] of links) g.append(sv("line", { x1: stars[a].x.toFixed(1), y1: stars[a].y.toFixed(1), x2: stars[b].x.toFixed(1), y2: stars[b].y.toFixed(1) }));
  for (const s of stars) g.append(sv("circle", { cx: s.x.toFixed(1), cy: s.y.toFixed(1), r: (s.r * scale).toFixed(2) }));
  return g;
}
function sigil(name, cls) {
  const s = sv("svg", { class: cls || "sigil", viewBox: "0 0 24 24", "aria-hidden": "true" });
  s.append(constellationEl(name)); return s;
}
function projectSky(W, first) {        // before the first note, the staff shows the project's constellation
  const g = constellationEl(view.project, "stars-far"), size = 5.4;
  g.setAttribute("transform", `translate(${((first + W) / 2 - 12 * size).toFixed(1)} ${(STAFF.height / 2 - 12 * size + 2).toFixed(1)}) scale(${size})`);
  return g;
}
new ResizeObserver(() => { const w = Math.round($("sky").getBoundingClientRect().width);
  if (S && view?.kind === "chat" && w && w !== scoreWidth) renderScore(); }).observe($("sky"));

/* ---------- listening: the chat's own melody, only when asked for ---------- */
const TONES = [659.26, 587.33, 493.88, 440, 392, 329.63, 293.66, 246.94];     // a pentatonic scale from the top line down: any chord sounds well
let audio = null, listening = null;
function sing(line, at = 0) {          // a soft voice: one tone and its octave, with a gentle start and a long end
  audio = audio || new AudioContext();
  const start = audio.currentTime + at, out = audio.createGain();
  out.gain.setValueAtTime(0, start); out.gain.linearRampToValueAtTime(.09, start + .03); out.gain.exponentialRampToValueAtTime(.0004, start + 1.1);
  out.connect(audio.destination);
  for (const [times, type] of [[1, "triangle"], [2, "sine"]]) {
    const o = audio.createOscillator(); o.type = type; o.frequency.value = TONES[line % TONES.length] * times;
    o.connect(out); o.start(start); o.stop(start + 1.2);
  }
}
function stopListening() {
  clearTimeout(listening); listening = null;
  document.querySelectorAll("#sky .sung").forEach(n => n.classList.remove("sung"));
  $("listen").setAttribute("aria-pressed", "false"); $("listenText").textContent = uiText("listen");
}
function listen() {
  if (listening) { stopListening(); return; }
  const key = turnsKey;
  $("listen").setAttribute("aria-pressed", "true"); $("listenText").textContent = uiText("listen_stop");
  const play = i => {
    document.querySelectorAll("#sky .sung").forEach(n => n.classList.remove("sung"));
    const c = scoreNotes[i];
    if (!c || turnsKey !== key || view.kind !== "chat") { stopListening(); return; }
    c.el.classList.add("sung"); c.lines.forEach((line, n) => sing(line, n * .05));
    listening = setTimeout(() => play(i + 1), 330);
  };
  play(0);
}
$("listen").onclick = listen;
let singOn = store.get("orqSing", false);        // optional: whoever finishes sings its note
function singDone(attempts) {
  const list = view?.kind === "chat" ? voices() : [];
  attempts.forEach((a, i) => { const at = list.findIndex(v => v.name === a.provider); sing(at < 0 ? 2 : staffLine(at, list.length), i * .12); });
}
$("orchBtn").onclick = e => { e.stopPropagation(); orchMenu($("orchBtn"), view.project); };
function orchMenu(anchor, p) {             // who orchestrates, in one click; the rest of the chain stays as backup
  const s = settingsCache[p];
  if (!s) { say(uiText("reading_project_settings")); ensureSettings(p, true); return; }
  const cur = s.orquestacion.cadena[0], items = [];
  const info = n => S.providers.find(q => q.name === n) || {};
  const order = [...s.proveedores].sort((a, b) => (b === cur) - (a === cur) || !!info(b).commercial - !!info(a).commercial
    || (remaining(info(b)) ?? -1) - (remaining(info(a)) ?? -1) || nice(a).localeCompare(nice(b)));
  for (const n of order) {
    const pr = info(n), r = remaining(pr);
    if (pr.installed === false && pr.commercial) continue;
    items.push({ label: (n === cur ? "◆ " : "") + nice(n), hint: pr.access ? accessText(pr) : n === cur ? uiText("orchestrating_now") : pr.commercial ? (r != null ? uiText("quota_percent_inline", { remaining: Math.round(r) }) : uiText("paid")) : uiText("local_no_quota"),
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
$("fold").onclick = () => { store.set("orqFold", !store.get("orqFold", false)); renderScore(); };
