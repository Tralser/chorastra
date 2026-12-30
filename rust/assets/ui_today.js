"use strict";
/* Today: every project as a constellation of the same sky, what waits for you, and who sang in the last two weeks. */
const openToday = () => go({ kind: "today", project: view?.project || "general" });
$("todayBtn").onclick = openToday;
function paintToday() {
  const n = S.waiting || 0, b = $("todayBtn");
  if (view.kind === "today") b.setAttribute("aria-current", "page"); else b.removeAttribute("aria-current");
  $("todayCount").hidden = !n; $("todayCount").textContent = String(n);
  b.setAttribute("aria-label", n ? `${uiText("today")}, ${waitingText(n)}` : uiText("today"));
}
const waitingText = n => n ? uiText(n === 1 ? "today_count_one" : "today_count_other", { count: n }) : uiText("today_none");

const SKY_MAX = 12;
function nightSky(W) {                    // the brighter a project, the more recent its last chat
  const known = projects().map(p => ({ p, last: chatsOf(p)[0]?.last || 0 })).sort((a, b) => b.last - a.last), list = known.slice(0, W < 620 ? 4 : SKY_MAX);
  const rows = Math.ceil(list.length / Math.max(1, Math.floor(W / 164))) || 1, cols = Math.ceil(list.length / rows) || 1, cell = W / cols, H = 34 + rows * 166;
  const svg = sv("svg", { class: "night", viewBox: `0 0 ${W} ${H}`, role: "group", "aria-label": uiText("today_sky") });
  const random = seeded("chorastra");
  for (let i = 0; i < Math.round(W * H / 3600); i++) svg.append(sv("circle", { class: "dust", cx: (random() * W).toFixed(1), cy: (random() * H).toFixed(1), r: (.4 + random() * .7).toFixed(2) }));
  list.forEach(({ p, last }, i) => {
    const age = Date.now() / 1000 - last, glow = age < 86400 ? 1 : age < 7 * 86400 ? .8 : age < 30 * 86400 ? .6 : .42;
    const x = (i % cols + .5) * cell, y = 20 + Math.floor(i / cols) * 166 + (seeded(p)() - .5) * 22, on = chatsOf(p).some(s => liveSession(p, s.session));
    const g = sv("g", { class: "place" + (on ? " on" : ""), tabindex: "0", role: "button" }), note = on ? uiText("model_working_now") : last ? ago(last) : uiText("project_no_chats");
    g.append(sv("rect", { class: "hit", x: x - 78, y: y - 4, width: 156, height: 156, rx: 16 }));
    const stars = constellationEl(p); stars.setAttribute("transform", `translate(${(x - 46).toFixed(1)} ${(y + 4).toFixed(1)}) scale(3.85)`); stars.setAttribute("opacity", glow);
    const name = p.length > 18 ? p.slice(0, 17) + "…" : p;
    g.append(stars, sv("text", { class: "nm", x, y: y + 120, "text-anchor": "middle" }, name), sv("text", { class: "ag", x, y: y + 139, "text-anchor": "middle" }, note));
    g.setAttribute("aria-label", `${p}, ${note}`); g.append(sv("title", null, `${p}, ${note}`));
    g.onclick = g.onkeydown = press(() => openHome(p));
    svg.append(g);
  });
  return svg;
}

