"use strict";
let providerSetup = null;
async function loadProviderSetup() {
  const [status, data] = await api("/api/provider-setup");
  if (status === 200) providerSetup = data;
  return providerSetup;
}
function languageSegment(outputEl) {
  const seg = el("div", "seg"), btns = [];
  for (const [value, key] of [["en", "english"], ["es", "spanish"]]) {
    const b = el("button", null, uiText(key));
    b.type = "button";
    b.dataset.k = "lang:" + value;
    b.setAttribute("aria-pressed", String(globalThis.chorastraLocale.language === value));
    b.onclick = async () => {
      if (globalThis.chorastraLocale.language === value) return;
      btns.forEach(x => { x.disabled = true; });
      try {
        const [code, result] = await api("/api/provider-setup", { action: "language", language: value });
        if (code !== 200) throw Error(result.error || uiText("save_failed"));
        location.reload();
      } catch (error) {
        if (outputEl) outputEl.textContent = error.message;
        btns.forEach(x => { x.disabled = false; });
      }
    };
    btns.push(b);
    seg.append(b);
  }
  return seg;
}
function paidConfirmGate(onConfirm, onCancel) {
  const gate = el("div", "paid-gate");
  gate.append(el("p", null, uiText("confirm_paid")));
  const row = el("div", "acts-row");
  row.append(
    mainBtn(uiText("confirm"), onConfirm, "go", "paid:confirm"),
    ghostBtn(uiText("cancel"), onCancel, "paid:cancel"),
  );
  gate.append(row);
  return gate;
}
function generalSettings(project) {
  const block = el("section"), status = el("p", "note"), grid = el("div", "set");
  status.setAttribute("role", "status");
  grid.append(el("span", null, uiText("language")), languageSegment(status),
    el("span", null, uiText("settings_version")),
    el("span", "muted", settingsCache[project].version || uiText("version_unavailable")));
  block.append(el("h2", null, uiText("settings_general")), grid, status);
  return block;
}
function skyPicture(sky) {             // a postcard of each sky, painted with its own colors
  const s = sv("svg", { viewBox: "0 0 180 74", "data-sky": sky, "aria-hidden": "true" });
  s.append(sv("rect", { width: 180, height: 74, style: "fill:var(--ground)" }));
  for (let i = 0; i < 5; i++) s.append(sv("path", { class: "line", d: `M0 ${20 + i * 9}Q90 ${10 + i * 9} 180 ${20 + i * 9}`, style: "fill:none;stroke:var(--ink);stroke-opacity:.3" }));
  for (const [x, y, v] of [[48, 25, 1], [84, 42, 2], [84, 24, 3], [122, 33, 5]]) s.append(sv("line", { x1: x + 6, x2: x + 6, y1: y, y2: y - 17, style: "stroke:var(--ink);stroke-width:1.3" }), noteHead(x, y, "ok", `var(--v${v})`));
  return s;
}
function lookSettings() {              // the same for every project, saved in this window
  const block = el("section"), skies = el("div", "skies");
  const paint = () => skies.querySelectorAll("button").forEach(b => b.setAttribute("aria-pressed", String(b.dataset.pick === currentSky())));
  for (const sky of SKIES) {
    const b = el("button"); b.type = "button"; b.dataset.pick = sky;
    b.append(skyPicture(sky), el("b", null, uiText(`sky_${sky}`)), el("small", null, uiText(`sky_${sky}_desc`)));
    b.onclick = () => { chooseSky(sky); paint(); };
    skies.append(b);
  }
  paint();
  const row = el("p"), label = el("label"), box = el("input"); box.type = "checkbox"; box.checked = singOn;
  box.onchange = () => { singOn = box.checked; store.set("orqSing", singOn); if (singOn) sing(2); };
  label.append(box, " ", uiText("sing_when_done")); row.append(label);
  block.append(el("h2", null, uiText("sky_title")), skies, row, el("p", "colophon", uiText("colophon")));
  return block;
}
function providerControls(project) {
  const block = el("section"), output = el("p", "note");
  output.setAttribute("role", "status");
  const head = el("h2", null, uiText("model_settings"));
  let toggleBtn = null;
  const setExpanded = open => { if (toggleBtn) toggleBtn.setAttribute("aria-expanded", String(open)); };
  const paint = async (initial) => {
    block.querySelector(".provider-options")?.remove();
    output.textContent = uiText("checking_providers");
    setExpanded(true);
    try {
      const data = initial || await loadProviderSetup();
      if (!data) throw Error(uiText("setup_unavailable"));
      output.textContent = "";
      const options = el("div", "provider-options");
      const save = async payload => {
        const [code, result] = await api("/api/provider-setup", { ...payload, project });
        if (code !== 200) { output.textContent = result.error || uiText("save_failed"); return; }
        await ensureSettings(project, true);
        await paint();
      };
      if (!data.ready.length) options.append(el("p", "lead", uiText("connect_provider")));
      for (const provider of data.clients) {
        const line = el("p", "note", nice(provider.name) + " · ");
        if (provider.status === "missing") {
          const link = el("a", null, uiText("install_instructions"));
          link.href = provider.install; link.target = "_blank"; link.rel = "noopener noreferrer";
          line.append(link);
        } else if (provider.status === "signed_out") line.append(el("code", null, provider.login));
        else if (provider.status === "no_plan") line.append(uiText("access_no_plan"));
        else if (provider.status === "ready") line.append(provider.enabled ? uiText("ready") : uiText("paid_disabled"),
          ...provider.windows.map(w => el("small", null, ` · ${windowText(w)}`)));
        else line.append(uiText("status_unknown"));
        options.append(line);
      }
      const paid = el("label", "paid-opt"), check = el("input"), gateSlot = el("div");
      check.type = "checkbox"; check.checked = data.allow_commercial;
      check.onchange = async () => {
        gateSlot.textContent = "";
        if (check.checked) {
          check.checked = false;
          gateSlot.append(paidConfirmGate(
            () => save({ action: "paid", enabled: true }),
            () => { gateSlot.textContent = ""; },
          ));
          return;
        }
        await save({ action: "paid", enabled: false });
      };
      paid.append(check, " ", uiText("allow_paid"));
      options.append(paid, gateSlot);
      for (const local of data.local) options.append(el("p", "note", `${local.name} · ${local.model} · ${local.ready ? uiText("ready") : uiText("unavailable")}`));
      function selectAction(label, values, action, field) {
        if (!values.length) return;
        const row = el("div", "acts-row"), select = el("select");
        select.setAttribute("aria-label", label);
        for (const value of values) { const option = el("option", null, value); option.value = value; select.append(option); }
        row.append(select, mainBtn(label, () => save({ action, [field]: select.value }), "", `setup:${action}`));
        options.append(row);
      }
      selectAction(uiText("add_ollama_model"), data.detected, "local", "model");
      selectAction(uiText("choose_orchestrator"), data.ready, "orchestrator", "name");
      const refreshRow = el("div", "acts-row");
      refreshRow.append(ghostBtn(uiText("check_again"), () => paint(), "setup:refresh"));
      options.append(refreshRow);
      block.append(options);
    } catch (e) { output.textContent = e.message; }
  };
  toggleBtn = ghostBtn(uiText("configure_models"), () => {
    const existing = block.querySelector(".provider-options");
    if (existing) { existing.remove(); output.textContent = ""; setExpanded(false); return; }
    return paint();
  }, "setup:open");
  toggleBtn.setAttribute("aria-expanded", "false");
  head.append(el("span", "gap"),
    ghostBtn(uiText("setup_guide"), () => openWelcome(project), "setup:wizard"),
    toggleBtn,
  );
  block.append(head, el("p", "desc", uiText("settings_models_desc")), output);
  if (providerSetup && !providerSetup.ready.length) paint(providerSetup);
  return block;
}

