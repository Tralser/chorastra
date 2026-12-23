"use strict";
const initCache = {};
const initSelection = {};
async function loadProjectInit(folder, force) {
  if (!folder) return null;
  if (!force && initCache[folder]) return initCache[folder];
  const [code, data] = await api("/api/project-init?path=" + encodeURIComponent(folder));
  if (code !== 200) return { error: data.error || uiText("init_err_path") };
  initCache[folder] = data;
  return data;
}
function projectFolderEl(project) {
  const sec = el("div", "proj-folder");
  sec.id = "projFolderBox";
  sec.dataset.project = project;
  return sec;
}
async function paintProjectFolder(project, force) {
  const box = $("projFolderBox");
  if (!box || box.dataset.project !== project) return;
  const folder = store.get("orqFolder:" + project, null);
  box.textContent = "";
  const head = el("h2", null, uiText("project_folder_heading"));
  const pickBtn = el("button", "ghost", uiText(folder ? "change_folder" : "link_folder"));
  pickBtn.type = "button";
  pickBtn.dataset.k = "h:folder";
  pickBtn.setAttribute("aria-haspopup", "true");
  pickBtn.setAttribute("aria-expanded", "false");
  pickBtn.onclick = async e => { e.stopPropagation(); await openFolderPicker(pickBtn); };
  head.append(pickBtn);
  if (folder) head.append(ghostBtn(uiText("check_folder"), () => paintProjectFolder(project, true), "h:folder-check"));
  box.append(head);
  if (!folder) {
    box.append(el("p", "muted", uiText("no_folder_linked")));
    return;
  }
  const pathRow = el("div", "init-path");
  pathRow.title = folder;
  pathRow.append(el("bdi", null, folder));
  const content = el("div", "init-box");
  content.append(el("p", "note", uiText("init_checking")));
  box.append(pathRow, content);

  const diag = await loadProjectInit(folder, force);
  if (!box.isConnected || box.dataset.project !== project || store.get("orqFolder:" + project, null) !== folder) return;
  content.textContent = "";
  if (!diag || diag.error) {
    const err = el("p", "note", (diag && diag.error) || uiText("init_err_path"));
    err.classList.add("err");
    content.append(err);
    return;
  }
  const stRow = el("div", "init-head");
  const badge = el("span", "init-badge", diag.status_label);
  badge.classList.add(diag.status === "ordenada" ? "ok" : "warn");
  stRow.append(badge);
  content.append(stRow);

  const okCount = diag.findings.filter(f => f.ok).length;
  const det = el("details");
  det.append(el("summary", null, uiText("init_findings_toggle", { ok: okCount, total: diag.findings.length })));
  const checks = el("div", "checks");
  for (const f of diag.findings) {
    checks.append(el("div", f.ok ? "ok" : "warn", `${f.ok ? "✓" : "!"} ${f.text}`));
  }
  det.append(checks);
  content.append(det);

  if (!diag.proposals.length) {
    const okMsg = el("p", "note", `✓ ${uiText("init_tidy_ready")}`);
    okMsg.classList.add("ok");
    content.append(okMsg);
    return;
  }

  content.append(el("p", "note", uiText("init_proposals_heading")));
  const propList = el("div", "init-props");
  const validNums = new Set(diag.proposals.map(x => x.n));
  const savedSel = initSelection[folder];
  const selected = savedSel
    ? new Set([...savedSel].filter(n => validNums.has(n)))
    : new Set(diag.proposals.filter(x => x.type !== "mover").map(x => x.n));
  initSelection[folder] = selected;
  const resMsg = el("p", "note");
  const applyBtn = mainBtn(uiText("init_apply_selected", { count: selected.size }), async () => {
    if (!selected.size) {
      resMsg.className = "note err";
      resMsg.textContent = uiText("init_select_one");
      return;
    }
    applyBtn.disabled = true;
    applyBtn.textContent = uiText("init_applying");
    resMsg.className = "note";
    resMsg.textContent = "";
    try {
      const [code, res] = await api("/api/project-init", {
        path: folder,
        approved: [...selected].sort((a, b) => a - b),
        confirm: true,
      });
      if (code !== 200) {
        resMsg.className = "note err";
        resMsg.textContent = res.error || uiText("error_generic");
        applyBtn.disabled = false;
        applyBtn.textContent = uiText("init_apply_selected", { count: selected.size });
        return;
      }
      initCache[folder] = res.diagnosis;
      delete initSelection[folder];
      const done = (res.results || []).filter(r => r.done).length;
      await paintProjectFolder(project, false);
      const refreshedBox = $("projFolderBox");
      if (refreshedBox) {
        const doneMsg = el("p", "note", uiText("init_applied_summary", { done, total: (res.results || []).length }));
        doneMsg.classList.add("ok");
        refreshedBox.append(doneMsg);
      }
    } catch (e) {
      resMsg.className = "note err";
      resMsg.textContent = String(e.message || e);
      applyBtn.disabled = false;
      applyBtn.textContent = uiText("init_apply_selected", { count: selected.size });
    }
  }, "go", "h:init-apply");
  const syncApply = () => {
    applyBtn.disabled = selected.size === 0;
    applyBtn.textContent = uiText("init_apply_selected", { count: selected.size });
  };
  for (const prop of diag.proposals) {
    const row = el("label", "init-item"), chk = el("input"), txt = el("span");
    chk.type = "checkbox";
    chk.checked = selected.has(prop.n);
    chk.onchange = () => {
      if (chk.checked) selected.add(prop.n); else selected.delete(prop.n);
      syncApply();
    };
    txt.append(prop.type_label, " ", el("code", null, prop.path), el("span", "muted", prop.reason));
    row.append(chk, txt);
    propList.append(row);
  }
  syncApply();
  const acts = el("div", "acts-row");
  acts.append(applyBtn);
  content.append(propList, acts, resMsg);
}
const openHidden = new Set();
const autoTitle = text => String(text || "").split("\n")[0].trim();
const FICHA_HEADINGS = [
  [/^##\s+Objetivo\s*$/gm, "brief_sec_goal"],
  [/^##\s+Decisiones\s*$/gm, "brief_sec_decisions"],
  [/^##\s+Hecho\s*$/gm, "brief_sec_done"],
  [/^##\s+Pendiente\s*$/gm, "brief_sec_pending"],
  [/^##\s+Archivos clave\s*$/gm, "brief_sec_files"],
  [/^##\s+Reglas\s*$/gm, "brief_sec_rules"],
];
function localizeFichaText(text) {
  let out = text || "";
  for (const [re, key] of FICHA_HEADINGS) out = out.replace(re, () => "## " + uiText(key));
  return out;
}
function projectFicha(project, data) {
  const section = el("section", "project-ficha"), title = el("h2", null, uiText("where_we_are"));
  const text = data.ficha || "";
  const shown = localizeFichaText(text);
  const filled = shown.replace(/^## [^\n]*\n*(?=## |(?![^]))/gm, "").trim();      // headings with nothing below are not shown
  const body = filled ? answerEl(filled, false) : el("p", "muted", uiText("no_project_brief"));
  title.append(el("span", "gap"), ghostBtn(uiText("edit"), () => {
    const form = el("form"), input = el("textarea"), status = el("p", "note");
    input.value = shown || ["brief_sec_goal", "brief_sec_decisions", "brief_sec_done", "brief_sec_pending", "brief_sec_files", "brief_sec_rules"]
      .map(key => "## " + uiText(key)).join("\n\n");
    input.maxLength = 2500; input.rows = 12; input.setAttribute("aria-label", uiText("project_brief_label"));
    const save = el("button", "btn go", uiText("save")); save.type = "submit";
    const cancel = ghostBtn(uiText("cancel"), () => form.replaceWith(body), "ficha:cancelar");
    const acts = el("div", "acts-row");
    acts.append(save, cancel);
    form.append(input, acts, status);
    form.onsubmit = async event => {
      event.preventDefault();
      save.disabled = true;
      try {
        const [code, result] = await api("/api/ficha", { project, texto: input.value, anterior: text });
        if (code !== 200) { status.textContent = result.error; return; }
        input.blur();
        if (view.kind === "home" && view.project === project) await renderPage();
      } catch (e) { status.textContent = String(e.message || e); }
      finally { save.disabled = false; }
    };
    if (body.isConnected) { body.replaceWith(form); input.focus(); }
  }, "ficha:editar"), ghostBtn(uiText("update_now"), () => {
    if (!chatsOf(project).length) { say(uiText("brief_no_chats_hint")); return; }
    return run("brief", { proyecto: project, accion: "update" },
      async () => { if (view.kind === "home" && view.project === project) await renderPage(); });
  }, "ficha:actualizar"));
  section.append(title, body);
  if (data.ficha_historial?.length) {
    const history = el("details"), versions = el("ul", "clist"), content = el("div");
    history.append(el("summary", null, uiText("brief_history")), versions, content);
    let request = 0;
    for (const { version, chars } of data.ficha_historial) {
      const item = el("li");
      item.append(ghostBtn(uiText("version_chars", { version, chars }), async () => {
        const my = ++request;
        const [code, result] = await api(`/api/ficha?project=${encodeURIComponent(project)}&version=${encodeURIComponent(version)}`);
        if (my === request) content.replaceChildren(code === 200 ? answerEl(result.texto, false) : el("p", "warn", result.error));
      }, `ficha:${version}`));
      versions.append(item);
    }
    section.append(history);
  }
  return section;
}
function homeEl(d) {
  const p = view.project, list = chatsOf(p), wrap = el("div", "home");
  const left = el("section");
  left.append(projectFicha(p, d));
  const plans = S.tasks.filter(t => t.project === p && t.kind === "plan").length, agents = S.tasks.filter(t => t.project === p && t.kind === "agent").length;
  const parts = [uiText(list.length === 1 ? "chats_count_one" : "chats_count_other", { count: list.length })];
  if (plans) parts.push(uiText(plans === 1 ? "plans_count_one" : "plans_count_other", { count: plans }));
  if (agents) parts.push(uiText(agents === 1 ? "agent_jobs_one" : "agent_jobs_other", { count: agents }));
  if (list.length) left.append(el("p", "desc", uiText("recent_activity_summary", { summary: parts.join(", "), ago: ago(list[0].last) })));
  const h = el("h2", null, uiText("chats_heading")); h.append(ghostBtn(uiText("plus_new_chat"), async () => newChat(p), "h:nuevo")); left.append(h);
  const ul = el("ul", "clist");
  for (const s of list) {
    const li = el("li"); li.tabIndex = 0; li.setAttribute("role", "button"); li.dataset.k = `hc:${s.session}`;
    const rec = (s.recent || [])[0], live = liveSession(p, s.session);
    li.append(el("span", "ti", (s.pinned ? "◆ " : "") + (s.title || s.session)),
      el("span", "su", live ? uiText("model_working_now") : rec && s.n > 1 && autoTitle(rec.objective) !== s.title ? uiText("last_objective", { text: rec.objective }) : uiText(s.n === 1 ? "turns_one" : "turns_other", { count: s.n })),
      el("span", "wh", live ? uiText("time_now") : ago(s.last)));
    li.onclick = () => openChat(p, s.session);
    li.onkeydown = e => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); openChat(p, s.session); } };
    ul.append(li);
  }
  left.append(list.length ? ul : emptyState("i-proj", uiText("project_no_chats")));
  for (const [estado, label, help] of [["archivado", uiText("archived"), uiText("archived_help")],
    ["eliminado", uiText("trash"), uiText("trash_help")]]) {
    const hid = hiddenOf(p, estado); if (!hid.length) continue;
    const det = el("details", "hidden-chats"), sm = el("summary"); sm.append(`${label} (${hid.length})`); det.append(sm, el("p", "muted", help));
    det.open = openHidden.has(estado);                   // polling rebuilds the page: whatever was open stays open
    det.ontoggle = () => { if (det.open) openHidden.add(estado); else openHidden.delete(estado); };
    const hl = el("ul", "clist");
    for (const s of hid) {
      const li = el("li", "off"); li.append(el("span", "ti", s.title || s.session), el("span", "su", `${uiText(s.n === 1 ? "turns_one" : "turns_other", { count: s.n })}, ${ago(s.last)}`));
      const r = el("span", "wh"); r.append(ghostBtn(uiText("restore"), () => chatState(p, s, null), `hr:${s.session}`));
      if (estado === "archivado") r.append(ghostBtn(uiText("move_to_trash"), () => chatState(p, s, "eliminado"), `hb:${s.session}`));
      li.append(r); hl.append(li);
    }
    det.append(hl); left.append(det);
  }
  const aside = el("section", "aside");
  aside.append(projectFolderEl(p));
  const hi = el("h2", null, uiText("instructions")), ip = el("p", "clamp", d.instrucciones || uiText("no_instructions"));
  if (!d.instrucciones) ip.classList.add("muted");
  hi.append(ghostBtn(uiText("edit_lower"), async () => {
    const ta = el("textarea"); ta.value = d.instrucciones || ""; ta.setAttribute("aria-label", uiText("project_instructions_label"));
    const msg = el("p", "note"), r = el("div", "acts-row");
    r.append(mainBtn(uiText("save"), async () => {
      const [c, x] = await api("/api/project", { project: p, instrucciones: ta.value });
      if (c !== 200) { msg.className = "note err"; msg.textContent = x.error || uiText("error_generic"); return; }
      d.instrucciones = ta.value; $("v-page").dataset.k = ""; renderPage();
    }, "go", "h:guardar"), mainBtn(uiText("cancel"), async () => { $("v-page").dataset.k = ""; renderPage(); }, "", "h:cancelar"));
    ip.replaceWith(ta); hi.lastChild.hidden = true; ta.after(r, msg); ta.focus();
  }, "h:editar"));
  aside.append(hi, ip);
  const hk = el("h2", null, uiText("knowledge")), kin = el("input"); kin.type = "file"; kin.multiple = true; kin.hidden = true;
  kin.accept = ".md,.txt,.py,.json,.csv,.toml,.yaml,.yml,.html,.js,.ts,.css,.sql";
  kin.onchange = () => { addKnowledge([...kin.files]); kin.value = ""; };
  hk.append(ghostBtn(uiText("add_lower"), async () => kin.click(), "h:anadir")); aside.append(hk, kin);
  for (const f of d.conocimiento || []) { const k = el("div", "kf"); k.append(el("span", null, f.nombre), el("span", null, f.bytes >= 1024 ? `${Math.round(f.bytes / 1024)} KB` : `${f.bytes} B`)); aside.append(k); }
  if (!(d.conocimiento || []).length) aside.append(el("p", "muted", uiText("no_knowledge_files")));
  aside.append(el("p", "note", "")); aside.lastChild.id = "knowMsg";
  const hw = el("h2", null, uiText("who_works")); hw.append(ghostBtn(uiText("change_lower"), async () => openSettings(p), "h:cambiar")); aside.append(hw, crewEl(p), projectBundleEl(p));
  wrap.append(left, aside);
  return wrap;
}
function projectBundleEl(project) {
  const sec = el("div", "bundle-box"), msg = el("p", "note"), slot = el("div");
  const head = el("h2", null, uiText("bundle_heading"));
  const fin = el("input");
  fin.type = "file"; fin.accept = ".zip,application/zip"; fin.hidden = true;
  fin.onchange = async () => {
    const f = fin.files && fin.files[0];
    fin.value = "";
    if (!f) return;
    msg.className = "note";
    msg.textContent = uiText("bundle_importing");
    try {
      const r = await fetch("/api/project-bundle/import?project=" + encodeURIComponent(project), {
        method: "POST",
        body: f,
        headers: { "Content-Type": "application/zip", "X-Chorastra-Token": TOKEN },
      });
      const res = await r.json();
      if (r.status !== 200) throw new Error(res.error || uiText("error_generic"));
      await refresh();
      $("v-page").dataset.k = "";
      await renderPage();
      say(uiText("bundle_imported_ok", {
        knowledge: res.knowledge_added || 0,
        notes: res.notes_added || 0,
        turns: res.turns_added || 0,
      }));
      msg.textContent = uiText("template_bundle_imported", {
        added: res.templates_added, skipped: res.templates_skipped,
      });
    } catch (e) {
      msg.className = "note err";
      msg.textContent = String(e.message || e);
    }
  };
  const showPreview = async () => {
    slot.textContent = "";
    msg.className = "note";
    msg.textContent = uiText("bundle_exporting");
    const [code, prev] = await api("/api/project-bundle/preview?project=" + encodeURIComponent(project));
    msg.textContent = "";
    if (code !== 200) {
      msg.className = "note err";
      msg.textContent = prev.error || uiText("error_generic");
      return;
    }
    const card = el("div", "bundle-prev");
    card.append(el("div", "muted", uiText("bundle_preview_lead")));
    const row = (label, val) => {
      const r = el("div", "bp-row");
      r.append(el("span", null, label), el("span", null, val));
      return r;
    };
    const kBytes = (prev.knowledge || []).reduce((n, x) => n + (x.bytes || 0), 0);
    const excl = new Set();
    const optRow = (key, label, val, hasData) => {
      const r = el("div", "bp-row");
      const left = el("label", "bp-opt");
      if (hasData) {
        const cb = el("input");
        cb.type = "checkbox";
        cb.checked = true;
        cb.setAttribute("aria-label", label);
        cb.onchange = () => { if (cb.checked) excl.delete(key); else excl.add(key); };
        left.append(cb, " ");
      }
      left.append(label);
      r.append(left, el("span", null, val));
      return r;
    };
    card.append(
      row(uiText("cli_bundle_brief"), prev.brief?.present ? uiText("cli_bundle_present_chars", { chars: prev.brief.chars }) : uiText("cli_bundle_absent")),
      row(uiText("cli_bundle_instructions"), prev.instructions?.present ? uiText("cli_bundle_present_chars", { chars: prev.instructions.chars }) : uiText("cli_bundle_absent")),
      optRow("knowledge", uiText("cli_bundle_knowledge"), (prev.knowledge || []).length ? uiText("cli_bundle_knowledge_count", { count: prev.knowledge.length, bytes: kBytes }) : uiText("cli_bundle_absent"), Boolean((prev.knowledge || []).length)),
    );
    if ((prev.knowledge || []).length) {
      card.append(el("div", "bp-files", prev.knowledge.map(k => k.name).join(", ")));
    }
    card.append(
      optRow("notes", uiText("cli_bundle_notes"), prev.notes?.count ? uiText("cli_bundle_notes_count", { count: prev.notes.count }) : uiText("cli_bundle_absent"), Boolean(prev.notes?.count)),
      optRow("templates", uiText("template_heading"), String(prev.templates || 0), Boolean(prev.templates)),
      optRow("preferences", uiText("cli_bundle_preferences"), prev.preferences ? uiText("cli_bundle_preferences_count", { count: prev.preferences }) : uiText("cli_bundle_absent"), Boolean(prev.preferences)),
      optRow("chats", uiText("cli_bundle_chats"), prev.chats?.sessions ? uiText("cli_bundle_chats_count", { sessions: prev.chats.sessions, turns: prev.chats.turns, answers: prev.chats.answers }) : uiText("cli_bundle_absent"), Boolean(prev.chats?.sessions)),
    );
    const red = prev.redactions || { secrets: 0, paths: 0 };
    const hasRed = (red.secrets || 0) + (red.paths || 0) > 0;
    card.append(el("div", hasRed ? "bp-warn" : "bp-ok", hasRed
      ? uiText("cli_bundle_redactions_summary", { secrets: red.secrets, paths: red.paths })
      : uiText("cli_bundle_redactions_clean")));
    for (const ex of prev.excluded_knowledge || []) {
      card.append(el("div", "bp-warn", `${ex.name}: ${ex.reason}`));
    }
    const acts = el("div", "acts-row");
    if (prev.empty) {
      card.append(el("p", "muted", uiText("bundle_empty_note")));
    } else {
      acts.append(mainBtn(uiText("bundle_download_btn"), async () => {
        const exclParam = excl.size ? `&exclude=${encodeURIComponent([...excl].sort().join(","))}` : "";
        const r = await fetch(`/api/project-bundle?project=${encodeURIComponent(project)}&confirm=1${exclParam}`, {
          headers: { "X-Chorastra-Token": TOKEN },
        });
        if (r.status !== 200) {
          const err = await r.json().catch(() => ({}));
          msg.className = "note err";
          msg.textContent = err.error || uiText("error_generic");
          return;
        }
        const blob = await r.blob(), url = URL.createObjectURL(blob), a = el("a");
        a.href = url; a.download = `${project.replace(/[^\w.-]+/g, "_")}-chorastra.zip`;
        document.body.append(a); a.click(); a.remove();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
        slot.textContent = "";
        msg.className = "note ok";
        msg.textContent = uiText("bundle_exported_ok", { project });
      }, "go", "h:bundle-dl"));
    }
    acts.append(ghostBtn(uiText("cancel"), () => { slot.textContent = ""; }, "h:bundle-cancel"));
    card.append(acts);
    slot.append(card);
  };
  const btnRow = el("div", "acts-row");
  btnRow.append(
    mainBtn(uiText("bundle_export_btn"), showPreview, "", "h:bundle-exp"),
    ghostBtn(uiText("bundle_import_btn"), () => fin.click(), "h:bundle-imp"),
  );
  sec.append(head, el("p", "muted", uiText("bundle_help")), btnRow, fin, slot, msg);
  return sec;
}
function crewEl(p) {
  const s = settingsCache[p], box = el("div", "crew");
  if (!s) { box.append(el("span", "muted", uiText("reading"))); return box; }
  const chip = n => { const x = el("span", "p"), o = icon("o-proj"); o.style.color = n === s.orquestacion.cadena[0] ? "#f0b046" : (S.providers.find(q => q.name === n) || {}).commercial ? "#c9a45c" : "#a89a7c"; x.append(o, nice(n)); return x; };
  const r1 = el("div"); r1.append(el("em", null, uiText("orchestrates_cap")));
  const [first, ...rest] = s.orquestacion.cadena;
  if (first) { const c = el("button", "p pick"); c.type = "button"; c.id = "crewOrch"; c.dataset.k = "crew:orch"; c.title = uiText("change_orchestrator_short");
    const o = icon("o-proj"); o.style.color = "#f0b046"; c.append(o, nice(first), icon("i-down"));
    c.onclick = e => { e.stopPropagation(); orchMenu(c, p); }; r1.append(c); }
  if (rest.length) { r1.append(el("span", null, uiText("if_no_quota"))); rest.forEach((n, i) => r1.append(el("span", "p", nice(n) + (i < rest.length - 1 ? "," : "")))); }
  const r2 = el("div"); r2.append(el("em", null, uiText("executors_cap"))); s.orquestacion.ejecutores.forEach(n => r2.append(chip(n)));
  const r3 = el("div"); r3.append(el("em", null, uiText("permissions")), permLabel(s.permisos.modo));
  box.append(r1, r2, r3); return box;
}
async function addKnowledge(list) {
  const out = [];
  for (const f of list) { try { await uploadText(f, view.project); out.push(uiText("file_added", { name: f.name })); } catch (e) { out.push(String(e.message || e)); } }
  $("v-page").dataset.k = ""; await renderPage();
  const n = $("knowMsg"); if (n) n.textContent = out.join(" · ");
}
