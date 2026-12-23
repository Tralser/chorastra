"use strict";
/* =====================================================================================================
   The planetarium: core; inner orbit = orchestrates; middle = executes; outer = local.
   Brass thread = finished; dashed cyan = working. It is drawn only when the data changes.
   ===================================================================================================== */
const ORBITS = [{ rx: 92, ry: 40, ang: [-131, 49, -40, 140] },
  { rx: 190, ry: 78, ang: [-27, 143, 33, -153, 100, -100] },
  { rx: 290, ry: 104, ang: [22, -158, 160, -22, 62, -118] }];
function crewOf(project) {
  const d = settingsCache[project];
  if (!d) return { cadena: [], ejecutores: [] };
  // What would work now: a model without a session or a plan gives way to the next, and the saved lists stay as they are.
  const { cadena, ejecutores } = d.orquestacion, can = n => !(S?.providers || []).find(p => p.name === n)?.access;
  return { cadena: [...cadena.filter(can), ...cadena.filter(n => !can(n))], ejecutores: ejecutores.some(can) ? ejecutores.filter(can) : ejecutores };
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
    if (state !== "on" && p.access) sub = accessText(p);
    out.push({ name: n, ring, state, sub, orch: ring === 0, p });
  }
  if (!out.some(x => x.ring === 2) && S.providers.some(p => !p.commercial && p.installed))
    out.push({ name: "local", ring: 2, state: "free", sub: uiText("local_free"), ghost: true });
  return out;
}
let skyCache = null;
function skyEl() {                     // fixed background: a faint glow at the core and still stars (computed once)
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
function placePlanetLabels(group) {
  const fixed = [...group.querySelectorAll("text.k")];
  if (!fixed.length || typeof fixed[0].getBBox !== "function") return;
  const occupied = fixed.map(node => node.getBBox());
  const fits = box => box.x >= -374 && box.x + box.width <= 374 && box.y >= -115 && box.y + box.height <= 109
    && !occupied.some(b => box.x < b.x + b.width + 3 && box.x + box.width + 3 > b.x
      && box.y < b.y + b.height + 2 && box.y + box.height + 2 > b.y);
  for (const planet of group.querySelectorAll(".planet")) {
    const labels = [...planet.querySelectorAll("text")];
    const starts = labels.map(label => Number(label.getAttribute("y")));
    // Prefer the existing placement. Try nearby vertical offsets as a group.
    const offset = [0, 12, -12, 24, -24, 36, -36].find(delta => {
      labels.forEach((label, i) => label.setAttribute("y", starts[i] + delta));
      return labels.every(label => fits(label.getBBox()));
    });
    if (offset === undefined) {
      labels.forEach(label => label.setAttribute("visibility", "hidden"));
    } else {
      occupied.push(...labels.map(label => label.getBBox()));
    }
  }
}
// The drawing shrinks with the window, but its labels stay readable.
function skyTextScale() {
  const box = $("sky").getBoundingClientRect(), scale = Math.min(box.width / 760, box.height / 230);
  return scale > 0 ? Math.min(1.5, Math.max(1, .92 / scale)).toFixed(2) : "1";
}
new ResizeObserver(() => { if (S && view?.kind === "chat" && $("sky").style.getPropertyValue("--k") !== skyTextScale()) renderOrrery(); }).observe($("sky"));
function renderOrrery() {
  const svg = $("sky"); svg.textContent = "";
  const folded = store.get("orqFold", false);
  $("orrery").classList.toggle("folded", folded);
  svg.style.setProperty("--k", skyTextScale());
  $("fold").setAttribute("aria-pressed", String(folded));
  const foldLabel = folded ? uiText("unfold_planetarium") : uiText("fold_planetarium");
  $("fold").title = foldLabel;
  $("fold").setAttribute("aria-label", foldLabel);
  const list = planets();
  const working = list.filter(x => x.state === "on").map(x => nice(x.name));
  $("fsum").hidden = !folded;
  $("fsum").textContent = working.length ? uiText("working_summary", { providers: working.join(", ") }) : uiText("idle");
  $("orrery").classList.toggle("working", working.length > 0);   // continuous movement only while someone is working
  svg.append(skyEl());
  const g = sv("g", { transform: "translate(380 118)" });
  ORBITS.forEach((o, i) => g.append(sv("ellipse", { class: "ring" + (i === 1 ? " ticks" : ""), rx: o.rx, ry: o.ry })));
  g.append(sv("text", { class: "k", x: 66, y: -36 }, uiText("orchestrates")), sv("text", { class: "k", x: 176, y: -60 }, uiText("executors")),
    sv("text", { class: "k", x: 262, y: -80 }, uiText("local_label")));
  const used = [0, 0, 0], pos = [];
  for (const x of list) {
    const o = ORBITS[x.ring], a = o.ang[used[x.ring]++ % o.ang.length] * Math.PI / 180;
    pos.push({ x, px: Math.round(o.rx * Math.cos(a)), py: Math.round(o.ry * Math.sin(a)) });
  }
  for (const { x, px, py } of pos) {                     // threads first: the core and the planets go on top
    if (x.state === "on") g.append(sv("line", { class: "flow", x1: 0, y1: 0, x2: px, y2: py, stroke: "#5ad2c6", "stroke-width": 1.6, "stroke-dasharray": "5 4" }));
    else if (x.state === "ok") g.append(sv("line", { x1: 0, y1: 0, x2: px, y2: py, stroke: x.orch ? "#f0b046" : "#c9a45c", "stroke-opacity": x.orch ? .5 : .75 }));
    else if (x.state === "bad") g.append(sv("line", { x1: 0, y1: 0, x2: px, y2: py, stroke: "#e8735e", "stroke-opacity": .45, "stroke-dasharray": "2 4" }));
  }
  const core = sv("g", { class: "core", tabindex: "0", role: "button", "aria-label": uiText("chat_summary") });
  core.append(sv("circle", { r: 30, fill: "transparent" }), sv("circle", { r: 18, fill: "none", stroke: "#e8e1d2", "stroke-width": 3.5 }),
    sv("circle", { r: 6.5, fill: "#e8e1d2" }), sv("circle", { cx: 12.7, cy: -12.7, r: 6, fill: "#f0b046" }),
    sv("title", null, uiText("chat_summary_details")));
  core.onclick = () => openThreads(null);                 // the core is the whole chat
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
    // near the edges the label goes below and centered, so it stays inside the instrument
    const edge = Math.abs(px) > 230, left = px < 0;
    const lx = edge ? px : left ? px - r - 8 : px + r + 8, anchor = edge ? "middle" : left ? "end" : "start";
    const ly = edge ? Math.min(84, py + r + 14) : Math.max(-104, Math.min(96, py - 2));
    if (!x.ghost) pg.append(sv("text", { class: "lbl", x: lx, y: ly, "text-anchor": anchor }, nice(x.name)));
    pg.append(sv("text", { class: "sub", x: lx, y: x.ghost ? ly : ly + 18, "text-anchor": anchor }, x.sub));
    const role = x.ghost ? uiText("local_models_no_quota") : x.orch ? uiText("orchestrates") : x.ring === 1 ? uiText("executes") : uiText("local_no_quota");
    const rem = x.p ? remaining(x.p) : null;
    const pLabel = `${x.ghost ? uiText("local_title") : nice(x.name)} · ${role}${rem != null ? ` · ${uiText("quota_percent_inline", { remaining: Math.round(rem) })}` : ""} · ${x.sub}`;
    pg.setAttribute("aria-label", pLabel);
    pg.append(sv("title", null, pLabel));
    const show = () => x.ghost ? openPanel("cuotas") : openThreads(x.name);       // the planet opens its threads
    pg.onclick = show;
    pg.onkeydown = e => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); show(); } };
    g.append(pg);
  }
  svg.append(g);
  placePlanetLabels(g);
  const orch = crewOf(view.project).cadena[0], ob = $("orchBtn");
  ob.textContent = ""; ob.append(el("span", "k", uiText("orchestrator")), orch ? nice(orch) : uiText("none"), icon("i-down"));
  ob.title = uiText("change_orchestrator");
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
$("fold").onclick = () => { store.set("orqFold", !store.get("orqFold", false)); renderOrrery(); };