function welcomeEl() {
  const project = view.project, wrap = el("div", "wizard");
  const head = el("div", "whead");
  head.append(el("p", "desc", uiText("welcome_subtitle")));
  const banner = el("div", "wbanner", uiText("checking_providers"));
  const body = el("div");
  const statusNote = el("p", "note");
  const foot = el("div", "wfoot");
  wrap.append(head, banner, body, statusNote, foot);

  const paint = async (initial) => {
    statusNote.className = "note";
    statusNote.textContent = initial ? "" : uiText("checking_providers");
    const data = initial || await loadProviderSetup();
    body.textContent = "";
    foot.textContent = "";
    if (!data) {
      banner.className = "wbanner";
      banner.textContent = uiText("setup_unavailable");
      statusNote.className = "note err";
      statusNote.textContent = uiText("setup_unavailable");
      foot.append(
        ghostBtn(uiText("check_again"), () => paint(), "w:refresh"),
        ghostBtn(uiText("welcome_skip"), () => openHome(project), "w:skip"),
      );
      return;
    }
    statusNote.textContent = "";
    const readyCount = data.ready.length;
    banner.className = "wbanner";
    if (readyCount > 0) banner.classList.add("ok");
    banner.textContent = readyCount === 1
      ? uiText("welcome_ready_banner_one")
      : readyCount > 1
        ? uiText("welcome_ready_banner_other", { count: readyCount })
        : uiText("welcome_need_one");

    const save = async payload => {
      statusNote.className = "note";
      statusNote.textContent = "";
      const [code, result] = await api("/api/provider-setup", { ...payload, project });
      if (code !== 200) {
        statusNote.className = "note err";
        statusNote.textContent = result.error || uiText("save_failed");
        return;
      }
      await Promise.all([refresh(), ensureSettings(project, true)]);
      await paint();
    };

    const steps = el("ol", "wsteps");

    // Step 1: Language
    const s1 = el("li", "wstep"), s1Body = el("div", "wbody");
    s1.classList.add("ok");
    s1Body.append(el("h3", null, uiText("welcome_step_lang")), el("p", "wdesc", uiText("welcome_step_lang_desc")), languageSegment(statusNote));
    s1.append(el("span", "dot", "1"), s1Body);
    steps.append(s1);

    // Step 2: Free local models
    const s2 = el("li", "wstep"), s2Body = el("div", "wbody");
    const hasLocalReady = data.local.some(x => x.ready);
    if (hasLocalReady) s2.classList.add("ok");
    else if (data.detected.length) s2.classList.add("on");
    s2Body.append(el("h3", null, uiText("welcome_step_local")), el("p", "wdesc", uiText("welcome_step_local_desc")));
    const configuredModels = new Set(data.local.filter(x => x.style === "ollama").map(x => x.model));
    if (data.local.length) {
      const list = el("div", "wclients");
      for (const local of data.local) {
        const row = el("div", "wclient");
        const st = el("span", "wst", `${local.model} · ${local.ready ? uiText("ready") : uiText("unavailable")}`);
        st.classList.add(local.ready ? "ok" : "warn");
        row.append(el("span", "wname", local.name), st);
        list.append(row);
      }
      s2Body.append(list);
    }
    if (data.detected.length) {
      s2Body.append(el("p", "note", uiText("welcome_ollama_pick")));
      const chips = el("div", "chain");
      for (const model of data.detected) {
        const added = configuredModels.has(model);
        const btn = el("button", "chip");
        btn.type = "button";
        btn.dataset.k = "w:ollama:" + model;
        btn.setAttribute("aria-pressed", String(added));
        btn.disabled = added;
        btn.append(el("span", "ord", added ? "✓" : "+"), model);
        if (added) btn.append(" · ", uiText("welcome_ollama_added"));
        else btn.onclick = () => save({ action: "local", model });
        chips.append(btn);
      }
      s2Body.append(chips);
    } else if (!data.local.length) {
      const none = el("p", "note");
      none.append(uiText("welcome_ollama_none"), " ", el("code", "wcode", uiText("welcome_ollama_cmd")));
      s2Body.append(none);
    }
    s2.append(el("span", "dot", "2"), s2Body);
    steps.append(s2);

    // Step 3: Paid plans
    const s3 = el("li", "wstep"), s3Body = el("div", "wbody");
    const hasPaidReady = data.clients.some(c => c.status === "ready" && c.enabled);
    const hasPaidSignedIn = data.clients.some(c => c.status === "ready");
    if (hasPaidReady) s3.classList.add("ok");
    else if (hasPaidSignedIn) s3.classList.add("on");
    s3Body.append(el("h3", null, uiText("welcome_step_paid")), el("p", "wdesc", uiText("welcome_step_paid_desc")));
    const clist = el("div", "wclients");
    for (const provider of data.clients) {
      const row = el("div", "wclient");
      row.append(el("span", "wname", nice(provider.name)));
      const st = el("span", "wst");
      if (provider.status === "ready" && provider.enabled) {
        st.classList.add("ok");
        st.textContent = `✓ ${uiText("ready")}`;
      } else if (provider.status === "ready") {
        st.classList.add("warn");
        st.textContent = `! ${uiText("paid_disabled")}`;
      } else if (provider.status === "no_plan") {
        st.classList.add("warn");
        st.textContent = `! ${uiText("access_no_plan")}`;
      } else if (provider.status === "signed_out") {
        st.classList.add("warn");
        st.append(`! ${uiText("welcome_run_login")} `, el("code", "wcode", provider.login));
      } else if (provider.status === "missing") {
        const link = el("a", null, uiText("install_instructions"));
        link.href = provider.install; link.target = "_blank"; link.rel = "noopener noreferrer";
        st.append(`○ ${uiText("welcome_not_installed")} · `, link);
      } else {
        st.textContent = `! ${uiText("status_unknown")}`;
      }
      row.append(st);
      clist.append(row);
    }
    s3Body.append(clist);
    const paidRow = el("div", "acts-row"), gateSlot = el("div");
    if (data.allow_commercial) {
      s3Body.append(el("p", "note", uiText("welcome_paid_active")));
      paidRow.append(ghostBtn(uiText("welcome_disable_paid"), () => save({ action: "paid", enabled: false }), "w:paid:off"));
    } else {
      paidRow.append(mainBtn(uiText("welcome_enable_paid"), () => {
        gateSlot.textContent = "";
        gateSlot.append(paidConfirmGate(
          () => save({ action: "paid", enabled: true }),
          () => { gateSlot.textContent = ""; },
        ));
      }, "", "w:paid:on"));
    }
    s3Body.append(paidRow, gateSlot);
    s3.append(el("span", "dot", "3"), s3Body);
    steps.append(s3);

    body.append(steps);

    const startBtn = mainBtn(uiText("welcome_start_chat"), () => newChat(project), "go", "w:start");
    startBtn.disabled = readyCount === 0;
    foot.append(
      startBtn,
      ghostBtn(uiText("check_again"), () => paint(), "w:refresh"),
      ghostBtn(uiText("welcome_skip"), () => openHome(project), "w:skip"),
    );
  };
  paint(providerSetup);
  return wrap;
}

