"use strict";
/* =====================================================================================================
   The chat log: a column of times; plans shown as a track of steps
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
  if (cells > 250000) return null;                // keep the original blocks when the comparison is large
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
/* Known failures in plain words; the provider's raw text stays folded as technical detail. */
const FAIL_HELP = {
  denied_tool: "fail_denied_tool",
  empty_output: "fail_empty_output",
  rate_limited: "fail_rate_limited",
  auth: "fail_auth",
  no_plan: "fail_no_plan",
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
const MEMORIA_LINE_RE = /^\s*(?:[-*•]\s+)?(?:\*{1,2}|_{1,2})?MEMORIA\s*\([^\r\n]*$/;
function stripMemoryLines(text) {
  let inFence = false;
  return String(text || "").split(/\r?\n/).filter(line => {
    if (/^\s*(`{3,}|~{3,})/.test(line)) { inFence = !inFence; return true; }
    if (inFence) return true;
    return !MEMORIA_LINE_RE.test(line);
  }).join("\n").replace(/\n{3,}/g, "\n\n").trim();
}
function answerEl(text, live, key) {
  const cleanText = stripMemoryLines(text);
  const d = window.Md ? Md.render(cleanText, {}) : el("div", "md", cleanText);
  const proposals = key && !live && ANSWER_CHANGE.test(cleanText) ? answerProposals(d, key) : null;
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
    const file = block.dataset?.file;
    label.append(diff ? `${file || uiText("diff_label")} ` : uiText(lines.length === 1 ? "code_lines_one" : "code_lines_other", { count: lines.length }));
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
function orqTitle(t) {                // what Chorastra decided: shown in the cost tooltip, not in the text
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
const agentHead = s => String(s || "").split(/\n\n(?:Approved plan|Plan aprobado):/)[0];

/* every way of working is a figure of music: one voice, a chord, an answer, a rising phrase, a repeat, two in canon */
const FIGURES = { chat: [[34, 2, 1]], council: [[34, 0, 1], [34, 2, 3], [34, 4, 2]], audit: [[22, 3, 1], [46, 1, 2]],
  plan: [[13, 4, 1], [27, 3, 2], [41, 2, 3], [55, 1, 1]], agente: [[24, 2, 5, "on"], [44, 2, 5]], duel: [[25, 1, 1], [43, 3, 3]] };
function figure(mode) {
  const s = sv("svg", { class: "figure", viewBox: "0 0 68 52", "aria-hidden": "true" }), at = line => 12 + line * 7, notes = FIGURES[mode];
  for (let i = 0; i < 5; i++) s.append(sv("path", { class: "line", d: `M0 ${at(i) + 2}Q34 ${at(i) - 2} 68 ${at(i) + 2}` }));
  if (mode === "audit") s.append(sv("path", { class: "slur", d: `M22 ${at(3) + 9}Q38 ${at(3) + 13} 46 ${at(1) + 9}` }));
  if (mode === "agente") s.append(sv("path", { class: "beam", d: "M62 11V41M58 11V41" }), sv("circle", { class: "dot", cx: 53, cy: 22.5, r: 1.6 }), sv("circle", { class: "dot", cx: 53, cy: 29.5, r: 1.6 }));
  if (mode === "plan") s.append(sv("path", { class: "beam", d: `M18 ${at(4) - 18}L60 ${at(1) - 18}` }));
  const tops = mode === "council" ? [at(0) - 14] : null;
  notes.forEach(([x, line, v, cls], i) => {
    const down = mode === "duel" && i === 0, y = at(line);
    s.append(sv("line", { class: "stem", x1: down ? x - 4.8 : x + 4.8, x2: down ? x - 4.8 : x + 4.8, y1: y, y2: tops ? tops[0] : down ? y + 19 : y - 18 }));
    s.append(sv("ellipse", { class: `head ${cls || "ok"}`, cx: x, cy: y, rx: 5.6, ry: 4.2, transform: `rotate(-20 ${x} ${y})`, style: `--voice:var(--v${v})` }));
  });
  return s;
}

/* an empty chat offers what can be done, so the first message is a pick and not a blank page */
function starters() {
  const box = el("div", "starters");
  const advice = paceAdvice();
  if (advice) box.append(advice);
  box.append(el("h2", null, uiText("starter_title")));
  const grid = el("div", "sgrid");
  for (const m of ["chat", "council", "audit", "plan", "agente", "duel"]) {
    const b = el("button", "scard"); b.type = "button"; b.dataset.k = "start:" + m;
    const text = el("span"); text.append(el("b", null, uiText(`starter_${m}`)), uiText(`starter_${m}_desc`));
    b.append(figure(m), text);
    b.onclick = () => { setMode(m === "duel" ? "agente" : m); if (m === "duel" || duelOn()) setDuel(m === "duel"); const t = $("prompt"); if (!t.value.trim()) t.value = uiText(`starter_${m}_text`); t.focus(); t.setSelectionRange(t.value.length, t.value.length); paintHint(); };
    grid.append(b);
  }
  box.append(grid);
  return box;
}

let seen = new Set(), seenKey = null;
function renderLog(scroll) {
  const box = $("scroll"), log = $("log");
  const keep = box.scrollHeight - box.scrollTop - box.clientHeight < 80;
  const nodes = [];
  const pl = planOf(turns), stepTask = {};
  if (pl) for (const s of pl.steps) if (s.task) stepTask[s.task.id] = { ...s, total: pl.steps.length };
  turns.forEach((t, i) => {
    const duel = duelOf(t);
    if (!duel) nodes.push(...turnEls(t, i + 1, stepTask[t.id], pl));
    else if (turns.find(x => duelOf(x) === duel) === t) nodes.push(...duelEls(turns.filter(x => duelOf(x) === duel)));
  });
  nodes.push(...laterHere().map(laterCard));
  const keys = n => [n.dataset.tid, n.dataset.aid].filter(Boolean);
  if (seenKey !== turnsKey) { seenKey = turnsKey; seen = new Set(nodes.flatMap(keys)); }   // nothing animates in when a chat opens
  for (const n of nodes) if (keys(n).some(k => !seen.has(k))) n.classList.add("fresh");
  for (const n of nodes) keys(n).forEach(k => seen.add(k));
  if (!nodes.length) nodes.push(starters());
  keepFocus(log, () => { log.textContent = ""; log.append(...nodes); });
  if (!turns.length && !laterHere().length) box.scrollTop = 0;
  else if (scroll || keep) box.scrollTop = box.scrollHeight;
  if (!streamTimer && document.querySelector("[data-stream], [data-agent-stream]")) streamTick();
}
function turnEls(t, n, step, pl) {
  const out = [], o = t.orq || {}, live = LIVE.includes(t.status);
  if (!step && !o.automatic_audit) { // the user did not write a plan's steps: only their result is shown
    const [e, b] = entry(t.created_at, "you");
    const by = byLine(uiText("you"));
    if (t.kind === "plan") by.append(el("span", "tag", uiText("tag_plan_request")));
    if (t.kind === "agent") by.append(el("span", "tag", changesCache[t.id] && changesCache[t.id].folder ? uiText("tag_to_agent_in", { folder: baseName(changesCache[t.id].folder) }) : uiText("tag_to_agent")));
    if (t.from_session) by.append(el("span", "tag", uiText("tag_from_session", { session: t.from_session })));
    if (t.objective) by.append(wheel(`template:${t.id}`, uiText("turn_options"), () => [{
      label: uiText("template_from_message"),
      fn: () => editTemplate(view.project, null, note => say(note), t.objective),
    }]));
    b.append(by, el("div", "body", t.kind === "agent" ? agentHead(t.objective) : t.objective));
    out.push(e);
  }
  const consilio = t.kind !== "plan" && t.kind !== "agent" && t.attempts.length > 1 && !step;
  if (t.kind === "plan") out.push(planEntry(t, pl && pl.task.id === t.id ? pl : null));
  else if (t.kind === "agent") out.push(agentEntry(t));
  else if (consilio) out.push(consilioEntry(t));      // several at once, as cards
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
  if (out.length) out[0].dataset.tid = t.id;          // "Go to turn" from the threads
  return out;
}
function parseAuditVerdict(text) {
  const head = String(text || "").slice(0, 600);
  const m = head.match(/^\s*(?:\*\*\s*)?(?:verdict|veredicto)\s*:\s*(?:\*\*\s*)?([A-Za-zÀ-ÿ _-]+?)(?:\s*\*\*)?\s*$/im);
  if (!m) return null;
  const val = m[1].trim().toLowerCase().replace(/\s+/g, " ");
  if (/^(pass|passed|acceptable|ok|aceptable|aprobado)$/.test(val)) return "pass";
  if (/^(issues?|needs changes|changes needed|fail|failed|necesita cambios|con hallazgos|hallazgos)$/.test(val)) return "issues";
  return null;
}
function stripAuditVerdictLine(text) {
  return String(text || "").replace(/^\s*(?:\*\*\s*)?(?:verdict|veredicto)\s*:\s*(?:\*\*\s*)?[A-Za-zÀ-ÿ _-]+?(?:\s*\*\*)?\s*(?:\r?\n|$)/i, "").trim();
}
function compactFailureExcerpt(rawOut, maxChars = 1200) {
  const lines = String(rawOut || "").split(/\r?\n/);
  const hitRe = /(?:FAIL:|ERROR:|FAILED|Traceback \(most recent call last\):|AssertionError|SyntaxError|TypeError|NameError|ImportError|ModuleNotFoundError|RuntimeError|ValueError|KeyError|AttributeError|Exception:|error\[|error TS|--- FAIL:|::test_|\s+File ")/;
  const picked = [];
  const seen = new Set();
  let inTrace = false;
  for (let i = 0; i < lines.length; i++) {
    const ln = lines[i];
    if (/Traceback \(most recent call last\):/.test(ln)) inTrace = true;
    if (inTrace || hitRe.test(ln)) {
      for (let j = Math.max(0, i - 1); j < Math.min(lines.length, i + 2); j++) {
        if (!seen.has(j)) { seen.add(j); picked.push(lines[j]); }
      }
      if (inTrace && ln.trim() && !/^[ \t]|^Traceback/.test(ln) && /(Error|Exception)/.test(ln)) inTrace = false;
    }
  }
  const text = (picked.length ? picked : lines.slice(-25)).join("\n").trim();
  return text.length > maxChars ? text.slice(-maxChars) : text;
}
let pendingRepairCopy = null;
function prefillAuditFixes(parentTask, auditText) {
  const findings = stripAuditVerdictLine(auditText).slice(0, 2400);
  if (!findings) return;
  const solverAtt = parentTask && (parentTask.attempts || []).find(a => a.status === "succeeded");
  const solverProv = solverAtt ? solverAtt.provider : "";
  setMode("chat");
  if (solverProv && installed().some(p => p.name === solverProv && (opts.data !== "work" || !p.commercial))) {
    chooseModels({ ...modelChoice, providers: [solverProv], model: solverAtt.model || "", auditor: "", auditor_model: "" });
  }
  const ta = $("prompt");
  ta.value = uiText("audit_fixes_prompt", { findings });
  autoGrow(); paintHint(); ta.focus();
  say(uiText("audit_fixes_ready_hint"));
}
function prefillAgentRepair(t, verify) {
  const o = t.orq || {}, c = changesCache[t.id];
  const a = (t.attempts || [])[t.attempts.length - 1] || {};
  const excerpt = compactFailureExcerpt(verify?.salida || "", 1200);
  setMode("agente");
  if (c?.folder) chooseFolder(c.folder);
  pendingRepairCopy = !o.discarded && !o.applied ? t.id : null;
  if (o.scope && (Array.isArray(o.scope.allow) || Array.isArray(o.scope.deny))) {
    agentScope = { allow: (o.scope.allow || []).slice(), deny: (o.scope.deny || []).slice() };
  }
  if (a.provider && installed().some(p => p.name === a.provider && (opts.data !== "work" || !p.commercial))) {
    chooseModels({ ...modelChoice, providers: [a.provider], model: a.model || "", auditor: "", auditor_model: "" });
  }
  const ta = $("prompt");
  ta.value = uiText("agent_repair_prompt", {
    task: agentHead(t.objective),
    rc: verify?.rc ?? -1,
    output: excerpt || uiText("agent_repair_no_output"),
  });
  autoGrow(); paintHint(); ta.focus();
  say(uiText(pendingRepairCopy ? "agent_repair_same_copy_hint" : "agent_repair_ready_hint"));
}
function continueProviderMenu(anchor, t, failedAtt) {
  const dataClass = (t.orq || {}).data || "personal";
  const cands = installed()
    .filter(p => p.name !== failedAtt.provider && (dataClass !== "work" || !p.commercial))
    .sort((a, b) => Number(!!a.commercial) - Number(!!b.commercial) || (remaining(b) ?? 50) - (remaining(a) ?? 50));
  const source = installed().find(p => p.name === failedAtt.provider), back = source?.commercial ? renewalOf(source) : null;
  const wait = back && QUOTA.includes(failedAtt.status) ? [{ label: uiText("later_renews", { provider: nice(source.name) }), hint: whenText(back),
    fn: () => addLater("ask", { prompt: t.objective, providers: [source.name], data: dataClass, project: view.project, session: view.session },
      { provider: source.name }) }, ...(cands.length ? ["-"] : [])] : [];
  if (!cands.length && !wait.length) { say(uiText("council_no_providers"), true); return; }
  const items = cands.map(p => {
    const rem = p.commercial ? remaining(p) : null;
    const hint = p.access ? accessText(p) : p.commercial ? (rem == null ? uiText("no_data") : pct(rem)) : uiText("free");
    return {
      label: nice(p.name),
      hint,
      fn: () => {
        const prev = (typeof turns !== "undefined" && Array.isArray(turns) ? turns : [])
          .filter(x => x.id !== t.id && x.status === "completed")
          .slice(-2)
          .map(x => {
            const ans = (x.attempts || []).find(y => y.status === "succeeded" && y.output);
            const clip = ans ? String(ans.output).trim().slice(0, 280) : "";
            return `- ${String(x.objective || "").trim().slice(0, 140)}${clip ? ` -> ${clip}` : ""}`;
          }).join("\n");
        const taskText = String(t.objective || "").trim().slice(0, 1400);
        const prompt = prev
          ? uiText("handoff_continue_prompt_ctx", { prev, task: taskText })
          : taskText;
        setMode("chat");
        chooseModels({ ...modelChoice, providers: [p.name], model: "", auditor: "", auditor_model: "" });
        const ta = $("prompt");
        ta.value = prompt;
        autoGrow(); paintHint(); ta.focus();
        say(uiText("handoff_continue_ready", { provider: nice(p.name) }));
      },
    };
  });
  ctxMenu(anchor, [...wait, ...items]);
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
  const color = run || ok ? voice(a.provider) : "var(--bad)";
  if (step) who = run ? uiText("step_running", { who, step: step.n }) : ok ? uiText("step_done", { who, step: step.n }) : uiText("step_failed", { who, step: step.n });
  else if (run) who = uiText("provider_answering", { who });
  else if (!ok) who = QUOTA.includes(a.status) ? uiText("provider_out_of_quota", { who }) : a.status === "cancelled" ? uiText("provider_stopped", { who }) : uiText("provider_failed", { who });
  b.append(byLine(who, color, run ? null : costSpan([a], orqTitle(t))));
  const auditVerdict = t.orq?.automatic_audit && ok && a.output
    ? (() => {
        const srcId = t.parent_id || t.orq?.source_task;
        const parentTask = srcId ? turns.find(x => x.id === srcId) : null;
        const storedVerdict = parentTask?.orq?.audit?.task === t.id ? parentTask.orq.audit.verdict : null;
        return { parentTask, av: parseAuditVerdict(a.output) || storedVerdict };
      })()
    : null;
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
  else if (a.output) b.append(answerEl(auditVerdict && auditVerdict.av ? stripAuditVerdictLine(a.output) : a.output, false, a.id));
  else b.append(failEl(a));
  const canHandoff = !run && !ok && !step && a.error_class !== "policy_refusal"
    && (QUOTA.includes(a.status) || ["rate_limited", "timeout", "provider_error"].includes(a.error_class));
  if (canHandoff) {
    const hr = el("div", "acts-row");
    const hb = ghostBtn(uiText("handoff_continue_btn"), () => continueProviderMenu(hb, t, a), `${a.id}:handoff`);
    hr.append(hb);
    b.append(hr);
  }
  if (auditVerdict) {
    const { parentTask, av } = auditVerdict;
    const ar = el("div", "acts-row");
    if (av) {
      const pill = el("span", "verify-pill", uiText(av === "pass" ? "audit_verdict_pass" : "audit_verdict_issues"));
      pill.classList.add(av === "pass" ? "ok" : "bad");
      ar.append(pill);
    }
    if (av !== "pass") {
      ar.append(ghostBtn(uiText("audit_send_fixes"), () => prefillAuditFixes(parentTask, a.output), `${a.id}:fixes`));
    }
    b.append(ar);
  }
  if (t.attempts.length > 1 && ok) {            // council: a verdict per answer
    const av = ((t.orq || {}).attempt_verdicts || {})[a.id];
    if (av) b.append(el("div", "verdict " + (av.value === "aceptada" ? "ok" : "bad"), av.value === "aceptada" ? uiText("answer_accepted") : uiText("answer_rejected")));
    else { const r = el("div", "tacts"); r.append(el("span", "lbl", uiText("is_this_helpful")),
      ghostBtn(uiText("yes"), () => verdict(t.id, "aceptada", a.id), `${a.id}:si`), ghostBtn(uiText("no"), () => verdict(t.id, "rechazada", a.id), `${a.id}:no`)); b.append(r); }
  }
  return e;
}
function implementWithMenu(anchor, text) {
  const snippet = String(text || "").trim().slice(0, 3500);
  if (!snippet) return;
  const provs = installed().filter(p => opts.data !== "work" || !p.commercial)
    .sort((a, b) => Number(a.commercial) - Number(b.commercial) || a.name.localeCompare(b.name));
  if (!provs.length) { say(uiText("implement_no_provider"), true); return; }
  const items = provs.map(p => ({
    label: nice(p.name),
    hint: p.commercial ? uiText("paid_provider_short") : uiText("local_free_short"),
    fn: () => {
      setMode("chat");
      chooseModels({ ...modelChoice, providers: [p.name], model: "", auditor: "", auditor_model: "" });
      const ta = $("prompt");
      ta.value = uiText("implement_handoff_prompt", { design: snippet });
      autoGrow(); paintHint(); ta.focus();
      say(uiText("implement_ready_hint", { provider: nice(p.name) }));
    },
  }));
  ctxMenu(anchor, items);
}
async function promoteTurnToNote(t, output) {
  const q = String(t.objective || "").trim().slice(0, 140);
  const a = String(output || "").trim().replace(/\s+/g, " ").slice(0, 320);
  const text = q ? `${q} -> ${a}` : a;
  if (!text) return;
  const [code, res] = await api("/api/memory", {
    action: "add", kind: "decision", text, project: view.project || "general",
  });
  if (code !== 200) { showErr(res); return; }
  say(uiText("promote_to_note_saved"));
  await refresh();
}
function turnActs(t, n, step) {
  const o = t.orq || {}, live = LIVE.includes(t.status), r = el("div", "tacts");
  if (live) { r.classList.add("keep"); r.append(ghostBtn(uiText("stop"), () => cancel(t.id), `${t.id}:detener`)); return r; }
  // everything behind one discreet "⋯"; no questions under each answer
  const items = [];
  if (!o.verdict && ["completed", "partial"].includes(t.status) && t.kind !== "plan")
    items.push({ label: uiText("helpful"), hint: uiText("helpful_hint"), fn: () => verdict(t.id, "aceptada") },
      { label: uiText("not_helpful"), fn: () => verdict(t.id, "rechazada") });
  if (t.kind === "ask" && !step) {
    const isSingle = t.attempts.length === 1;
    const doneAtt = isSingle ? (t.attempts || []).find(a => a.status === "succeeded" && String(a.output || "").trim()) : null;
    if (doneAtt) {
      items.push(...(items.length ? ["-"] : []),
        { label: uiText("copy_answer"), fn: () => copyAnswerText(doneAtt.output) },
        { label: uiText("promote_to_note"), fn: () => promoteTurnToNote(t, doneAtt.output) },
        { label: uiText("implement_with"), hint: uiText("implement_with_hint"), fn: () => implementWithMenu(r, doneAtt.output) });
    }
    items.push(...(items.length ? ["-"] : []),
      { label: uiText("edit_message"), fn: () => startEdit(t, n) },
      { label: uiText("retry_short"), fn: () => retry(t) },
      ...(isSingle ? [{ label: uiText("retry_with_other"), fn: () => retryWithMenu(r, t) }] : []),
      { label: uiText("fork_from_here"), hint: uiText("a_new_chat"), fn: () => branchHere(t) });
  }
  if (!items.length) return null;
  r.append(wheel(`ta:${t.id}`, uiText("turn_options"), () => items));
  return r;
}
const baseName = p => String(p || "").replace(/[\\/]+$/, "").split(/[\\/]/).pop() || p;

/* live text of answers and agents: only while there are live indicators */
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
  } catch (e) { /* offline: the main polling loop reports it */ } finally { streaming = false; }
  if (document.querySelector("[data-stream], [data-agent-stream]")) streamTimer = setTimeout(streamTick, 700);
}

/* actions on a turn */
// what the model proposes to remember (MEMORIA(...) lines) is decided right here and stays in the chat's project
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
function retryWithMenu(anchor, t) {
  const dataClass = (t.orq || {}).data || "personal";
  const provs = installed().filter(p => dataClass !== "work" || !p.commercial)
    .sort((a, b) => Number(a.commercial) - Number(b.commercial) || a.name.localeCompare(b.name));
  if (!provs.length) { say(uiText("council_no_providers"), true); return; }
  ctxMenu(anchor, provs.map(p => ({
    label: nice(p.name),
    hint: p.commercial ? uiText("paid_provider_short") : uiText("local_free_short"),
    fn: () => retry(t, [p.name]),
  })));
}
async function retry(t, forcedProvs) {
  const provs = forcedProvs && forcedProvs.length ? forcedProvs : [...new Set(t.attempts.map(a => a.provider))];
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
   Confirmation (dry-run CLI preview, spend estimate) and /api/run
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
// /api/run: anything that spends or cannot be undone first answers {confirm, preview}; the second click runs it.
async function run(id, args, after) {
  const [code, r] = await api("/api/run", { id, args });
  if (code === 200 && r.confirm) {
    const nextArgs = (r.confirm_spend_required || r.skip_invalid_required)
      ? {
          ...(args || {}),
          ...(r.confirm_spend_required ? { confirm_spend: true } : {}),
          ...(r.skip_invalid_required ? { skip_invalid: true } : {}),
        }
      : args;
    ask(r.title || id, r.preview || "", async () => {
      const [c2, r2] = await api("/api/run", { id, args: nextArgs, confirm: true });
      if (c2 === 202 || (c2 === 200 && r2.ok !== false)) { if (after) await after(r2); lastChange = performance.now(); await refresh(); poll(); }
      else showErr(r2.error ? r2 : { error: (r2.out || "").split("\n").slice(-3).join(" ") || uiText("error_generic") });
    }, r.risk === "irreversible" ? uiText("confirm") : uiText("confirm_and_spend"));
    return;
  }
  if (code === 202 || (code === 200 && r.ok !== false)) { if (after) await after(r); lastChange = performance.now(); await refresh(); poll(); }
  else showErr(r.error ? r : { error: (r.out || "").split("\n").slice(-3).join(" ") || uiText("error_generic") });
}
function copyAnswerText(text) {
  const value = stripMemoryLines(text);
  if (!value) return;
  if (typeof navigator !== "undefined" && navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
    navigator.clipboard.writeText(value).then(() => say(uiText("copied_code")), () => say(uiText("copy_failed"), true));
  } else {
    say(uiText("copy_failed"), true);
  }
}
const planFolder = () => (view && view.project ? store.get("orqFolder:" + view.project, null) : null);
const approvePlan = tid => { const f = planFolder(); return run("plan-run", f ? { tarea: tid, folder: f } : { tarea: tid }); };
const resumePlan = (tid, steps) => {
  const f = planFolder();
  return run("plan-run", f ? { tarea: tid, paso: steps.map(String), folder: f } : { tarea: tid, paso: steps.map(String) });
};
function approveAgentPlan(tid) {
  ask(uiText("approve_agent_plan"), uiText("approve_agent_plan_preview"), async () => {
    const [code, r] = await api("/api/approve-plan", { task: tid });
    if (code !== 202) showErr(r); await refresh(); poll();
  }, uiText("confirm_and_spend"));
}

/* =====================================================================================================
   Composer: Chat · Plan · Agent, "with Auto", folder, attachments
   ===================================================================================================== */
const MODES = {
  chat: [uiText("prompt_chat"), uiText("hint_chat")],
  council: [uiText("prompt_chat"), uiText("model_pref_council_hint")],
  audit: [uiText("prompt_chat"), uiText("hint_chat")],
  plan: [uiText("prompt_plan"), uiText("hint_plan")],
  agente: [uiText("prompt_agent"), uiText("hint_agent")],
};
const MODE_HELP = {
  chat: uiText("help_chat"),
  council: uiText("model_pref_council_hint"),
  audit: uiText("audit_preview"),
  plan: uiText("help_plan"),
  agente: uiText("help_agent"),
};
document.querySelectorAll(".modes button").forEach(b => { b.title = MODE_HELP[b.dataset.mode]; });
function setMode(m) {
  mode = MODES[m] ? m : "chat"; store.set("orqMode", mode);
  if (mode !== "agente") pendingRepairCopy = null;
  document.querySelectorAll(".modes button").forEach(b => b.setAttribute("aria-pressed", String(b.dataset.mode === mode)));
  $("prompt").placeholder = MODES[mode][0];
  $("folder").hidden = mode !== "agente";
  paintFolder(); paintModels(); paintHint();
}
document.querySelectorAll(".modes button").forEach(b => b.onclick = () => { setMode(b.dataset.mode); $("prompt").focus(); });

// 0 tokens: does this look like a multi-step job? (starts with a request verb, a list, or a long text)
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
  const long = longNote();
  if (long) {
    h.classList.add("err"); h.append(long);
    if (!auditOn() && !duelOn()) {
      const b = el("button", "suggest", uiText("too_long_auto")); b.type = "button";
      b.onclick = () => { chooseModels(emptyModelChoice()); paintHint(); $("prompt").focus(); };
      h.append(" ", b);
    }
    return;
  }
  if (mode === "chat" && looksLikeWork($("prompt").value)) {
    h.append(uiText("looks_like_work"));
    const b = el("button", "suggest", uiText("switch_to_plan")); b.type = "button"; b.onclick = () => { setMode("plan"); $("prompt").focus(); };
    h.append(b); return;
  }
  if (mode === "agente") {
    h.append(duelOn() ? uiText("duel_hint") : folderOf() ? uiText("agent_mode_hint_ready") : uiText("agent_mode_hint_folder"));
    const scopeBtn = el("button", "suggest", agentScopeLabel());
    scopeBtn.type = "button";
    scopeBtn.onclick = () => scopeMenu(scopeBtn);
    const b = el("button", "suggest", uiText("which_mode")); b.type = "button"; b.onclick = () => modeGuide(b);
    h.append(scopeBtn, " ", b); return;
  }
  if (opts.data === "work") { h.textContent = MODES[mode][1] + uiText("work_data_local_only"); return; }
  h.textContent = MODES[mode][1];
}
let agentScope = { allow: [], deny: [] };
function agentScopeLabel() {
  if (!agentScope.allow.length && !agentScope.deny.length) return uiText("scope_btn_default");
  const parts = [];
  if (agentScope.allow.length) parts.push("+" + agentScope.allow.join(","));
  if (agentScope.deny.length) parts.push("-" + agentScope.deny.join(","));
  return uiText("scope_btn_active", { summary: parts.join(" ") });
}
function scopeMenu(anchor) {
  const presets = [
    { label: uiText("scope_preset_all"), allow: [], deny: [] },
    { label: uiText("scope_preset_docs"), allow: ["docs/**", "*.md"], deny: [] },
    { label: uiText("scope_preset_tests"), allow: ["tests/**"], deny: [] },
    { label: uiText("scope_preset_protect"), allow: [], deny: ["**/.env", "*.env", ".github/**"] },
  ];
  ctxMenu(anchor, presets.map(p => ({
    label: p.label,
    fn: () => { agentScope = { allow: p.allow.slice(), deny: p.deny.slice() }; paintHint(); },
  })));
}
function modeGuide(anchor) {           // which mode fits, with one click to change it
  ctxMenu(anchor, Object.keys(MODES).map(m => ({ label: { chat: uiText("chat"), council: uiText("model_pref_council"), audit: uiText("audit"), plan: uiText("plan"), agente: uiText("agent") }[m] + (m === mode ? " ◆" : ""),
    hint: { chat: uiText("mode_guide_chat"), council: uiText("model_pref_council_hint"), audit: uiText("audit_preview"), plan: uiText("mode_guide_plan"), agente: uiText("mode_guide_agent") }[m],
    fn: () => { setMode(m); say(MODE_HELP[m]); $("prompt").focus(); } })));
}
$("prompt").addEventListener("input", () => { if (mode === "chat" && !editing) paintHint(); else scheduleContext(); autoGrow(); });
function autoGrow() { const t = $("prompt"); t.style.height = "auto"; t.style.height = Math.min(t.scrollHeight, innerHeight * .4) + "px"; }

/* model picker: Auto, or one or more (several = council) with their dial; below, data, effort, and history */
const installed = () => S ? S.providers.filter(p => p.installed) : [];
const POOL_TXT = { pago: "pool_paid", local: "pool_local" };
const pool = () => mode === "agente" || opts.data === "work" ? "todos" : opts.pool || "todos";
// first the plan that would expire unused, last the one that would run out early; then the one with most quota
const byTurn = (a, b) => (a.turn || 0) - (b.turn || 0) || (remaining(b) ?? 50) - (remaining(a) ?? 50);
let aroundChars = 0;                     // what the last estimate added to the message: history, memory, files
const takes = p => !p.max_chars || $("prompt").value.length + aroundChars <= p.max_chars;
let tooLong = [];                        // chosen models that cannot take the message, from the last estimate
function longNote() {                    // null when it fits, or when the model was changed since
  const row = tooLong.find(r => picked.includes(r.provider));
  if (!row) return null;
  return uiText("too_long_hint", { provider: nice(row.provider), limit: kfmt(row.max_chars), chars: kfmt($("prompt").value.length + aroundChars) });
}
function paidByQuota() {                 // paid models that can be used now; never those held in reserve
  return installed().filter(p => p.commercial && p.in_auto !== false && !p.access && !p.reserve && !p.quota_needs_confirmation && p.confirmed !== false && takes(p))
    .sort(byTurn).map(p => p.name);
}
let autoPick = null;                     // whom Auto would choose for this message, from the last estimate
function autoReason(name) {
  const p = S.providers.find(x => x.name === name) || {};
  return !p.commercial ? uiText("auto_why_local") : p.turn < 0 ? uiText("auto_why_expires", { pct: p.expires_pct })
    : p.turn > 0 ? uiText("auto_why_only") : uiText("auto_why_best");
}
function modelLabel() {
  if (!picked.length && autoPick) return uiText("auto_pool", { pool: nice(autoPick) });
  if (!picked.length) return pool() === "todos" ? uiText("auto") : uiText("auto_pool", { pool: uiText(POOL_TXT[pool()]) });
  if (mode === "plan") return picked.map(nice).join(" → ");
  if (duelOn()) return picked.length > 1 ? picked.map(nice).join(uiText("duel_versus")) : uiText("duel_pick");
  return picked.length === 1 ? providerModelLabel(picked[0], modelChoice.model) : uiText("council_of_lower", { count: picked.length });
}
function paintModelLabel() {
  $("mlabel").textContent = modelLabel();
  $("mbtn").title = !picked.length && autoPick ? uiText("auto_why", { provider: nice(autoPick), reason: autoReason(autoPick) }) : "";
}
function paintModels() {
  const { saved, problems } = syncModelChoice();
  paintModelLabel();
  paintModelPreference(saved, problems);
  paintAudit();
  if (!$("menu").hidden) buildMenu();
  scheduleContext();
}
const canRunAgent = p => AGENTS.includes(p.name) || p.commercial === false;
function optRow(p, kind) {
  const l = el("label", "opt"), inp = el("input"), rem = p.commercial ? remaining(p) : null;
  const off = (mode === "agente" && !canRunAgent(p)) || (opts.data === "work" && p.commercial);
  inp.type = kind; inp.name = "m"; inp.value = p.name; inp.checked = picked.includes(p.name); inp.disabled = off;
  inp.dataset.k = "m:" + p.name;
  if (off) l.classList.add("off");
  voiced(l, p.name);
  const txt = el("span"), sub = mode === "agente" && !canRunAgent(p) ? uiText("not_an_agent")
    : mode === "agente" && p.commercial === false ? uiText("local_agent_hint")
    : opts.data === "work" && p.commercial ? uiText("work_data_blocked")
    : p.commercial ? (p.default_model ? uiText("model_by_rule", { model: p.default_model }) : p.name === "agy" ? uiText("via_antigravity")
      : p.name === "agy-claude" ? uiText("claude_via_antigravity") : uiText("client_default_model"))
    : uiText("local_no_quota");
  txt.append(el("span", "nm", nice(p.name)), el("span", "sb", sub));
  const q = el("span", "q" + (isLow(rem) ? " low" : ""), p.access ? accessText(p) : p.commercial ? (rem == null ? uiText("no_data") : pct(rem)) : uiText("free"));
  if (p.reserve) q.title = uiText("in_reserve");
  l.append(inp, moonSvg(rem), txt, q);
  inp.onchange = () => chooseProvider(p.name, inp.checked);
  return l;
}
function seg(label, key, choices, dflt) {
  const r = el("div", "mrow"); r.append(el("span", null, label));
  const s = el("div", "seg");
  for (const [v, t] of choices) {
    const b = el("button", null, t); b.type = "button"; b.dataset.k = `o:${key}:${v}`;
    b.setAttribute("aria-pressed", String((opts[key] || dflt || "") === v));
    b.onclick = () => { opts[key] = v; store.set("orqOpts", opts);
      if (key === "pool" || key === "data") modelDraft = null;
      paintModels(); paintHint(); };
    s.append(b);
  }
  r.append(s); return r;
}
function buildMenu() {
  keepFocus($("menu"), () => {
    const m = $("menu"); m.textContent = "";
    const kind = mode === "plan" || councilMode() || duelOn() ? "checkbox" : "radio";
    const auto = el("label", "opt"), ai = el("input"); ai.type = "radio"; ai.name = "m-auto"; ai.checked = !picked.length; ai.dataset.k = "m:auto";
    const pl = pool();
    const at = el("span"); at.append(el("span", "nm", uiText("auto")), el("span", "sb", mode === "agente" ? uiText("auto_agent_desc")
      : pl === "pago" ? (mode === "plan" ? uiText("auto_plan_paid_desc") : uiText("auto_paid_desc"))
      : pl === "local" ? (mode === "plan" ? uiText("auto_plan_local_desc") : uiText("auto_local_desc"))
      : mode === "plan" ? uiText("auto_plan_desc") : uiText("auto_chat_desc")));
    auto.append(ai, el("span"), at, el("span")); ai.onchange = () => chooseModels(emptyModelChoice());
    if (!councilMode() && !auditOn() && !duelOn()) m.append(auto);
    if (mode === "agente") m.append(duelSeg());
    if (mode !== "agente" && opts.data !== "work")      // limit to paid or local models, also with Auto
      m.append(seg(uiText("use_label"), "pool", [["todos", uiText("pool_all_opt")], ["pago", uiText("pool_paid_opt")], ["local", uiText("pool_local_opt")]], "todos"));
    m.append(el("hr"), el("h4", null, mode === "plan" ? uiText("menu_plan_heading") : duelOn() ? uiText("duel_max") : mode === "agente" ? uiText("menu_agent_heading")
      : councilMode() ? uiText("model_pref_council_hint") : uiText("model_pref_choose_one")));
    if (pl !== "local") for (const p of commercial()) m.append(optRow(p, kind));
    const loc = pl === "pago" ? [] : installed().filter(x => !x.commercial);
    if (loc.length) {
      m.append(el("h4", null, uiText("local_no_quota_heading")));
      const g = el("div", "locs");
      for (const p of loc) {
        const l = el("label"), i = el("input"); l.style.color = voice(p.name); i.type = kind; i.name = "m"; i.value = p.name; i.dataset.k = "m:" + p.name;
        i.checked = picked.includes(p.name); i.disabled = mode === "agente" && !canRunAgent(p);
        if (i.disabled) l.classList.add("off");
        i.onchange = () => chooseProvider(p.name, i.checked);
        l.append(i, nice(p.name)); g.append(l);
        l.title = p.name === "qwen-iq4" ? uiText("strata_tooltip") : uiText("local_no_quota");
      }
      m.append(g);
    }
    if (modelVariants() && !duelOn() && providerForModel(picked[0])?.models?.length) {
      const label = el("label", "mrow"), select = el("select");
      fillModels(select, picked[0]);
      select.dataset.k = "composer-model-variant";
      select.value = modelChoice.model;
      select.onchange = () => chooseModels({ ...modelChoice, model: select.value });
      label.append(uiText("model_pref_model"), select);
      m.append(label);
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
  if (typeof closeMentionMenu === "function") closeMentionMenu();
}
document.addEventListener("click", e => {
  if (!e.target.isConnected) return;        // the menu was rebuilt under the click (an option changed): keep it open
  for (const [m, b] of [["menu", "mbtn"], ["moreMenu", "moreBtn"]])
    if (!$(m).hidden && !$(m).contains(e.target) && !$(b).contains(e.target)) { $(m).hidden = true; $(b).setAttribute("aria-expanded", "false"); }
  if (!$("fmenu").hidden && !$("fmenu").contains(e.target) && !$("folder").contains(e.target) && !(folderAnchor && folderAnchor.contains(e.target))) hideMenus();
  if (!$("ctx").hidden && !$("ctx").contains(e.target) && !(ctxAnchor && ctxAnchor.contains(e.target))) hideMenus();
  const mm = $("mentionMenu");
  if (mm && !mm.hidden && !mm.contains(e.target) && e.target !== $("prompt")) closeMentionMenu();
});

/* agent folder: chosen by browsing with /api/dirs (read-only), never typed */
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
  pendingRepairCopy = null;
  store.set(folderKey(), p);
  store.set("orqFolders", [p, ...store.get("orqFolders", []).filter(x => x !== p)].slice(0, 8));
  delete initCache[p];
  hideMenus(); paintFolder(); paintHint(); scheduleContext();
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

/* attachments: images through /api/image and text through /api/attach; sending only carries their hash */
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
    "X-Chorastra-Token": TOKEN, "X-Nombre": encodeURIComponent(f.name || "") } });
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

const auditOn = () => mode === "audit";
$("auditBtn").onclick = () => { setMode("audit"); $("auditProvider").focus(); };
/* Models are picked from the list Chorastra knows; without a list, the provider decides. */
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
$("auditProvider").onchange = () => chooseModels({ ...modelChoice, auditor: $("auditProvider").value, auditor_model: "" });
$("solveModel").onchange = () => chooseModels({ ...modelChoice, model: $("solveModel").value });
$("auditModel").onchange = () => chooseModels({ ...modelChoice, auditor_model: $("auditModel").value });
function paintAudit() {
  $("auditControls").hidden = !auditOn();
  if (!auditOn()) return;
  const select = $("auditProvider");
  const pl = pool();
  const providers = installed().filter(p => (opts.data !== "work" || !p.commercial)
    && (pl === "todos" || (pl === "pago") === p.commercial));
  const key = providers.map(p => p.name).join(",");
  if (select.dataset.providers !== key) {
    select.dataset.providers = key;
    select.replaceChildren(new Option(uiText("choose_provider"), ""), ...providers.map(x => new Option(nice(x.name), x.name)));
  }
  const allowedAuditors = new Set(providers.map(p => p.name));
  if (modelChoice.auditor && !allowedAuditors.has(modelChoice.auditor)) {
    chooseModels({ ...modelChoice, auditor: "", auditor_model: "" });
  }
  select.value = allowedAuditors.has(modelChoice.auditor) ? modelChoice.auditor : "";
  const solver = picked.length === 1 ? picked[0] : null, note = $("auditNote");
  fillModels($("solveModel"), solver);
  fillModels($("auditModel"), select.value || null);
  $("solveModel").value = modelChoice.model;
  $("auditModel").value = modelChoice.auditor_model;
  note.classList.toggle("need", !solver);
  note.textContent = !solver ? uiText("audit_pick_one_solver")
    : select.value ? uiText("audit_pair_ready", { solver: nice(solver), auditor: nice(select.value) })
    : uiText("audit_pick_auditor", { solver: nice(solver) });
}

/* send according to the mode */
let sending = false;
async function send(when = null) {              // `when`: {at} or {provider}, from the send-later menu
  const text = $("prompt").value.trim();
  if (sending) return;
  const { saved, problems } = syncModelChoice();
  if (when && modelUnavailable && problems.every(x => x.reason === "model_pref_quota")) {   // it only has to wait
    modelUnavailable = false; modelChoice = saved; picked = saved.providers.slice();
  }
  if (modelUnavailable) { say(uiText("model_pref_pick_replacement"), true); return; }
  if (councilMode() && picked.length < 2) { say(uiText("model_pref_council_hint"), true); return; }
  if (duelOn() && picked.length < 2) { say(uiText("duel_pick"), true); return; }
  if (!text) { say(uiText("ui_err_prompt_empty")); $("prompt").focus(); return; }
  if (mode === "agente" && !folderOf()) { say(uiText("pick_agent_folder_err"), true); $("folder").click(); return; }
  if (view.kind !== "chat") go({ kind: "chat", project: view.project, session: newSessionName() });
  sending = true; $("send").disabled = true;
  try {
    if (editing) {                              // edit = branch up to the previous turn + the new message
      if (editing.project === view.project && editing.session === view.session) {
        const r = await fork(editing.task, false); if (!r) return;
        view = { kind: "chat", project: r.project, session: r.session }; store.set("orqView", view);
      }
      editing = null;
    }
    const base = { project: view.project, session: view.session };
    const usedDraft = modelDraft;
    const done = () => {
      if (usedDraft?.temporary && modelDraft === usedDraft) {
        modelDraft = null;
        paintModels();
      }
      $("prompt").value = ""; autoGrow(); imgs = []; files = []; sentDraft();
      if (typeof excludedCtx !== "undefined") { excludedCtx.clear(); paintExcludedChips(); }
      pendingRepairCopy = null;
      closeMentionMenu();
      paintChips(); paintHint();
    };
    const launchTurn = async (id, args) => {
      if (!when) await run(id, args, async () => done());
      else if (await addLater(id, args, when)) done();
    };
    if (chatMode()) {
      const pl = pool(), paid = paidByQuota();
      if (!picked.length && pl === "pago" && !paid.length) { say(uiText("no_paid_quota_err"), true); return; }
      const body = { prompt: text, providers: picked.length ? picked.slice() : pl === "pago" ? [paid[0]] : ["auto"], data: opts.data, ...base };
      if (!picked.length && pl === "local") body.prefer = "local";
      if (mode === "chat" && modelChoice.model) body.model = modelChoice.model;
      if (opts.effort) body.effort = opts.effort;
      if (opts.budget) body.presupuesto = opts.budget;
      if (imgs.length) body.images = imgs.map(i => i.sha);
      if (files.length) body.files = files.map(f => f.sha);
      if (typeof excludedCtx !== "undefined" && excludedCtx.size) body.exclude = [...excludedCtx];
      if (folderOf()) body.repo = folderOf();
      const doSend = async () => {
        if (when) { if (await addLater("ask", body, when)) done(); return; }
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
        if (!when && installed().some(p => p.commercial && [picked[0], auditor].includes(p.name))) {
          const solverDesc = nice(picked[0]) + (model ? ` (${model})` : "");
          const auditorDesc = nice(auditor) + (auditorModel ? ` (${auditorModel})` : "");
          ask(uiText("confirm_audit_title"),
            uiText("confirm_audit_preview_pair", { solver: solverDesc, auditor: auditorDesc }),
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
      await launchTurn("plan", args);
    } else if (duelOn()) {
      const args = { folder: folderOf(), task: text, provider: picked.slice(), project: view.project, session: view.session, data: opts.data };
      if (agentScope.allow.length) args.allow_path = agentScope.allow.slice();
      if (agentScope.deny.length) args.deny_path = agentScope.deny.slice();
      await launchTurn("duel", args);
    } else {
      const prov = picked[0] || autoAgent();
      if (!prov) { say(uiText("no_agent_installed"), true); return; }
      const args = { carpeta: folderOf(), tarea_txt: text, provider: prov, proyecto: view.project, session: view.session, data: opts.data };
      if (picked.length && modelChoice.model) args.model = modelChoice.model;
      if (opts.effort) args.effort = opts.effort;
      if (agentScope.allow.length) args.allow_path = agentScope.allow.slice();
      if (agentScope.deny.length) args.deny_path = agentScope.deny.slice();
      if (pendingRepairCopy) args.continue_copy = pendingRepairCopy;
      await launchTurn("agent", args);
    }
  } catch (e) { if (e.message !== "403") showErr({ error: String(e.message || e) }); }
  finally { sending = false; $("send").disabled = false; if (when) paintModels(); }
}
function autoAgent() {              // Auto in agent mode: respects data=work; with no commercial agent, use a free local one
  if (opts.data === "work") {
    const locals = installed().filter(p => p.commercial === false);
    return locals.length ? locals[0].name : null;
  }
  const c = installed().filter(p => p.name !== "codex" && AGENTS.includes(p.name) && p.in_auto !== false && !p.access && !p.reserve && !p.quota_needs_confirmation && takes(p));
  c.sort(byTurn);
  if (c.length) return c[0].name;
  const locals = installed().filter(p => p.commercial === false);
  return locals.length ? locals[0].name : null;
}
let mentionItems = [], mentionIdx = 0, mentionRange = null, mentionTimer = null;
function detectMentionToken(text, caret) {
  const before = String(text || "").slice(0, caret == null ? String(text || "").length : caret);
  const m = before.match(/(?:^|\s)(@[a-z0-9_./:-]*)$/i);
  if (!m) return null;
  const tok = m[1];
  return { query: tok.slice(1), start: before.length - tok.length, end: before.length };
}
function closeMentionMenu() {
  clearTimeout(mentionTimer);
  const menu = $("mentionMenu");
  if (menu) { menu.hidden = true; menu.textContent = ""; }
  mentionItems = []; mentionIdx = 0; mentionRange = null;
}
function paintMentionMenu(items, hasRepo) {
  const menu = $("mentionMenu");
  if (!menu) return;
  menu.textContent = "";
  mentionItems = items || [];
  if (!mentionItems.length) { closeMentionMenu(); return; }
  mentionIdx = Math.min(mentionIdx, mentionItems.length - 1);
  mentionItems.forEach((item, i) => {
    const b = el("button", null);
    b.type = "button";
    b.setAttribute("role", "option");
    b.setAttribute("aria-selected", String(i === mentionIdx));
    b.append(el("span", null, item.label), el("span", "mdesc", item.desc || ""));
    b.onmousedown = e => { e.preventDefault(); applyMention(i); };
    menu.append(b);
  });
  if (!hasRepo) {
    const row = el("div", "mhint", uiText("mention_pick_folder_hint"));
    const pick = el("button", null, uiText("mention_pick_folder"));
    pick.type = "button";
    pick.onmousedown = e => { e.preventDefault(); closeMentionMenu(); openFolderPicker($("folder").hidden ? $("prompt") : $("folder")); };
    row.append(pick);
    menu.append(row);
  }
  menu.hidden = false;
}
function applyMention(idx) {
  const item = mentionItems[idx];
  const ta = $("prompt");
  if (!item || !mentionRange || !ta) { closeMentionMenu(); return; }
  const val = ta.value;
  const insert = item.value + " ";
  ta.value = val.slice(0, mentionRange.start) + insert + val.slice(mentionRange.end);
  const pos = mentionRange.start + insert.length;
  ta.focus();
  if (ta.setSelectionRange) ta.setSelectionRange(pos, pos);
  closeMentionMenu();
  autoGrow();
  scheduleContext();
}
function updateMentionMenu() {
  const ta = $("prompt");
  if (!ta) return;
  const tok = detectMentionToken(ta.value, ta.selectionStart);
  if (!tok) { closeMentionMenu(); return; }
  mentionRange = { start: tok.start, end: tok.end };
  clearTimeout(mentionTimer);
  const repo = folderOf() || "";
  mentionTimer = setTimeout(async () => {
    try {
      const qs = `q=${encodeURIComponent(tok.query)}${repo ? `&repo=${encodeURIComponent(repo)}` : ""}`;
      const [code, data] = await api(`/api/mentions?${qs}`);
      if (code === 200) paintMentionMenu(data.items || [], Boolean(data.has_repo));
    } catch (e) { closeMentionMenu(); }
  }, 100);
}
$("prompt").addEventListener("input", updateMentionMenu);
$("send").onclick = () => send();
$("prompt").addEventListener("keydown", e => {
  const menu = $("mentionMenu");
  if (menu && !menu.hidden && mentionItems.length) {
    if (e.key === "ArrowDown") { e.preventDefault(); mentionIdx = (mentionIdx + 1) % mentionItems.length; paintMentionMenu(mentionItems, Boolean(folderOf())); return; }
    if (e.key === "ArrowUp") { e.preventDefault(); mentionIdx = (mentionIdx - 1 + mentionItems.length) % mentionItems.length; paintMentionMenu(mentionItems, Boolean(folderOf())); return; }
    if (e.key === "Enter" || e.key === "Tab") { e.preventDefault(); applyMention(mentionIdx); return; }
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); closeMentionMenu(); return; }
  }
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) { e.preventDefault(); send(); }
  else if (e.key === "Escape" && editing) { e.preventDefault(); e.stopPropagation(); editing = null; $("prompt").value = ""; paintHint(); }
});