const TODO = {                            // what each thing is, how it is drawn, and its button
  plan: ["plan", "today_see_plan"], changes: ["agente", "review_changes"], duel: ["duel", "today_choose"],
  failed: ["failed", "today_see"], unsent: ["failed", "today_see"], memory: ["chat", "today_see"],
};
function todoFigure(kind) {
  if (kind !== "failed") return figure(kind);
  const s = sv("svg", { class: "figure", viewBox: "0 0 68 52", "aria-hidden": "true" });
  for (let i = 0; i < 5; i++) s.append(sv("path", { class: "line", d: `M0 ${14 + i * 7}Q34 ${10 + i * 7} 68 ${14 + i * 7}` }));
  s.append(sv("path", { class: "cross", d: "M28 20l12 12m0-12l-12 12" }));
  return s;
}
function todoDetail(x) {
  if (x.kind === "plan") return uiText(x.steps === 1 ? "today_plan_one" : "today_plan_other", { count: x.steps });
  if (x.kind === "changes") return uiText(x.tests == null ? "today_changes" : x.tests ? "today_changes_pass" : "today_changes_fail");
  if (x.kind === "failed") return uiText(QUOTA.includes(x.status) ? "today_failed_quota" : x.status === "interrupted" ? "today_failed_cut" : "today_failed", { provider: x.provider ? nice(x.provider) : "" });
  if (x.kind === "memory") return uiText(x.count === 1 ? "today_memory_one" : "today_memory_other", { count: x.count });
  return uiText(`today_${x.kind}`);
}
async function notNow(tasks) {
  const [code, r] = await api("/api/today", { dismiss: tasks });
  if (code !== 200) { showErr(r); return; }
  $("v-page").dataset.k = ""; await refresh();
}
function todoRow(x) {
  const li = el("li"), text = el("div"), acts = el("div", "acts-row"), [shape, label] = TODO[x.kind], k = `todo:${x.kind}:${x.task || x.later}`;
  text.append(el("b", null, x.text), el("span", "su", `${todoDetail(x)} ${x.project}, ${ago(x.at)}.`));
  text.firstChild.title = x.text;
  const open = () => x.kind === "changes" ? openTurn(x.project, x.session, x.task).then(() => openComparison(x.task))
    : openTurn(x.project, x.session, x.task || `later-${x.later}`);
  acts.append(mainBtn(uiText(label), open, "", k));
  if (x.task) acts.append(ghostBtn(uiText("today_not_now"), () => notNow([x.task]), `${k}:no`));
  li.append(todoFigure(shape), text, acts);
  return li;
}

function fortnight(days, W) {             // the same language as a chat: one line per model, one column per day
  const order = Object.keys(VOICE_OF), sums = {};
  for (const d of days) for (const [n, c] of Object.entries(d.voices)) sums[n] = (sums[n] || 0) + c;
  const names = Object.keys(sums).sort((a, b) => ((order.indexOf(a) + 1) || 9) - ((order.indexOf(b) + 1) || 9) || sums[b] - sums[a]).slice(0, 7);
  if (!names.length) return null;
  const lines = Math.max(5, names.length), gap = 21, top = 34, small = W < 620, left = small ? 78 : 118, H = top + (lines - 1) * gap + 44, bow = 10;
  const y = (line, x) => top + line * gap + bow * ((x - W / 2) / (W / 2)) ** 2, lineOf = i => names.length < 2 ? 2 : Math.round(i * (lines - 1) / (names.length - 1));
  const svg = sv("svg", { class: "weeks", viewBox: `0 0 ${W} ${H}`, role: "img", "aria-label": names.map(n => `${nice(n)}: ${uiText(sums[n] === 1 ? "answers_one" : "answers_other", { count: sums[n] })}`).join(", ") });
  for (let i = 0; i < lines; i++) {
    const slope = bow * 8 * (left - W / 2) / (W * W);
    svg.append(sv("path", { class: "line", d: `M${left} ${y(i, left).toFixed(1)}Q${(left + W) / 2} ${(y(i, left) + slope * (W - left) / 2).toFixed(1)} ${W} ${y(i, W).toFixed(1)}` }));
  }
  names.forEach((n, i) => svg.append(sv("text", { class: "lbl", x: left - 12, y: y(lineOf(i), left) + 5, "text-anchor": "end", style: `--voice:${voice(n)}` }, nice(n))));
  const step = (W - left - 46) / (days.length - 1);
  days.forEach((d, i) => {
    const x = left + 16 + i * step, day = new Date(d.day + "T12:00:00"), g = sv("g"), sung = names.map((n, j) => ({ n, c: d.voices[n], y: y(lineOf(j), x) })).filter(v => v.c);
    if (sung.length) g.append(sv("line", { class: "stem", x1: x + 6.9, x2: x + 6.9, y1: Math.max(...sung.map(v => v.y)) - 2, y2: stemTop(sung.map(v => v.y)) }));
    for (const v of sung) g.append(noteHead(x, +v.y.toFixed(1), "ok", voice(v.n)));
    const now = i === days.length - 1;
    if (now || !small || i < days.length - 2) g.append(sv("text", { class: "dy" + (now ? " now" : ""), x, y: H - 6, "text-anchor": "middle" }, now ? uiText("today").toLowerCase()
      : day.toLocaleDateString(globalThis.chorastraLocale.language, small ? { day: "numeric" } : { weekday: "short", day: "numeric" })));
    const all = sung.map(v => `${nice(v.n)}: ${uiText(v.c === 1 ? "answers_one" : "answers_other", { count: v.c })}`).join("\n");
    if (all) g.append(sv("title", null, all));
    svg.append(g);
  });
  return svg;
}