const PERM = { preguntar: "perm_ask", lectura: "perm_read", edicion: "perm_edit", plan: "perm_plan" };
const PERM_HELP = { preguntar: "perm_help_ask", lectura: "perm_help_read", edicion: "perm_help_edit", plan: "perm_help_plan" };
const permLabel = m => PERM[m] ? uiText(PERM[m]) : m;
const permHelp = m => PERM_HELP[m] ? uiText(PERM_HELP[m]) : "";
let healthCache = null, healthBusy = false;
async function loadHealth(force) {
  if (healthBusy || (healthCache && !force && Date.now() - healthCache.at < 60000)) { paintHealth(); return; }
  healthBusy = true; paintHealth();
  try { const [code, h] = await api("/api/health"); healthCache = { at: Date.now(), h: code === 200 ? h : null }; }
  finally { healthBusy = false; paintHealth(); }
}
function paintHealth() {
  const box = $("healthBox"); if (!box) return;
  box.textContent = "";
  const h = healthCache && healthCache.h;
  const head = el("h2", null, uiText("health_heading"));
  head.append(ghostBtn(healthBusy ? uiText("checking") : uiText("check_again_lower"), async () => loadHealth(true), "s:salud"));
  box.append(head);
  if (!h) { box.append(el("p", "muted", healthBusy ? uiText("checking_health_detail") : uiText("health_check_failed"))); return; }
  const ch = el("div", "checks");
  for (const c of h.checks) ch.append(el("div", c.s === "ok" ? "ok" : c.s === "fallo" ? "bad" : "warn", `${c.s === "ok" ? "✓" : c.s === "fallo" ? "✗" : "!"} ${c.what}: ${c.detail}`));
  box.append(ch, el("h2", null, uiText("proposed_memory_heading", { count: h.pending.length })));
  if (!h.pending.length) box.append(el("p", "muted", uiText("nothing_pending")));
  for (const n of h.pending) {
    const d = el("div", "prop");
    const kindLabel = MEMO_KIND[n.kind] ? uiText(MEMO_KIND[n.kind]) : n.kind;
    d.append(el("div", "muted", uiText("proposal_meta", { kind: kindLabel, project: n.project, source: n.source || "?" })), el("div", null, n.text));
    const rr = el("div", "acts-row");
    rr.append(mainBtn(uiText("accept"), () => memoryAct(n.id, "accept"), "", `m${n.id}:si`), mainBtn(uiText("reject"), () => memoryAct(n.id, "reject"), "", `m${n.id}:no`));
    d.append(rr); box.append(d);
  }
}
function settingsEl() {
  const p = view.project, wrap = el("div", "home one settings"), sec = el("section");
  if (!settingsCache[p]) { sec.append(el("p", "muted", uiText("reading_settings"))); ensureSettings(p).then(() => { $("v-page").dataset.k = ""; renderPage(); }); wrap.append(sec); return wrap; }
  const msg = el("p", "note");
  const info = n => S.providers.find(q => q.name === n) || {};
  const sorted = () => [...settingsCache[p].proveedores].sort((a, b) => !!info(b).commercial - !!info(a).commercial
    || (remaining(info(b)) ?? -1) - (remaining(info(a)) ?? -1) || nice(a).localeCompare(nice(b)));
  const save = async (body, text) => {           // every change is saved at once, without a Save button
    const [c, x] = await api("/api/settings", Object.assign({ project: p }, body));
    if (c !== 200) { msg.className = "note err"; msg.textContent = x.error || uiText("error_generic"); return; }
    settingsCache[p] = x; msg.className = "note ok"; msg.textContent = uiText("saved_detail", { detail: text(x) });
    paint();
  };
  const body = el("div");
  const paint = () => keepFocus(body, () => {
    body.textContent = "";
    const s = settingsCache[p], cad = s.orquestacion.cadena, cur = cad[0];
    // 1. who orchestrates: one card per model, one click
    const h1 = el("h2", null, uiText("who_orchestrates"));
    body.append(h1, el("p", "desc", uiText("orchestrator_desc")));
    const g = el("div", "orchs");
    for (const n of sorted()) {
      const pr = info(n), r = remaining(pr), b = el("button", "ocard"); b.type = "button"; b.dataset.k = "so:" + n;
      b.setAttribute("aria-pressed", String(n === cur));
      const d = el("span", "dial" + (isLow(r) ? " low" : "")); d.append(moonSvg(pr.commercial ? r : null)); voiced(b, n);
      const t = el("span"); t.append(el("span", "nm", nice(n)), el("span", "sb", pr.access ? accessText(pr) : n === cur ? uiText("orchestrating_now") : pr.commercial ? (r != null ? uiText("quota_percent_inline", { remaining: Math.round(r) }) : uiText("paid")) : uiText("local_no_quota")));
      b.append(d, t);
      b.onclick = () => n !== cur && save({ cadena: [n, ...cad.filter(x => x !== n)] }, x => uiText("provider_orchestrates", { provider: nice(x.orquestacion.cadena[0]) }));
      g.append(b);
    }
    body.append(g);
    // 2. backup
    body.append(el("h2", null, uiText("if_out_of_quota")), el("p", "desc", uiText("relay_desc")));
    const rl = el("ol", "relay");
    cad.slice(1).forEach((n, i) => {
      const li = el("li"); li.append(el("span", "ord", `${i + 2}.`), el("span", "nm", nice(n)));
      if (info(n).access) li.append(el("small", "off", accessText(info(n))));
      if (i > 0) li.append(ghostBtn(uiText("move_up"), () => { const c = [...cad]; [c[i], c[i + 1]] = [c[i + 1], c[i]]; return save({ cadena: c }, x => uiText("relay_saved", { list: x.orquestacion.cadena.slice(1).map(nice).join(" → ") })); }, `rl:up:${n}`));
      li.append(ghostBtn(uiText("remove_lower"), () => save({ cadena: cad.filter(x => x !== n) }, x => uiText("relay_saved", { list: x.orquestacion.cadena.slice(1).map(nice).join(" → ") || uiText("none") })), `rl:x:${n}`));
      rl.append(li);
    });
    if (cad.length < 2) rl.append(el("li", "muted", uiText("no_relay")));
    body.append(rl);
    const add = sorted().filter(n => !cad.includes(n));
    if (add.length) { const a = el("div", "tchips"); a.append(el("span", "lbl", uiText("add_colon")));
      for (const n of add) { const c = el("button", "chip"); c.type = "button"; c.dataset.k = "ra:" + n; c.append("+ " + nice(n));
        c.onclick = () => save({ cadena: [...cad, n] }, x => uiText("relay_saved", { list: x.orquestacion.cadena.slice(1).map(nice).join(" → ") })); a.append(c); }
      body.append(a); }
    // 3. executors
    body.append(el("h2", null, uiText("who_executes_steps")), el("p", "desc", uiText("executors_desc")));
    const ex = el("div", "tchips");
    for (const n of sorted()) { const e = el("button", "chip"); e.type = "button"; e.dataset.k = "se:" + n; e.append(nice(n)); if (info(n).access) e.append(el("small", "off", ` ${accessText(info(n))}`));
      const on = s.orquestacion.ejecutores.includes(n); e.setAttribute("aria-pressed", String(on));
      e.onclick = () => { const list = on ? s.orquestacion.ejecutores.filter(x => x !== n) : [...s.orquestacion.ejecutores, n];
        if (!list.length) { msg.className = "note err"; msg.textContent = uiText("keep_at_least_one"); return; }
        save({ ejecutores: list }, x => uiText("executors_saved", { list: x.orquestacion.ejecutores.map(nice).join(", ") })); };
      ex.append(e); }
    body.append(ex);
    // 4. permissions, threshold, notices
    const grid = el("div", "set");
    const sm = el("div", "seg");
    for (const m of s.modos) { const b = el("button", null, permLabel(m)); b.type = "button"; b.dataset.k = "sm:" + m;
      b.setAttribute("aria-pressed", String(s.permisos.modo === m)); b.onclick = () => save({ modo: m }, x => permLabel(x.permisos.modo)); sm.append(b); }
    const mb = el("div"); mb.append(sm, el("span", "help", permHelp(s.permisos.modo)));
    const su = el("div", "seg"), steps = [null, 5000, 20000, 50000, 100000], u = s.permisos.umbral_tokens ?? null;
    if (u != null && !steps.includes(u)) steps.push(u);
    for (const v of steps) { const b = el("button", null, v == null ? uiText("no_threshold") : kfmt(v)); b.type = "button"; b.dataset.k = "su:" + v;
      b.setAttribute("aria-pressed", String(u === v)); b.onclick = () => save({ umbral_tokens: v }, x => x.permisos.umbral_tokens == null ? uiText("no_threshold") : uiText("threshold_saved", { count: kfmt(x.permisos.umbral_tokens) })); su.append(b); }
    const ub = el("div"); ub.append(su, el("span", "help", uiText("threshold_help")));
    const nt = el("div"), nl = el("label"), nc = el("input"); nc.type = "checkbox"; nc.checked = notifyOn; nc.style.accentColor = "var(--accent)";
    nc.onchange = async () => {
      if (nc.checked && "Notification" in window && Notification.permission !== "granted") await Notification.requestPermission();
      notifyOn = nc.checked && "Notification" in window && Notification.permission === "granted";
      nc.checked = notifyOn; store.set("orqNotify", notifyOn);
    };
    nl.append(nc, " ", uiText("notify_when_hidden")); nt.append(nl);
    const auxSel = document.createElement("select");
    auxSel.setAttribute("aria-label", uiText("auxiliary_model_label"));
    const noneOpt = el("option", null, uiText("auxiliary_model_none")); noneOpt.value = ""; auxSel.append(noneOpt);
    for (const n of (s.local_providers || [])) { const opt = el("option", null, nice(n)); opt.value = n; auxSel.append(opt); }
    auxSel.value = s.auxiliary_model || "";
    auxSel.onchange = () => save({ auxiliary_model: auxSel.value }, x => x.auxiliary_model ? uiText("auxiliary_model_saved", { model: nice(x.auxiliary_model) }) : uiText("auxiliary_model_cleared"));
    const ab = el("div"); ab.append(auxSel, el("span", "help", uiText("auxiliary_model_help")));
    const lab = t => el("span", null, t);
    grid.append(lab(uiText("auxiliary_model_label")), ab, lab(uiText("permissions")), mb, lab(uiText("spend_threshold")), ub, lab(uiText("notifications")), nt);
    const testBox = el("div", "test-cfg"), testRow = el("div", "acts-row"), argv = el("textarea"), timeout = el("input");
    argv.value = s.permisos.pruebas ? JSON.stringify(s.permisos.pruebas) : "";
    argv.setAttribute("aria-label", uiText("test_cmd_aria"));
    argv.placeholder = '["python", "-B", "-m", "unittest", "discover", "-s", "tests", "-q"]';
    timeout.type = "number"; timeout.min = 1; timeout.max = 3600;
    timeout.value = s.permisos.pruebas_timeout_s ?? 600;
    timeout.setAttribute("aria-label", uiText("test_timeout_aria"));
    testRow.append(timeout, " ", uiText("seconds"), mainBtn(uiText("save_command"), async () => {
      let args;
      try { args = argv.value.trim() ? JSON.parse(argv.value) : null; }
      catch { msg.textContent = uiText("test_cmd_json_err"); return; }
      await save({ pruebas: args, pruebas_timeout_s: Number(timeout.value) }, () => uiText("test_command_saved"));
    }, "", "settings:pruebas"));
    const command = s.permisos.pruebas;
    if (command) {
      testBox.append(el("code", "test-command", command.map(arg => /[\s"]/u.test(arg) ? JSON.stringify(arg) : arg).join(" ")));
    }
    for (const [scope, key] of [["copia", "project_test_copy"], ["real", "project_test_folder"]]) {
      const result = s.test_results?.[scope];
      if (!result) continue;
      const outcome = result.rc == null ? uiText("test_failed_to_run") : result.rc === 0
        ? uiText("project_test_passed") : uiText("project_test_failed", { code: result.rc });
      testBox.append(el("p", "note", uiText("project_test_outcome", {
        scope: uiText(key), outcome, duration: result.duration ?? uiText("version_unavailable")
      })));
    }
    const editor = el("details", "test-editor");
    editor.append(el("summary", null, uiText("project_test_edit")), argv, testRow);
    testBox.append(editor);
    body.append(el("h2", null, uiText("permissions_and_notifications")), grid, el("h2", null, uiText("project_tests")), testBox);
  });
  paint();
  const hb = el("div"); hb.id = "healthBox";
  sec.append(el("p", "desc", uiText("settings_lead", { project: p })), providerControls(p), body, msg, templateSettings(p), generalSettings(p), lookSettings(), safetyCopies(), hb);
  wrap.append(sec); return wrap;
}
async function memoryAct(id, action) {
  const [code, r] = await api("/api/memory", { id, action }); if (code !== 200) showErr(r);
  loadHealth(true);
}
