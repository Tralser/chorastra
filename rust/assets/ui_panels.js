"use strict";
/* =====================================================================================================
   Right panel, on demand: Plan · Changes · Quotas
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
const tabButtons = [...document.querySelectorAll(".tabs button")];
tabButtons.forEach((b, i) => {
  b.onclick = () => openPanel(b.dataset.tab);
  b.addEventListener("keydown", e => {
    let next = -1;
    if (e.key === "ArrowRight") next = (i + 1) % tabButtons.length;
    else if (e.key === "ArrowLeft") next = (i - 1 + tabButtons.length) % tabButtons.length;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = tabButtons.length - 1;
    if (next >= 0) { e.preventDefault(); openPanel(tabButtons[next].dataset.tab); tabButtons[next].focus(); }
  });
});
$("dials").onclick = () => openPanel("cuotas");
function renderPanel() {
  tabButtons.forEach(b => {
    const active = b.dataset.tab === panelTab;
    b.setAttribute("aria-selected", String(active));
    b.tabIndex = active ? 0 : -1;
    if (active && b.id) $("pbody").setAttribute("aria-labelledby", b.id);
  });
  if (!$("panel").classList.contains("open") || !S) return;
  const p = $("pbody");
  $("panel").classList.toggle("reviewing", panelTab === "cambios");
  if (panelTab === "cambios") { panelChanges(p); return; }
  window.Review?.unmount(p);
  keepFocus(p, () => { p.textContent = ""; ({ plan: panelPlan, hilos: panelThreads, contexto: panelContext }[panelTab] || panelQuotas)(p); });
}
let contextKey, contextTimer, contextResult;
const excludedCtx = new Set();
const CTX_PART_KEYS = {
  instructions: "ctx_part_instructions",
  memory: "ctx_part_memory",
  knowledge: "ctx_part_knowledge",
  history: "ctx_part_history",
  files: "ctx_part_files",
  prompt: "ctx_part_prompt",
};
function paintExcludedChips() {
  const box = $("ctxExcluded");
  if (!box) return;
  box.textContent = "";
  for (const key of excludedCtx) {
    const label = uiText(CTX_PART_KEYS[key] || key);
    const b = el("button", null, uiText("ctx_excluded_chip", { label }));
    b.type = "button";
    b.title = uiText("ctx_restore_hint", { label });
    b.onclick = () => toggleContextPart(key);
    box.append(b);
  }
  box.hidden = !excludedCtx.size;
}
function toggleContextPart(partKey) {
  if (!partKey || partKey === "prompt") return;
  if (excludedCtx.has(partKey)) excludedCtx.delete(partKey);
  else excludedCtx.add(partKey);
  paintExcludedChips();
  contextKey = undefined;
  scheduleContext();
}
function selectedEstimateProviders() {
  if (!S) return [];
  if (chatMode()) {
    if (picked.length) {
      const list = picked.slice();
      const aud = auditOn() ? $("auditProvider").value : "";
      if (aud && !list.includes(aud)) list.push(aud);
      return list;
    }
    const pl = pool();
    if (pl === "pago") return paidByQuota().slice(0, 1);
    return [];                              // the server answers with the one Auto would choose
  }
  if (mode === "plan") {
    if (picked.length) return picked.slice(0, 1);
    const pl = pool();
    if (pl === "pago") return paidByQuota().slice(0, 1);
    if (pl === "local") return installed().filter(p => !p.commercial).map(p => p.name).slice(0, 1);
    return [];
  }
  return picked.length ? picked.slice(0, 1) : (autoAgent() ? [autoAgent()] : []);
}
function estimateLine(row) {
  if (!row.commercial) return uiText("cost_est_row_local", { prompt: kfmt(row.prompt) });
  if (row.fixed == null) return uiText("cost_est_row_unmeasured", { prompt: kfmt(row.prompt) });
  return uiText("cost_est_row_measured", {
    total: kfmt(row.total),
    fixed: kfmt(row.fixed),
    count: row.fixed_n || 0,
    prompt: kfmt(row.prompt),
  });
}
function paintCostEstimate(result, promptText) {
  const chip = $("costEstimate");
  if (!chip) return;
  const rows = result && Array.isArray(result.estimates) ? result.estimates : [];
  if (!rows.length || (!promptText && !picked.length)) {
    chip.hidden = true;
    chip.textContent = "";
    chip.classList.remove("local");
    return;
  }
  const paid = rows.filter(r => r.commercial);
  const allLocal = paid.length === 0;
  chip.classList.toggle("local", allLocal);
  if (allLocal) {
    const tok = rows.reduce((acc, r) => acc + (r.prompt || 0), 0);
    chip.textContent = uiText("cost_est_local_badge", { tokens: kfmt(tok) });
  } else if (paid.every(r => r.total != null)) {
    const tok = paid.reduce((acc, r) => acc + (r.total || 0), 0);
    chip.textContent = uiText("cost_est_badge", { tokens: kfmt(tok) });
  } else {
    const tok = paid.reduce((acc, r) => acc + (r.prompt || 0), 0);
    chip.textContent = uiText("cost_est_unmeasured_badge", { tokens: kfmt(tok) });
  }
  chip.title = rows.map(r => `${nice(r.provider)}: ${estimateLine(r)}`).join("\n");
  chip.hidden = false;
}
function paintAutoPick(result) {
  const row = !picked.length && mode !== "plan" ? result?.estimates?.[0] : null, name = row?.provider || null;
  if (name === autoPick) return;
  autoPick = name; paintModelLabel();
}
function paintTooLong(result) {
  const before = longNote();
  if (result?.chars != null) aroundChars = result.chars;
  tooLong = mode === "plan" ? [] : (result?.estimates || []).filter(r => r.max_chars);
  if (longNote() !== before) paintHint();
}
function scheduleContext() {
  if (!view) return;
  const badge = $("contextPreview");
  const promptText = $("prompt").value.trim();
  const providers = selectedEstimateProviders();
  const args = {
    project: view.project,
    session: view.kind === "chat" && !editing ? view.session : null,
    prompt: promptText,
    mode,
    budget: opts.budget || null,
    providers,
    data: opts.data,
    prefer: pool() === "local" ? "local" : "auto",
    images: imgs.length,
    files: files.map(f => f.sha),
    exclude: [...excludedCtx],
    repo: typeof folderOf === "function" ? (folderOf() || null) : null,
  };
  const key = JSON.stringify([args, S?.seq]);
  if (key === contextKey) return;
  contextKey = key; contextResult = null;
  clearTimeout(contextTimer);
  badge.textContent = uiText("context");
  const panelOpen = () => panelTab === "contexto" && $("panel").classList.contains("open");
  if (!promptText && !picked.length && !files.length && !excludedCtx.size && !panelOpen()) {
    paintCostEstimate(null, ""); paintAutoPick(null); aroundChars = 0; paintTooLong(null);
    contextKey = undefined;
    return;
  }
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
      badge.textContent = uiText("context_badge", { chars: kfmt(contextResult.chars) });
      badge.title = uiText("context_badge_tooltip", { chars: kfmt(contextResult.chars) });
    }
    paintCostEstimate(contextResult, promptText); paintAutoPick(contextResult); paintTooLong(contextResult);
    if (panelOpen()) renderPanel();
    if (String(selectedEstimateProviders()) !== String(providers)) scheduleContext();     // it no longer fits the first choice
  }, 250);
}
$("contextPreview").onclick = () => openPanel("contexto");
$("costEstimate").onclick = () => openPanel("contexto");
if ($("checksBtn")) {
  $("checksBtn").onclick = async () => {
    const btn = $("checksBtn");
    const hint = $("hint");
    btn.disabled = true;
    if (hint) hint.textContent = uiText("checks_running");
    try {
      const repo = typeof folderOf === "function" ? (folderOf() || null) : null;
      const [code, res] = await api("/api/checks", { project: view?.project || "general", repo });
      if (code !== 200) throw Error((res && res.error) || uiText("checks_error"));
      if (!res.configured) {
        if (hint) hint.textContent = uiText("checks_not_configured");
        return;
      }
      if (res.ok) {
        if (hint) hint.textContent = uiText("checks_all_passed", { duration: res.duration_s ?? 0 });
        return;
      }
      const block = uiText("checks_prompt_block", { command: res.command, rc: res.rc, summary: res.summary });
      const ta = $("prompt");
      ta.value = ta.value.trim() ? ta.value.replace(/\s+$/, "") + "\n\n" + block : block;
      ta.focus();
      if (hint) hint.textContent = uiText("checks_attached_hint", { rc: res.rc });
      contextKey = undefined;
      scheduleContext();
    } catch (e) {
      if (hint) hint.textContent = String(e.message || e);
    } finally {
      btn.disabled = false;
    }
  };
}
function panelContext(p) {
  scheduleContext();
  p.append(el("h2", null, uiText("context")));
  if (!contextResult || contextResult.error) {
    p.append(el("p", "lead", contextResult?.error || uiText("computing_preview")));
    return;
  }
  const labels = {
    memoria: [uiText("ctx_layer_memoria"), uiText("ctx_layer_memoria_help")],
    resumen: [uiText("ctx_layer_resumen"), uiText("ctx_layer_resumen_help")],
    literales: [uiText("ctx_layer_literales"), uiText("ctx_layer_literales_help")],
    recuperados: [uiText("ctx_layer_recuperados"), uiText("ctx_layer_recuperados_help")],
    conocimiento: [uiText("ctx_layer_conocimiento"), uiText("ctx_layer_conocimiento_help")],
  };
  const total = contextResult.chars || 0;
  const breakdown = Array.isArray(contextResult.breakdown) ? contextResult.breakdown : null;
  p.append(el("p", "lead", total
    ? uiText("context_summary", { chars: kfmt(total), tokens: kfmt(Math.round(total / 4)) })
    : uiText("context_empty")));
  if (breakdown) {
    const shown = breakdown.filter(row => row.chars > 0 || row.excluded);
    if (shown.length) {
      const maxChars = Math.max(...shown.filter(r => !r.excluded).map(r => r.chars || 0), 1);
      const list = el("ul", "files ctxl");
      for (const row of shown) {
        const label = uiText(CTX_PART_KEYS[row.key] || row.key);
        const li = el("li", row.excluded ? "excluded" : null);
        if (!row.excluded) li.style.setProperty("--w", `${Math.round(100 * (row.chars || 0) / maxChars)}%`);
        const head = el("div", "ctx-row-head");
        head.append(el("span", "ctx-lbl", label));
        head.append(el("span", "num", row.excluded
          ? uiText("ctx_excluded_badge")
          : uiText("ctx_tokens_short", { tokens: kfmt(row.tokens != null ? row.tokens : Math.round((row.chars || 0) / 4)) })));
        if (row.removable) {
          const btn = el("button", "ctx-row-toggle", row.excluded ? uiText("ctx_restore_part") : uiText("ctx_remove_part"));
          btn.type = "button";
          btn.dataset.k = `ctx:${row.key}`;
          btn.setAttribute("aria-pressed", String(!row.excluded));
          btn.setAttribute("aria-label", row.excluded ? uiText("ctx_restore_hint", { label }) : uiText("ctx_remove_hint", { label }));
          btn.onclick = () => toggleContextPart(row.key);
          head.append(btn);
        }
        li.append(head);
        list.append(li);
      }
      p.append(list);
    }
  } else {
    const rows = Object.entries(contextResult.capas).filter(([, n]) => n > 0);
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
  }
  const mentions = Array.isArray(contextResult.mentions) ? contextResult.mentions : [];
  if (mentions.length) {
    p.append(el("h3", null, uiText("ctx_mention_header")));
    const mlist = el("ul", "ctx-mentions");
    for (const m of mentions) {
      const li = el("li", m.error ? "err" : null);
      if (m.error) li.append(el("span", null, m.error));
      else if (m.empty) li.append(el("span", null, uiText("mention_empty", { raw: m.raw })));
      else li.append(el("span", null, m.raw), el("span", "num", uiText("ctx_tokens_short", { tokens: kfmt(m.tokens || 0) })));
      mlist.append(li);
    }
    p.append(mlist);
  }
  const ests = contextResult.estimates || [];
  p.append(el("h3", null, uiText("cost_est_heading")));
  if (!ests.length) {
    p.append(el("p", "muted", uiText("cost_est_empty")));
  } else {
    const elist = el("ul", "est-list");
    for (const row of ests) {
      const li = el("li");
      li.append(el("span", "est-nm", nice(row.provider)), el("span", "est-dt", estimateLine(row)));
      elist.append(li);
    }
    p.append(elist);
    const paidMeasured = ests.filter(r => r.commercial && r.total != null);
    if (paidMeasured.length > 1) {
      const sum = paidMeasured.reduce((acc, r) => acc + r.total, 0);
      p.append(el("p", "note", uiText("cost_est_total_paid", { total: kfmt(sum) })));
    }
  }
  if (contextResult.compaction) p.append(el("p", "muted", compactSavings(contextResult.compaction)));
  if (contextResult.turnos_plegados) p.append(el("p", "muted",
    uiText("context_folded_turns", { count: contextResult.turnos_plegados })));
  if (contextResult.plegado_estimado) p.append(el("p", "muted",
    uiText("context_estimated_summary")));
  if (editing) p.append(el("p", "muted", uiText("context_editing_branch")));
  const sh = contextResult.savings_hint;
  if (sh && sh.reason === "short_simple") {
    p.append(el("p", "note", uiText("savings_hint_light")));
  } else if (sh && sh.reason === "heavy_context") {
    p.append(el("p", "note", uiText("savings_hint_heavy")));
  }
  const rt = contextResult.routing;
  if (rt && Array.isArray(rt.reasons) && rt.reasons.length) {
    const det = el("details", "route-explain");
    const chosenTxt = rt.chosen && rt.chosen.length
      ? uiText("routing_chosen_summary", { provider: rt.chosen.map(nice).join(", ") })
      : uiText("routing_none_summary");
    det.append(el("summary", null, chosenTxt));
    const rl = el("ul", "route-reasons");
    for (const r of rt.reasons) rl.append(el("li", null, String(r)));
    det.append(rl);
    p.append(det);
  }
  const lt = contextResult.layer_turns || {};
  const litIds = Array.isArray(lt.literal) ? lt.literal : [];
  const retIds = Array.isArray(lt.retrieved) ? lt.retrieved : [];
  if (litIds.length || retIds.length) {
    const ldet = el("details", "route-explain");
    ldet.append(el("summary", null, uiText("layer_turns_summary", { literal: litIds.length, retrieved: retIds.length })));
    const addTurnGroup = (label, ids) => {
      if (!ids.length) return;
      const row = el("div", "layer-turns-row");
      row.append(el("span", "muted", label), " ");
      for (const id of ids) {
        const jb = ghostBtn(String(id), () => {
          const node = document.querySelector(`[data-tid="${id}"]`);
          if (node && node.scrollIntoView) node.scrollIntoView({ block: "center" });
        }, `lt:${id}`);
        row.append(jb, " ");
      }
      ldet.append(row);
    };
    addTurnGroup(uiText("layer_turns_literal"), litIds);
    addTurnGroup(uiText("layer_turns_retrieved"), retIds);
    p.append(ldet);
  }
  renderProjectNotes(p);
}
let notesQuery = "";
function renderProjectNotes(p) {
  const box = el("div", "notes-panel");
  box.append(el("h4", "msub", uiText("notes_panel_title")));
  const budgetRow = el("div", "notes-add");
  const budgetLbl = el("span", "muted", uiText("memory_budget_label"));
  const budgetSel = el("select", "notes-kind");
  budgetSel.setAttribute("aria-label", uiText("memory_budget_label"));
  const curBudget = Number((contextResult && contextResult.memory_budget) || 1500);
  for (const [val, key] of [[800, "memory_budget_lean"], [1500, "memory_budget_std"], [3000, "memory_budget_rich"], [6000, "memory_budget_deep"]]) {
    const opt = el("option", null, uiText(key));
    opt.value = String(val);
    if (curBudget === val) opt.selected = true;
    budgetSel.append(opt);
  }
  budgetSel.onchange = async () => {
    const [code, res] = await api("/api/memory", {
      action: "budget", project: view.project || "general", memory_budget: Number(budgetSel.value),
    });
    if (code !== 200) { showErr(res); return; }
    contextKey = undefined;
    scheduleContext();
    say(uiText("memory_budget_saved", { chars: res.memory_budget }));
  };
  budgetRow.append(budgetLbl, budgetSel);
  box.append(budgetRow);
  const search = el("input", "notes-search");
  search.type = "search";
  search.value = notesQuery;
  search.placeholder = uiText("notes_search_placeholder");
  search.setAttribute("aria-label", uiText("notes_search_placeholder"));
  const list = el("ul", "notes-list");
  const draw = () => {
    list.textContent = "";
    const q = notesQuery.trim().toLowerCase();
    const proj = view.project || "general";
    const rows = (S?.notes || []).filter(n => {
      if (n.project && n.project !== proj && n.project !== "global") return false;
      if (!q) return true;
      return String(n.text || "").toLowerCase().includes(q) || String(n.kind || "").toLowerCase().includes(q);
    });
    if (!rows.length) {
      list.append(el("li", "muted", uiText("notes_empty")));
      return;
    }
    for (const n of rows.slice(0, 20)) {
      const li = el("li", "note-row");
      const meta = el("div", "note-body");
      meta.append(el("span", "tag", NOTE_KINDS.includes(n.kind) ? noteKind(n.kind) : String(n.kind || "")), " ", el("span", null, String(n.text || "")));
      const closeBtn = ghostBtn(uiText("notes_close_btn"), async () => {
        const [code, res] = await api("/api/memory", { action: "close", id: n.id });
        if (code !== 200) { showErr(res); return; }
        await refresh();
      }, `nt:close:${n.id}`);
      li.append(meta, closeBtn);
      list.append(li);
    }
  };
  search.oninput = () => { notesQuery = search.value; draw(); };
  const addRow = el("div", "notes-add");
  const kindSel = el("select", "notes-kind");
  kindSel.setAttribute("aria-label", uiText("notes_kind_label"));
  for (const k of NOTE_KINDS) {
    const o = el("option", null, noteKind(k)); o.value = k; kindSel.append(o);
  }
  const addIn = el("input", "notes-in");
  addIn.type = "text";
  addIn.placeholder = uiText("notes_add_placeholder");
  addIn.setAttribute("aria-label", uiText("notes_add_placeholder"));
  const addBtn = ghostBtn(uiText("notes_add_btn"), async () => {
    const txt = addIn.value.trim();
    if (!txt) return;
    const [code, res] = await api("/api/memory", { action: "add", kind: kindSel.value, text: txt, project: view.project || "general" });
    if (code !== 200) { showErr(res); return; }
    addIn.value = "";
    await refresh();
  }, "nt:add");
  addRow.append(kindSel, addIn, addBtn);
  draw();
  box.append(search, list, addRow);
  p.append(box);
}
/* Threads: what each model did in this chat. Clicking a voice opens them with that model selected. */
let threadWho = null;
const thrOpen = {};                     // what you opened or closed in the threads survives a refresh
const openThreads = who => { threadWho = who || null; openPanel("hilos"); };
function threadsOf() {
  const pl = planOf(turns), stepOf = {}, out = [];
  if (pl) for (const s of pl.steps) if (s.task) stepOf[s.task.id] = s.n;
  for (const t of turns) for (const a of t.attempts) out.push({ t, a, step: stepOf[t.id] });
  return out;
}
function panelThreads(p) {
  if (view.kind !== "chat") { p.append(el("h2", null, uiText("threads")), el("p", "lead", uiText("threads_open_chat"))); return; }
  const all = threadsOf(), who = [...new Set(all.map(x => x.a.provider))];
  const crew = crewOf(view.project);
  for (const n of [crew.cadena[0], ...crew.ejecutores]) if (n && !who.includes(n)) who.push(n);
  if (threadWho && !who.includes(threadWho)) who.unshift(threadWho);
  p.append(el("h2", null, uiText("threads")), el("p", "lead", uiText("threads_lead")));
  const chips = el("div", "tchips");
  const chip = (n, label) => { const b = el("button", "chip"); b.type = "button"; b.dataset.k = "th:" + (n || "*");
    b.setAttribute("aria-pressed", String(threadWho === n)); b.append(label);
    const k = all.filter(x => !n || x.a.provider === n).length; if (k) b.append(el("span", "ord", String(k)));
    b.onclick = () => { threadWho = n; renderPanel(); }; return b; };
  chips.append(chip(null, uiText("all"))); for (const n of who) chips.append(chip(n, nice(n)));
  p.append(chips);
  if (!threadWho && all.length) {                  // the chat summary (what the clef opens)
    const tk = tokens(all.map(x => x.a)), secs = all.reduce((n, x) => n + (x.a.duration_s || 0), 0);
    const by = {}; for (const x of all) by[x.a.provider] = (by[x.a.provider] || 0) + 1;
    const sum = el("div", "csum");
    sum.append(el("div", null, `${uiText(turns.length === 1 ? "turns_one" : "turns_other", { count: turns.length })}, ${uiText(all.length === 1 ? "answers_one" : "answers_other", { count: all.length })}`),
      el("div", null, `${tk ? uiText("tokens_count", { count: kfmt(tk) }) : uiText("no_measured_tokens")}${secs ? uiText("work_duration_suffix", { duration: dur(secs) }) : ""}`),
      el("div", "muted", Object.entries(by).map(([n, k]) => `${nice(n)} ${k}`).join(" · ")));
    const acts = el("div", "acts-row");
    acts.append(mainBtn(uiText("export"), () => exportChat(), "", "cs:exp"), mainBtn(uiText("project"), async () => openHome(view.project), "", "cs:home"));
    p.append(sum, acts);
  }
  if (threadWho) {                                 // the model card: role, quota, and what can be done with it
    const pr = S.providers.find(q => q.name === threadWho) || { name: threadWho }, r = remaining(pr), card = el("div", "who");
    const role = threadWho === crew.cadena[0] ? uiText("role_orchestrates_project") : crew.cadena.includes(threadWho) ? uiText("role_relay_n", { index: crew.cadena.indexOf(threadWho) })
      : crew.ejecutores.includes(threadWho) ? uiText("role_executes_project") : pr.commercial === false ? uiText("local_no_quota") : uiText("role_not_in_crew");
    const d = el("div", "dial" + (isLow(r) ? " low" : "")); d.append(moonSvg(pr.commercial === false ? null : r), el("b", null, pr.commercial === false ? uiText("free") : r == null ? "—" : pct(r)));
    const info = el("div"); voiced(card, threadWho); info.append(el("div", "nm", nice(threadWho)), el("div", "w", role));
    const w0 = (pr.windows || [])[0]; if (w0) info.append(el("div", "w", windowText(w0)));
    card.append(d, info); p.append(card);
    const acts = el("div", "acts-row");
    if (threadWho !== crew.cadena[0] && (settingsCache[view.project] || {}).proveedores?.includes(threadWho))
      acts.append(mainBtn(uiText("make_orchestrator"), () => setOrch(view.project, threadWho), "", "th:orq"));
    acts.append(mainBtn(uiText("answer_next"), async () => { picked = [threadWho]; paintModels(); $("prompt").focus();
      say(uiText("next_message_by", { provider: nice(threadWho) })); }, "", "th:pick"));
    p.append(acts);
  }
  const rows = all.filter(x => !threadWho || x.a.provider === threadWho).reverse();
  if (!rows.length) { p.append(el("p", "muted", threadWho ? uiText("provider_no_work_yet", { provider: nice(threadWho) }) : uiText("chat_no_answers_yet"))); return; }
  const list = el("div", "threads");
  for (const { t, a, step } of rows) {
    const it = el("details", "thr " + (LIVE.includes(a.status) ? "on" : DONE.includes(a.status) ? "ok" : "bad")); voiced(it, a.provider);
    const sm = el("summary");
    const what = t.kind === "plan" ? uiText("voice_planned") : step ? uiText("step_n", { step }) : t.kind === "agent" ? uiText("kind_agent") : uiText("kind_answer");
    const st = LIVE.includes(a.status) ? uiText("working") : DONE.includes(a.status) ? "" : QUOTA.includes(a.status) ? uiText("out_of_quota") : a.status === "cancelled" ? uiText("stopped") : uiText("failed_short");
    sm.append(el("span", "when", hhmm(t.created_at)), el("span", "nm", threadWho ? what : `${nice(a.provider)}, ${what}`));
    if (st) sm.append(el("span", "st", st));
    const tok = tokens([a]); if (tok) sm.append(el("span", "tk", kfmt(tok)));
    it.append(sm);
    const body = el("div", "tb");
    body.append(el("p", "q", t.objective || ""));
    const text = LIVE.includes(a.status) ? (liveText[a.id] || uiText("thinking")) : a.output || failHelp(a.error_class) || (a.error ? `${a.error_class || uiText("error_generic")}: ${a.error.slice(0, 400)}` : uiText("no_text"));
    const answer = answerEl(text, false, `thread:${a.id}`);
    if (text.length > 1600 && !answer.querySelector(".code-fold")) {
      const detail = el("details", "thread-answer"), heading = el("summary", null, uiText("full_answer"));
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
    if (t.kind === "agent") body.append(ghostBtn(uiText("review_changes"), () => openComparison(t.id), `td:${a.id}`));
    const go = ghostBtn(uiText("go_to_turn"), async () => { const n = document.querySelector(`[data-tid="${t.id}"]`); if (n) n.scrollIntoView({ block: "center" }); }, `tg:${a.id}`);
    body.append(go); it.append(body);
    it.open = thrOpen[a.id] ?? (rows.length === 1 || (a.id === rows[0].a.id && !!threadWho));
    it.ontoggle = () => { thrOpen[a.id] = it.open; };
    list.append(it);
  }
  p.append(list);
}
function panelPlan(p) {
  const pl = view.kind === "chat" ? planOf(turns) : null;
  if (!pl) { p.append(el("h2", null, uiText("no_plan")), el("p", "lead", uiText("no_plan_lead"))); return; }
  const t = pl.task, n = pl.steps.length, on = pl.steps.findIndex(s => s.state === "on");
  p.append(el("h2", null, t.objective.length > 90 ? t.objective.slice(0, 88) + "…" : t.objective));
  const stepSummary = on >= 0 ? uiText("step_of_total", { step: on + 1, total: n })
    : pl.steps.every(s => !s.valido || s.state === "ok") ? uiText("finished_cap")
    : uiText(n === 1 ? "steps_count_one" : "steps_count_other", { count: n });
  p.append(el("p", "lead", pl.live ? uiText("plan_preparing_lead") : !n ? uiText("plan_no_steps_lead")
    : pl.approvedAt ? uiText("plan_summary_approved", { summary: stepSummary, time: hhmm(pl.approvedAt) })
    : uiText("plan_steps_pending", { steps: uiText(n === 1 ? "steps_count_one" : "steps_count_other", { count: n }) })));
  if (pl.live) {
    const a = t.attempts[t.attempts.length - 1] || {};
    p.append(progressBar({
      provider: nice((t.orq || {}).orquestador || a.provider),
      aid: a.id || "",
      tid: t.id,
      start: startOf(a) || t.created_at,
      status: a.status || t.status,
      text: (a.id && liveText[a.id]) || "",
      streaming: a.id ? isStreaming(a) : true,
      kind: "plan",
    }));
    const sb = mainBtn(uiText("stop_plan"), () => cancel(t.id), "stop", "pp:detener");
    sb.style.width = "100%";
    p.append(sb);
    return;
  }
  const ol = el("ol", "track");
  const stepResults = new Map(((t.orq || {}).step_results || []).map(r => [r.step, r]));
  pl.steps.forEach((s, i) => {
    const li = el("li", s.state === "wait" ? "" : s.state), x = el("div");
    let m = nice(s.ejecutor);
    if (!s.valido) m = uiText("step_invalid", { reason: s.motivo || "?" });
    else if (s.state === "ok") { const a = s.task.attempts || (S.attempts.filter(y => y.task_id === s.task.id));
      m += `, ${[uiText("tokens_count", { count: kfmt(tokens(a)) }), dur(a.reduce((k, y) => k + (y.duration_s || 0), 0))].filter(Boolean).join(", ")}`; }
    else if (s.state === "on") m += `, ${uiText("working_since", { time: hhmm(s.task.created_at) })}`;
    const sr = stepResults.get(s.n);
    if (sr && sr.summary_chars) m += ` · ${uiText("plan_handoff_badge", { chars: sr.summary_chars })}`;
    if (s.state === "bad" && s.valido) m += `, ${uiText("failed_short")}`;
    else if (s.state === "wait") m += `, ${uiText("waiting")}`;
    x.append(el("div", "t", s.tarea || uiText("no_task_label")), el("div", "m", m));
    if (s.state === "on" && s.task) {
      const sa = (s.task.attempts && s.task.attempts[s.task.attempts.length - 1]) || {};
      x.append(progressBar({
        provider: nice(sa.provider || s.ejecutor),
        aid: sa.id || "",
        tid: s.task.id,
        start: startOf(sa) || s.task.created_at,
        status: sa.status || s.task.status,
        text: (sa.id && liveText[sa.id]) || "",
        streaming: sa.id ? isStreaming(sa) : true,
        step: s.n || i + 1,
        total: n,
        kind: "ask",
        compact: true,
      }));
    }
    li.append(el("span", "dot", String(s.n || i + 1)), x); ol.append(li);
  });
  p.append(ol);
  if (!pl.approvedAt && pl.valid) p.append(mainBtn(uiText("approve_and_run"), () => approvePlan(t.id), "go", "pp:aprobar"));
  else {
    const resume = planResumeTargets(pl);
    if (resume) p.append(mainBtn(resume.label, () => resumePlan(t.id, resume.steps), "go", "pp:resume"));
  }
  const live = pl.steps.filter(s => s.state === "on");
  if (live.length) { const b = mainBtn(uiText("stop_plan"), async () => { for (const s of live) await cancel(s.task.id); }, "stop", "pp:detener"); b.style.width = "100%"; p.append(b); }
}
async function loadChanges(tid) {
  if (changesCache[tid] && (changesCache[tid].loading || changesCache[tid].files)) return;
  changesCache[tid] = { loading: true };
  try {
    const [code, d] = await Review.fetchChanges(tid);
    changesCache[tid] = code === 200 ? d : { error: d.error || uiText("error_generic"), files: [] };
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
        keepFocus(p, () => p.replaceChildren(el("h2", null, uiText("proposed_changes")),
          el("p", "lead", uiText("from_provider_answer", { provider: nice(a.provider) })), list));
        return;
      }
    }
    p.replaceChildren(el("h2", null, uiText("no_changes")), el("p", "lead", uiText("review_before_applying")));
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
  label.append(`${uiText(files.length === 1 ? "files_count_one" : "files_count_other", { count: files.length })} `, changeDelta(plus, minus));
  const ul = el("ul", "files");
  for (const f of files) {
    const li = el("li");
    li.append(el("span", null, f.path), f.binary ? el("span", "delta", uiText("binary")) : changeDelta(f.plus || 0, f.minus || 0));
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
  if (isNaN(t)) return w.left ? uiText("resets_in", { left: w.left }) : "";
  const d = new Date(t), h = (t - Date.now()) / 36e5;
  if (h < 20) return uiText("resets_at_time", { time: d.toLocaleTimeString(globalThis.chorastraLocale.language, { hour: "2-digit", minute: "2-digit" }) });
  return uiText("resets_on_day", { day: d.toLocaleDateString(globalThis.chorastraLocale.language, { weekday: "long" }) });
}
const NOTE_KINDS = ["decision", "next", "blocker", "evidence", "objective", "rule"];
const noteKind = kind => uiText(`note_kind_${kind === "objective" ? "goal" : kind}`);
const windowName = w => w.window === "semanal" ? uiText("window_weekly") : /5/.test(w.window) ? uiText("window_five_hours") : w.window;
function windowRow(w) {                 // one plan window: name, bar, what is left, and when it renews
  const r = Math.round(w.remaining), row = el("div", "qwin" + (isLow(r) ? " low" : "")), bar = el("i");
  const name = windowName(w);
  bar.style.width = `${Math.max(0, Math.min(100, r))}%`;
  const track = el("span", "qbar"); track.append(bar);
  if (w.pace?.even < 100) {               // where an even pace would be now: a bar short of the mark is being used fast
    const mark = el("em"); mark.style.left = `${w.pace.even}%`; track.append(mark); track.title = uiText("pace_mark");
  }
  row.append(el("span", "qn", name), el("b", null, pct(r)), track, el("small", null, r >= 100 ? "" : backAt(w)));
  const pace = paceText(w);
  if (pace) row.append(el("small", w.pace.out_at ? "warn" : null, pace));
  return row;
}
function windowText(w) {
  const name = windowName(w);
  const r = Math.round(w.remaining), back = r >= 100 ? "" : backAt(w);
  return `${r >= 100 ? uiText("window_full", { name }) : uiText("window_remaining", { name, remaining: r })}${back ? `, ${back}` : ""}`;
}
let metricsDays = 7;
const metricsCache = {};
let metricsSeq = 0;
async function loadMetrics(days, force) {
  const key = `${days}:${S?.seq || 0}`;
  if (!force && metricsCache[key]) return metricsCache[key];
  const my = ++metricsSeq;
  const [code, data] = await api("/api/metrics?days=" + encodeURIComponent(days));
  if (my !== metricsSeq) return null;
  const res = code === 200 ? data : { error: data.error || uiText("metrics_failed") };
  metricsCache[key] = res;
  paintMetrics();
  return res;
}
function paintMetrics() {
  const box = $("metricsBox");
  if (!box) return;
  box.textContent = "";
  const key = `${metricsDays}:${S?.seq || 0}`;
  const m = metricsCache[key];
  if (!m) {
    box.append(el("p", "muted", uiText("metrics_loading")));
    return;
  }
  if (m.error) {
    const err = el("p", "note", m.error);
    err.classList.add("err");
    box.append(err);
    return;
  }
  const q = m.quality || {}, bal = m.balance || {};
  if (!q.real_tasks && !(m.providers || []).length && !(m.fixed_costs || []).length) {
    box.append(emptyState("i-panel", uiText("metrics_empty", { days: m.days }), uiText("welcome_start_chat")));
    return;
  }
  const grid = el("div", "mgrid");
  const card = (label, value, sub) => {
    const c = el("div", "mcard");
    c.append(el("span", "mk", label), el("span", "mv", value));
    if (sub) c.append(el("span", "ms", sub));
    return c;
  };
  grid.append(
    card(
      uiText("metrics_accepted_rate"),
      q.accept_rate_pct != null ? pct(q.accept_rate_pct) : "—",
      q.judged ? uiText("metrics_reviewed", { accepted: q.accepted, judged: q.judged }) : uiText("metrics_no_verdicts"),
    ),
    card(
      uiText("metrics_local_share"),
      bal.local_share_pct != null ? pct(bal.local_share_pct) : "—",
      uiText("metrics_local_vs_paid", { local: bal.local_calls || 0, paid: bal.paid_calls || 0 }),
    ),
    card(
      uiText("metrics_paid_tokens"),
      kfmt(q.commercial_in_total || 0),
      q.commercial_in_per_accepted != null ? uiText("metrics_per_accepted", { tokens: kfmt(q.commercial_in_per_accepted) }) : "",
    ),
    card(
      uiText("metrics_tasks"),
      String(q.real_tasks || 0),
      q.unreviewed ? uiText("metrics_unreviewed", { count: q.unreviewed }) : "",
    ),
  );
  const cs = m.context_savings || {};
  if (q.accepted_per_100k != null) {
    grid.append(card(
      uiText("metrics_efficiency"),
      String(q.accepted_per_100k),
      uiText("metrics_efficiency_sub"),
    ));
  }
  if (cs.tasks) {
    grid.append(card(
      uiText("metrics_ctx_saved"),
      `~${kfmt(cs.saved_tokens_est || 0)}`,
      uiText("metrics_ctx_saved_sub", { count: cs.tasks }),
    ));
  }
  box.append(grid);
  if (bal.local_share_pct != null) {
    const bar = el("div", "splitbar");
    const locSeg = el("span", "loc"), paidSeg = el("span", "paid");
    locSeg.style.width = `${bal.local_share_pct}%`;
    paidSeg.style.width = `${100 - bal.local_share_pct}%`;
    bar.append(locSeg, paidSeg);
    bar.title = uiText("metrics_local_vs_paid", { local: bal.local_calls || 0, paid: bal.paid_calls || 0 });
    box.append(bar);
  }
  if ((m.providers || []).length) {
    box.append(el("h4", "msub", uiText("metrics_by_provider")));
    const ul = el("ul", "files ctxl");
    const maxTok = Math.max(1, ...m.providers.map(r => r.total_tokens || 0));
    for (const r of m.providers) {
      const li = el("li");
      li.style.setProperty("--w", `${Math.round(100 * (r.total_tokens || 0) / maxTok)}%`);
      const calls = uiText(r.attempts === 1 ? "metrics_calls_one" : "metrics_calls_other", { count: r.attempts });
      const kind = uiText(r.commercial ? "metrics_kind_paid" : "metrics_kind_local");
      li.append(
        el("span", null, nice(r.name)),
        el("span", "num", kfmt(r.total_tokens || 0)),
        el("span", "m", uiText("metrics_provider_row", { calls, tokens: kfmt(r.total_tokens || 0), kind })),
      );
      ul.append(li);
    }
    box.append(ul);
  }
  if ((m.modes || []).length) {
    box.append(el("h4", "msub", uiText("metrics_by_mode")));
    const ul = el("ul", "est-list");
    for (const r of m.modes) {
      const li = el("li");
      const calls = uiText(r.n === 1 ? "metrics_calls_one" : "metrics_calls_other", { count: r.n });
      li.append(
        el("span", "est-nm", `${r.mode_label} · ${nice(r.provider)}`),
        el("span", "est-dt", uiText("metrics_mode_row", { calls, med: kfmt(r.input_median || 0), out: kfmt(r.output_sum || 0) })),
      );
      ul.append(li);
    }
    box.append(ul);
  }
  if ((m.fixed_costs || []).length) {
    box.append(el("h4", "msub", uiText("metrics_fixed_cost")));
    const ul = el("ul", "est-list");
    for (const fc of m.fixed_costs) {
      const li = el("li");
      li.append(
        el("span", "est-nm", nice(fc.provider)),
        el("span", "est-dt", uiText("metrics_fixed_row", { tokens: kfmt(fc.tokens), count: fc.n })),
      );
      ul.append(li);
    }
    box.append(ul);
  }
}
function switchComposerProvider(name) {
  picked = [name];
  paintModels();
  say(uiText("quota_switched_say", { provider: nice(name) }));
}
const accessHelp = x => x.access ? uiText(`access_${x.access}_help`) : "";
function panelQuotas(p) {
  p.append(el("h2", null, uiText("quotas")));
  const loc = installed().filter(x => !x.commercial);
  const comms = commercial();
  const hasReadings = comms.some(provider => provider.windows?.length);
  if (!hasReadings) p.append(emptyState("i-gear", uiText("no_official_quota"), uiText("refresh_note_codex_agy")));
  if (S.policy && S.policy.allow_commercial === false) {
    const g = el("div", "qguide");
    g.append(el("div", "qt", uiText("quota_paid_off_note")));
    const acts = el("div", "qacts");
    const sb = el("button", "chip", uiText("setup_guide"));
    sb.type = "button";
    sb.dataset.k = "pq:setup";
    sb.onclick = () => { closePanel(); openWelcome(view.project); };
    acts.append(sb);
    g.append(acts);
    p.append(g);
  }
  const list = el("div", "qlist"), asked = new Set();
  for (const x of comms) {
    const r = remaining(x), q = el("div", "qitem"), d = el("div", "dial");
    if (isLow(r)) d.classList.add("low");
    voiced(q, x.name);
    d.append(moonSvg(r), el("b", null, r == null ? "—" : pct(r)));
    const info = el("div"); info.append(el("div", "nm", nice(x.name)));
    const ages = (x.windows || []).map(win => win.age_min).filter(Number.isFinite);
    if ((x.windows || []).length) info.append(...x.windows.map(windowRow));
    else info.append(el("div", "w", accessHelp(x) || uiText("no_official_quota")));
    if (ages.length) info.append(el("div", "w age", uiText("quota_read_age", { when: ago(Date.now() / 1000 - Math.max(...ages) * 60) })));
    const account = x.name === "agy-claude" ? "agy" : x.name;
    const auto = ((S.cuotas_auto || {}).lecturas || {})[account];
    if (auto && !auto.ok && !x.access) { const f = el("div", "w", uiText("quota_auto_failed", { reason: auto.error })); f.classList.add("warn"); info.append(f); }
    const u = (S.usage7d || {})[x.name] || {};
    q.title = uiText("usage_week_calls", { count: u.attempts || 0 }) + (x.fixed ? uiText("fixed_tokens_per_call", { tokens: kfmt(x.fixed.tokens) }) : "");

    if (x.confirmed === false && !x.access && !asked.has(account)) {      // two providers may share one account: ask once
      asked.add(account);
      const warn = el("div", "w", uiText("account_unconfirmed"));
      warn.classList.add("warn");
      info.append(warn);
      const g = el("div", "qguide");
      g.append(el("div", "qt", uiText("quota_confirm_account_help")));
      const acts = el("div", "qacts");
      for (const [val, labelKey] of [["personal", "quota_label_personal"], ["work", "quota_label_work"]]) {
        const cb = el("button", "chip", uiText(labelKey));
        cb.type = "button";
        cb.dataset.k = `pq:acc:${x.name}:${val}`;
        cb.onclick = () => run("account", { provider: account, label: val }, () => {
          say(uiText("quota_account_confirmed_say", { provider: nice(x.name), label: uiText(labelKey) }));
        });
        acts.append(cb);
      }
      const ob = el("button", "chip", uiText("quota_label_other"));
      ob.type = "button";
      ob.dataset.k = `pq:acc:${x.name}:other`;
      ob.onclick = () => Palette.open({ command: "account", onSuccess: refresh, args: { provider: account } });
      acts.append(ob);
      g.append(acts);
      info.append(g);
    }

    const isLimited = (r != null && r <= 0) || (x.windows || []).some(win => win.remaining <= 0);
    if (isLimited || x.reserve) {
      if (!isLimited && x.confirmed !== false) {
        const warn = el("div", "w", uiText("reserve_only_requested"));
        warn.classList.add("warn");
        info.append(warn);
      }
      const g = el("div", "qguide");
      g.append(el("div", "qt", uiText(isLimited ? "quota_limited_title" : "quota_reserve_title")));
      const limWin = (x.windows || []).find(win => win.remaining <= 0) || (x.windows || []).find(win => win.remaining <= 5);
      const resetWhen = limWin ? backAt(limWin) : "";
      if (resetWhen) g.append(el("div", "w", uiText("quota_resets_hint", { when: resetWhen })));
      const acts = el("div", "qacts");
      const altPaid = comms.find(o => o.name !== x.name && o.installed && !o.reserve
        && o.confirmed !== false && !o.quota_needs_confirmation && (remaining(o) == null || remaining(o) > 10));
      if (altPaid) {
        const sb = el("button", "chip", uiText("quota_switch_to", { provider: nice(altPaid.name) }));
        sb.type = "button";
        sb.dataset.k = `pq:sw:${x.name}:${altPaid.name}`;
        sb.onclick = () => switchComposerProvider(altPaid.name);
        acts.append(sb);
      }
      if (loc.length) {
        const lb = el("button", "chip", uiText("quota_use_local", { provider: nice(loc[0].name) }));
        lb.type = "button";
        lb.dataset.k = `pq:loc:${x.name}`;
        lb.onclick = () => switchComposerProvider(loc[0].name);
        acts.append(lb);
      } else {
        const sb = el("button", "chip", uiText("quota_setup_local"));
        sb.type = "button";
        sb.dataset.k = `pq:setup:${x.name}`;
        sb.onclick = () => { closePanel(); openWelcome(view.project); };
        acts.append(sb);
      }
      g.append(acts);
      info.append(g);
    }

    if (x.name === "claude") {
      if (x.quota_needs_confirmation) { const cw = el("div", "w", uiText("claude_quota_unconfirmed")); cw.classList.add("warn"); info.append(cw); }
      if (!auto?.ok) info.append(ghostBtn(uiText(x.quota_needs_confirmation ? "quota_update_claude" : "fix_quota"), () => Palette.open({
          command: "quota-set", onSuccess: refresh,
          args: { provider: "claude", window: "Weekly Limit Remaining" },
        }), "pq:claude"));
    }
    q.append(d, info); list.append(q);
  }
  if (loc.length) {
    const q = el("div", "qitem"), d = el("div", "dial");
    d.append(moonSvg(null), el("b", null, uiText("free")));
    const info = el("div"); info.append(el("div", "nm", uiText("local_title")), el("div", "w", uiText("local_list_no_quota", { providers: loc.map(x => nice(x.name)).join(", ") })));
    q.append(d, info); list.append(q);
  }
  p.append(list);
  if (!loc.length) p.append(emptyState("i-proj", uiText("cli_local_models_empty"), uiText("quota_setup_local")));
  const b = mainBtn(uiText("check_now"), async () => {
    b.disabled = true; b.textContent = uiText("reading");
    try {
      const [st, r] = await api("/api/run", { id: "models", args: { refresh: true } });
      const warnings = (r.out || "").split("\n").filter(line => line.startsWith("aviso:") || line.startsWith("warning:"));
      if (st !== 200 || !r.ok) showErr(r.error ? r : {error: (r.out || "").split("\n").slice(-2).join(" ") || uiText("quota_read_failed")});
      else if (warnings.length) say(warnings.join(" · "), true);
      await refresh();
    } catch (e) { showErr({ error: String(e.message || e) }); }
    finally { b.disabled = false; b.textContent = uiText("check_now"); }
  }, "", "pq:leer");
  b.style.width = "100%"; b.style.marginTop = "18px"; p.append(b, el("p", "w note-c", uiText("refresh_note_codex_agy")));

  const mHead = el("div", "mhead"), mSeg = el("div", "seg");
  mHead.append(el("h3", null, uiText("metrics_heading")));
  for (const [days, key] of [[7, "metrics_7d"], [30, "metrics_30d"]]) {
    const tb = el("button", null, uiText(key));
    tb.type = "button";
    tb.dataset.k = `pq:days:${days}`;
    tb.setAttribute("aria-pressed", String(metricsDays === days));
    tb.onclick = () => {
      if (metricsDays === days) return;
      metricsDays = days;
      renderPanel();
    };
    mSeg.append(tb);
  }
  mHead.append(mSeg);
  const mBox = el("div");
  mBox.id = "metricsBox";
  p.append(mHead, mBox);
  paintMetrics();
  loadMetrics(metricsDays, false);
}