function todayEl(d) {
  const wrap = el("div", "home one day"), sec = el("section"), W = Math.max(320, Math.min(1004, ($("v-page").clientWidth || 1060) - 56));
  sec.append(nightSky(W));
  const total = d.waiting.length + d.more, lead = el("h2", "lead", waitingText(total)), all = d.waiting.filter(x => x.task).map(x => x.task);
  if (all.length > 2) lead.append(ghostBtn(uiText("today_clear"), () => notNow([...new Set(all)]), "todo:clear"));
  sec.append(lead);
  if (total) {
    const ul = el("ul", "todo"); ul.append(...d.waiting.map(todoRow)); sec.append(ul);
    if (d.more) sec.append(el("p", "muted", uiText("today_more", { count: d.more })));
  } else sec.append(el("p", "desc", uiText("today_none_desc")));
  const chats = (title, rows, line, key) => {
    if (!rows.length) return;
    sec.append(el("h2", null, title));
    const ul = el("ul", "clist");
    rows.forEach((x, i) => {
      const li = el("li"); li.tabIndex = 0; li.setAttribute("role", "button"); li.dataset.k = `${key}:${i}`;
      const [name, sub, when] = line(x), open = () => openTurn(x.project, x.session, x.task || `later-${x.id}`);
      li.append(el("span", "ti", name), el("span", "su", sub), el("span", "wh", when));
      li.onclick = open; li.onkeydown = press(open); ul.append(li);
    });
    sec.append(ul);
  };
  chats(uiText("today_working"), d.working, x => [x.text, uiText("today_by", { provider: nice(x.provider), project: x.project }), x.started_at ? dur(secs(x.started_at)) : uiText("waiting")], "now");
  chats(uiText("today_later"), d.later, x => [autoTitle(x.objective), x.project, whenText(x.due_at)], "then");
  const weeks = fortnight(d.days, W);
  if (weeks) sec.append(el("h2", null, uiText("today_weeks")), weeks);
  wrap.append(sec);
  return wrap;
}

/* safety copies, in Settings */
const sizeText = n => n >= 1048576 ? `${(n / 1048576).toLocaleString(globalThis.chorastraLocale.language, { maximumFractionDigits: 1 })} MB` : `${Math.max(1, Math.round(n / 1024))} KB`;
const momentText = t => new Date(t * 1000).toLocaleString(globalThis.chorastraLocale.language, { weekday: "long", day: "numeric", month: "long", hour: "2-digit", minute: "2-digit" });
function safetyCopies() {
  const box = el("div"), list = el("ul", "copies"), msg = el("p", "note"), head = el("h2", null, uiText("backup_title"));
  const tell = (text, bad) => { msg.className = "note " + (bad ? "err" : "ok"); msg.textContent = text; };
  const row = c => {
    const li = el("li"), sure = el("div", "sure");
    li.append(el("span", null, momentText(c.made_at)), el("small", null, sizeText(c.bytes) + (c.before_restore ? `, ${uiText("backup_before_restore")}` : "")));
    li.append(ghostBtn(uiText("restore"), () => {
      for (const other of list.querySelectorAll(".sure")) other.remove();
      sure.replaceChildren(el("p", "desc", uiText("backup_restore_preview")));
      const acts = el("div", "acts-row");
      acts.append(mainBtn(uiText("backup_restore_yes"), async () => {
        const [code, r] = await api("/api/backup", { action: "restore", name: c.name, confirm: true });
        if (code !== 200) { tell(r.error || uiText("error_generic"), true); return; }
        location.reload();                // another past: everything is read again
      }, "go", `copy:${c.name}:yes`), ghostBtn(uiText("cancel"), () => sure.remove(), `copy:${c.name}:no`));
      sure.append(acts); li.append(sure);
    }, `copy:${c.name}`));
    return li;
  };
  const load = async () => {
    const [code, copies] = await api("/api/backup");
    if (code !== 200) { tell(copies.error || uiText("error_generic"), true); return; }
    list.replaceChildren(...copies.map(row)); list.hidden = !copies.length;
    if (!copies.length) { msg.className = "note"; msg.textContent = uiText("backup_none"); }
  };
  head.append(ghostBtn(uiText("backup_now"), async () => {
    const [code, r] = await api("/api/backup", { action: "now" });
    if (code !== 200) { tell(r.error || uiText("error_generic"), true); return; }
    await load(); tell(uiText("backup_done"));
  }, "copy:now"));
  box.append(head, el("p", "desc", uiText("backup_desc")), list, msg);
  load().catch(() => tell(uiText("connection_failed"), true));
  return box;
}
