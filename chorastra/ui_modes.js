"use strict";
/* Council, Plan, and Agent turn cards extracted from ui_chat.js. */
function consilioEntry(t) {
  const live = t.attempts.some(a => LIVE.includes(a.status)), [e, b] = entry(t.created_at, "consilio");
  e.dataset.aid = t.attempts.map(a => a.id).join(",");
  const done = t.attempts.filter(a => !LIVE.includes(a.status)).length;
  b.append(byLine(live ? uiText("council_progress", { total: t.attempts.length, done }) : uiText("council_of", { total: t.attempts.length }),
    "var(--ink)", live ? elapsedEl(startOf(t.attempts[0])) : costSpan(t.attempts, orqTitle(t))));
  const grid = el("div", "cards"), avs = (t.orq || {}).attempt_verdicts || {};
  const chosen = Object.values(avs).some(v => v && v.value === "aceptada");
  if (!live && !chosen && t.attempts.some(a => a.status === "succeeded" && !avs[a.id]))     // what to do with several answers, in one line
    b.append(el("p", "chelp", uiText("council_help")));
  for (const a of t.attempts) {
    const run = LIVE.includes(a.status), ok = a.status === "succeeded", av = avs[a.id];
    const c = el("article", "card " + (run ? "on" : ok ? "ok" : "bad") + (av && av.value === "aceptada" ? " chosen" : "")); voiced(c, a.provider);
    const h = el("header"); h.append(el("span", "nm", nice(a.provider) + (a.simulated ? uiText("simulated_suffix") : "")));
    if (!run) h.append(el("span", "st", ok ? (tokens([a]) ? uiText("tokens_count", { count: kfmt(tokens([a])) }) : "")
      : QUOTA.includes(a.status) ? uiText("out_of_quota") : a.status === "cancelled" ? uiText("stopped") : uiText("failed_short")));
    const body = el("div", "cb");
    if (run) body.append(progressBar({
      provider: nice(a.provider) + (a.simulated ? uiText("simulated_suffix") : ""),
      aid: a.id,
      tid: t.id,
      start: startOf(a),
      status: a.status,
      text: liveText[a.id] || "",
      streaming: isStreaming(a),
      kind: "ask",
      compact: true,
    }));
    else if (a.output) body.append(answerEl(a.output, false, a.id));
    else body.append(failEl(a));
    c.append(h, body);
    const f = el("footer");
    if (ok && !chosen && !av) { const bb = ghostBtn(uiText("best_answer"), () => verdict(t.id, "aceptada", a.id), `${a.id}:si`);
      bb.title = uiText("best_answer_tooltip"); f.append(bb); }
    else if (av) f.append(el("span", "pick", av.value === "aceptada" ? uiText("picked_best") : uiText("discarded")));
    if (ok && a.output) {
      const ib = ghostBtn(uiText("implement_with"), () => implementWithMenu(ib, a.output), `${a.id}:impl`);
      ib.title = uiText("implement_with_hint");
      f.append(ib);
    }
    if (ok && a.output && a.output.length > 900) { const vb = ghostBtn(c.classList.contains("full") ? uiText("show_less") : uiText("show_full"),
      async () => { c.classList.toggle("full"); vb.textContent = c.classList.contains("full") ? uiText("show_less") : uiText("show_full"); }, `${a.id}:full`);
      vb.title = uiText("show_full_tooltip"); f.append(vb); }
    if (f.childNodes.length) c.append(f);
    grid.append(c);
  }
  b.append(grid);
  const okAttempts = t.attempts.filter(a => a.status === "succeeded" && a.output);
  if (!live && okAttempts.length >= 2) {
    const acts = el("div", "council-acts");
    const cmpBtn = el("button", "chip", uiText("council_compare_zero"));
    cmpBtn.type = "button";
    cmpBtn.dataset.k = `${t.id}:cmp`;
    if (cmpBtn.setAttribute) cmpBtn.setAttribute("aria-pressed", String(compareOpen.has(t.id)));
    cmpBtn.onclick = () => toggleCouncilCompare(t.id);
    const critBtn = el("button", "chip", uiText("council_critique"));
    critBtn.type = "button";
    critBtn.dataset.k = `${t.id}:crit`;
    if (critBtn.setAttribute) { critBtn.setAttribute("aria-haspopup", "true"); critBtn.setAttribute("aria-expanded", "false"); }
    critBtn.onclick = e => { e.stopPropagation(); councilFollowMenu(critBtn, t, "critique"); };
    const synthBtn = el("button", "chip", uiText("council_synthesize"));
    synthBtn.type = "button";
    synthBtn.dataset.k = `${t.id}:synth`;
    if (synthBtn.setAttribute) { synthBtn.setAttribute("aria-haspopup", "true"); synthBtn.setAttribute("aria-expanded", "false"); }
    synthBtn.onclick = e => { e.stopPropagation(); councilFollowMenu(synthBtn, t, "synthesize"); };
    acts.append(cmpBtn, critBtn, synthBtn);
    b.append(acts);
    const linked = (typeof turns !== "undefined" && Array.isArray(turns) ? turns : []).filter(x =>
      (x.parent_id === t.id || x.orq?.source_task === t.id) && (x.kind === "critique" || x.kind === "synthesize"));
    if (linked.length) {
      const linksRow = el("div", "council-acts");
      for (const lx of linked) {
        const prov = (lx.attempts && lx.attempts[0]?.provider) || "";
        const lbl = uiText(lx.kind === "critique" ? "council_linked_critique" : "council_linked_synthesis",
          { who: prov ? nice(prov) : lx.id });
        const jb = ghostBtn(lbl, () => {
          const node = document.querySelector(`[data-tid="${lx.id}"]`);
          if (node && node.scrollIntoView) node.scrollIntoView({ block: "center" });
        }, `${lx.id}:jump`);
        jb.title = uiText("go_to_turn");
        linksRow.append(jb);
      }
      b.append(linksRow);
    }
    if (compareOpen.has(t.id)) b.append(councilCompareEl(t.id));
  }
  return e;
}
const compareCache = {};
const compareOpen = new Set();
async function toggleCouncilCompare(tid) {
  if (compareOpen.has(tid)) {
    compareOpen.delete(tid);
    renderLog(false);
    return;
  }
  compareOpen.add(tid);
  if (!compareCache[tid]) {
    renderLog(false);
    const [code, data] = await api("/api/compare?task=" + encodeURIComponent(tid));
    compareCache[tid] = code === 200 ? data : { error: data.error || uiText("error_generic") };
  }
  renderLog(false);
}
function councilCompareEl(tid) {
  const box = el("div", "council-cmp"), d = compareCache[tid];
  if (!d) { box.append(el("p", "note", uiText("council_cmp_loading"))); return box; }
  if (d.error) { const err = el("p", "note", d.error); err.classList.add("err"); box.append(err); return box; }
  const summary = (d.respuestas || []).map(r => {
    const part = uiText("council_cmp_answer_row", { who: nice(r.provider), chars: r.chars });
    return r.duration_s != null ? `${part} · ${dur(r.duration_s)}` : part;
  }).join("  ·  ");
  if (summary) box.append(el("div", "cmp-row", summary));
  for (const pair of d.pares || []) {
    const pct = Math.round((pair.similitud_texto || 0) * 100);
    box.append(el("div", "cmp-sim", uiText("council_cmp_similarity", { a: nice(pair.a), b: nice(pair.b), pct })));
    const hasRefs = (pair.refs_comunes || []).length || (pair.solo_a || []).length || (pair.solo_b || []).length;
    if (!hasRefs) {
      box.append(el("div", "cmp-refs", uiText("council_cmp_no_refs")));
    } else {
      if ((pair.refs_comunes || []).length)
        box.append(el("div", "cmp-refs", uiText("council_cmp_common_refs", { refs: pair.refs_comunes.join(", ") })));
      if ((pair.solo_a || []).length)
        box.append(el("div", "cmp-refs", uiText("council_cmp_only_refs", { who: nice(pair.a), refs: pair.solo_a.join(", ") })));
      if ((pair.solo_b || []).length)
        box.append(el("div", "cmp-refs", uiText("council_cmp_only_refs", { who: nice(pair.b), refs: pair.solo_b.join(", ") })));
    }
  }
  box.append(el("p", "cmp-note", uiText("council_cmp_note")));
  return box;
}
function councilFollowMenu(anchor, t, op) {
  const dataClass = (t.orq || {}).data || "personal";
  const cands = installed().filter(p => dataClass !== "work" || !p.commercial);
  if (!cands.length) { say(uiText("council_no_providers"), true); return; }
  cands.sort((a, b) => Number(!!a.commercial) - Number(!!b.commercial) || (remaining(b) ?? 50) - (remaining(a) ?? 50));
  const items = cands.map(p => {
    const rem = p.commercial ? remaining(p) : null;
    const fixedTok = p.commercial && p.fixed?.median ? uiText("council_fixed_hint", { tokens: kfmt(p.fixed.median) }) : "";
    const baseHint = p.access ? accessText(p) : p.commercial ? (rem == null ? uiText("no_data") : pct(rem)) : uiText("free");
    const hint = fixedTok ? `${baseHint} · ${fixedTok}` : baseHint;
    return {
      label: nice(p.name),
      hint,
      fn: () => {
        const models = Array.isArray(p.models) ? p.models.filter(Boolean) : [];
        if (models.length <= 1) {
          run("follow", { tarea: t.id, op, by: p.name });
          return;
        }
        const mItems = [
          { label: uiText("council_default_model"), hint: baseHint, fn: () => run("follow", { tarea: t.id, op, by: p.name }) },
          "-",
          ...models.map(m => ({ label: m, hint: nice(p.name), fn: () => run("follow", { tarea: t.id, op, by: p.name, model: m }) })),
        ];
        ctxMenu(anchor, mItems);
      },
    };
  });
  ctxMenu(anchor, items);
}
function planEntry(t, pl) {
  const [e, b] = entry(t.created_at), a = t.attempts[t.attempts.length - 1] || {}, o = t.orq || {};
  const who = nice(o.orquestador || a.provider);
  if (LIVE.includes(t.status)) {
    b.append(byLine(uiText("who_preparing_plan", { who }), voice(o.orquestador || a.provider)));
    b.append(progressBar({
      provider: who,
      aid: a.id || "",
      tid: t.id,
      start: startOf(a),
      status: a.status || t.status,
      text: (a.id && liveText[a.id]) || "",
      streaming: a.id ? isStreaming(a) : true,
      kind: "plan",
    }));
    b.append(el("p", "muted", uiText("plan_preparing_note")));
    return e;
  }
  const pasos = (o.plan || {}).pasos || [];
  if (!pasos.length) {
    b.append(byLine(uiText("who_no_steps", { who }), "var(--bad)", costSpan(t.attempts, orqTitle(t))));
    b.append(a.output ? answerEl(a.output, false, a.id) : failEl(a));
    return e;
  }
  b.append(byLine(uiText("who_proposes_plan", { who }), voice(o.orquestador || a.provider), costSpan(t.attempts, orqTitle(t))));
  const ol = el("ol", "steps");
  const stepResults = new Map((o.step_results || []).map(r => [r.step, r]));
  const canPickSteps = Boolean(pl && !pl.approvedAt && pl.valid);
  const validNums = pl ? pl.steps.filter(x => x.valido).map(x => x.n) : [];
  const chosenSteps = canPickSteps ? selectedPlanSteps(t.id, validNums) : null;
  let approveBtn = null;
  const syncApproveLabel = () => {
    if (!approveBtn || !chosenSteps) return;
    const count = validNums.filter(num => chosenSteps.has(num)).length;
    approveBtn.disabled = count === 0;
    approveBtn.textContent = count === validNums.length
      ? uiText("approve_and_run")
      : uiText("plan_approve_selected", { count });
  };
  for (const s of (pl ? pl.steps : pasos.map(p => ({ ...p, state: p.valido ? "wait" : "bad" })))) {
    const li = el("li", s.state === "wait" ? "" : s.state, "");
    if (s.valido) voiced(li, s.ejecutor);
    if (canPickSteps && s.valido && chosenSteps) {
      const cb = el("input");
      cb.type = "checkbox";
      cb.checked = chosenSteps.has(s.n);
      cb.setAttribute("aria-label", s.tarea || uiText("no_task_label"));
      cb.onchange = () => {
        if (cb.checked) chosenSteps.add(s.n);
        else chosenSteps.delete(s.n);
        syncApproveLabel();
      };
      li.append(cb, " ");
    }
    const textSpan = el("span", "step-txt", s.tarea || uiText("no_task_label"));
    li.append(textSpan);
    const stepType = (s.tipo || s.type) === "edit" ? "edit" : "text";
    const typeLabel = stepType === "edit" ? uiText("plan_step_type_edit") : uiText("plan_step_type_text");
    let m = !s.valido ? uiText("step_invalid", { reason: s.motivo || "?" }) : s.state === "on" ? uiText("executor_working", { who: nice(s.ejecutor) })
      : s.state === "ok" ? uiText("executor_done", { who: nice(s.ejecutor) }) : s.state === "bad" ? uiText("executor_failed", { who: nice(s.ejecutor) }) : nice(s.ejecutor);
    const sr = stepResults.get(s.n);
    if (sr && sr.summary_chars) m += ` · ${uiText("plan_handoff_badge", { chars: sr.summary_chars })}`;
    const whoEl = el("span", "who", m);
    if (s.valido) {
      if (canPickSteps) {
        const typeBtn = ghostBtn(typeLabel, async () => {
          const nextType = stepType === "edit" ? "text" : "edit";
          const [code, res] = await api("/api/plan/edit", { task: t.id, step: s.n, type: nextType });
          if (code !== 200) { showErr(res); return; }
          s.tipo = res.type;
          await refresh();
        }, `${t.id}:type:${s.n}`);
        typeBtn.setAttribute("aria-label", uiText("plan_step_type_aria", { step: s.n, type: typeLabel }));
        whoEl.append(" ", typeBtn);
      } else {
        whoEl.append(" ", el("span", "pill", typeLabel));
      }
    }
    if (canPickSteps && s.valido) {
      const editBtn = ghostBtn(uiText("edit_short"), () => {
        const inp = el("input", "step-edit-in");
        inp.type = "text";
        inp.value = s.tarea || "";
        inp.setAttribute("aria-label", uiText("plan_edit_step_aria", { step: s.n }));
        const saveBtn = ghostBtn(uiText("save"), async () => {
          const next = inp.value.trim();
          if (!next) return;
          const [code, res] = await api("/api/plan/edit", { task: t.id, step: s.n, text: next });
          if (code !== 200) { showErr(res); return; }
          s.tarea = res.text;
          await refresh();
        }, `${t.id}:save:${s.n}`);
        const cancelBtn = ghostBtn(uiText("cancel"), () => {
          textSpan.textContent = s.tarea || uiText("no_task_label");
          editWrap.replaceWith(textSpan);
          editBtn.hidden = false;
        }, `${t.id}:cancel:${s.n}`);
        const editWrap = el("span", "step-edit-wrap");
        editWrap.append(inp, " ", saveBtn, " ", cancelBtn);
        editBtn.hidden = true;
        textSpan.replaceWith(editWrap);
        inp.focus();
      }, `${t.id}:edit:${s.n}`);
      whoEl.append(" ", editBtn);
    }
    li.append(whoEl); ol.append(li);
  }
  b.append(ol);
  if (pl) {
    const activeIdx = pl.steps.findIndex(s => s.state === "on" && s.task);
    if (activeIdx >= 0) {
      const s = pl.steps[activeIdx];
      const sa = (s.task.attempts && s.task.attempts[s.task.attempts.length - 1]) || {};
      b.append(progressBar({
        provider: nice(sa.provider || s.ejecutor),
        aid: sa.id || "",
        tid: s.task.id,
        start: startOf(sa) || s.task.created_at,
        status: sa.status || s.task.status,
        text: (sa.id && liveText[sa.id]) || "",
        streaming: sa.id ? isStreaming(sa) : true,
        step: s.n || activeIdx + 1,
        total: pl.steps.length,
        kind: "ask",
      }));
      const sr = el("div", "acts-row");
      sr.append(ghostBtn(uiText("stop"), () => cancel(s.task.id), `${s.task.id}:detener`));
      b.append(sr);
    }
  }
  const riesgos = (o.plan || {}).riesgos;
  if (riesgos) b.append(el("p", "cost-line", uiText("plan_risks", { risks: riesgos })));
  if (pl && pl.approvedAt) {
    b.append(el("div", "cost-line", uiText("approved_at", { time: hhmm(pl.approvedAt) })));
    const resume = planResumeTargets(pl);
    if (resume) {
      const r = el("div", "acts-row");
      r.append(mainBtn(resume.label, () => resumePlan(t.id, resume.steps), "go", `${t.id}:resume`),
        mainBtn(uiText("view_in_panel"), () => openPanel("plan"), "", `${t.id}:panel`));
      b.append(r);
    }
  } else if (pl && pl.valid) {
    b.append(el("div", "cost-line", uiText("plan_approval_note")));
    const r = el("div", "acts-row");
    approveBtn = mainBtn(uiText("approve_and_run"), () => {
      const pickedNums = chosenSteps ? validNums.filter(num => chosenSteps.has(num)) : validNums;
      if (!pickedNums.length) return;
      if (pickedNums.length === validNums.length) approvePlan(t.id);
      else resumePlan(t.id, pickedNums);
    }, "go", `${t.id}:aprobar`);
    syncApproveLabel();
    r.append(approveBtn,
      mainBtn(uiText("view_in_panel"), () => openPanel("plan"), "", `${t.id}:panel`));
    b.append(r);
  }
  return e;
}
function agentEntry(t) {
  const [e, b] = entry(t.created_at), a = t.attempts[t.attempts.length - 1] || {}, o = t.orq || {};
  const who = nice(a.provider);
  const planMode = o.modo
    ? ["plan", "preguntar", "lectura"].includes(o.modo)
    : ["plan", "ask", "read"].includes(o.mode);
  if (LIVE.includes(t.status)) {
    b.append(byLine(uiText("agent_working_copy", { who }), voice((t.attempts.at(-1) || {}).provider)));
    b.append(progressBar({
      provider: who,
      aid: a.id || t.id,
      tid: t.id,
      start: startOf(a) || t.created_at,
      status: a.status || t.status,
      kind: "agent",
      activity: liveAgentEvent[t.id] || "",
    }));
    const r = el("div", "acts-row"); r.append(mainBtn(uiText("watch_activity"), () => openComparison(t.id), "", `${t.id}:ver`)); b.append(r);
    return e;
  }
  if (!DONE.includes(t.status) && a.status !== "succeeded") {
    b.append(byLine(uiText("agent_did_not_finish", { who }), "var(--bad)", costSpan(t.attempts, orqTitle(t))));
    b.append(failEl(a, t.status));
    return e;
  }
  b.append(byLine(planMode ? uiText("agent_proposes_plan", { who }) : uiText("agent_finished_copy", { who }), voice((t.attempts.at(-1) || {}).provider), costSpan(t.attempts, orqTitle(t))));
  if (a.output) b.append(answerEl(a.output, false, a.id));
  const r = el("div", "acts-row"), c = changesCache[t.id];
  if (planMode && !o.discarded) {
    r.append(mainBtn(uiText("approve_and_run"), () => approveAgentPlan(t.id), "go", `${t.id}:aprobar`));
  } else if (o.discarded) r.append(el("span", "muted", uiText("copy_discarded_unchanged")));
  else if (o.applied) {
    if (o.undone?.undone) {
      r.append(el("span", "muted", uiText("applied_changes_undone")));
    } else {
      r.append(el("span", "muted", uiText("applied_to_folder", { count: (o.applied.applied || []).length })));
      if (o.applied.applied?.length && window.Review) {
        b.append(Review.testAction(t.id, "real", o.pruebas?.real));
        if (o.applied.checkpoint && Review.undoAction) {
          b.append(Review.undoAction(t.id));
        }
        b.append(Review.commitAction(t.id, t.objective, o.commit));
      }
    }
  }
  else {
    if (c?.files?.length) b.append(changeFiles(t.id, c.files));
    else if (!c) loadChanges(t.id);
    if (o.pruebas?.copia) {
      const ok = o.pruebas.copia.rc === 0;
      const pill = el("span", "verify-pill", uiText(ok ? "verify_badge_ok" : "verify_badge_fail"));
      pill.classList.add(ok ? "ok" : "bad");
      r.append(pill);
      if (!ok) {
        r.append(ghostBtn(uiText("agent_repair_failures"), () => prefillAgentRepair(t, o.pruebas.copia), `${t.id}:repair`));
      }
    }
    r.append(mainBtn(uiText("review_changes"), () => openComparison(t.id), "go", `${t.id}:cambios`));
  }
  b.append(r);
  return e;
}
