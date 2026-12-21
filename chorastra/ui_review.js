(() => {
  "use strict";
  const reviewText = (key, values) => globalThis.chorastraLocale?.text(key, values) ?? key;

  const CSS = `
    .rv-bd { position: fixed; inset: 0; background: rgba(8, 12, 23, .72); z-index: 50; }
    .rv-dr { position: fixed; top: 0; right: 0; bottom: 0; width: 60%; min-width: min(520px, 100%); max-width: 100%;
      background: var(--night, var(--bg)); border-left: 1px solid var(--brass-dim, var(--edge));
      display: flex; flex-direction: column; z-index: 51;
      box-shadow: 0 24px 60px -24px #000; font: 14px/1.5 var(--serif-s, var(--sans)); color: var(--parch, var(--tx)); }
    @media (max-width: 900px) { .rv-dr { width: 100%; } }
    .rv-dr.rv-inline { position: static; width: 100%; min-width: 0; height: 100%;
      border: 0; background: transparent; box-shadow: none; }
    .rv-inline .rv-hd, .rv-inline .rv-body, .rv-inline .rv-ft { padding-inline: 12px; }
    .rv-inline .rv-title { overflow-wrap: anywhere; }

    .rv-dr button,
    #c-agent button { background: none; border: 1px solid var(--brass-dim, var(--edge)); border-radius: 2px;
      color: var(--parch, var(--tx)); font: 14px/1.5 var(--serif-s, var(--sans)); box-shadow: none; }
    .rv-dr button:hover:not(:disabled),
    #c-agent button:hover:not(:disabled) { border-color: var(--brass, var(--amber)); }
    .rv-dr :focus-visible,
    #c-agent :focus-visible { outline: 1px solid var(--amber); outline-offset: 3px; }

    .rv-hd { padding: 14px 16px; border-bottom: 1px solid var(--brass-line, var(--edge)); background: var(--plate, var(--pane));
      display: flex; flex-direction: column; gap: 6px; }
    .rv-top { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
    .rv-title { font: 600 17px/1.35 var(--serif-h, var(--sans)); color: var(--parch, var(--tx)); margin-right: auto; }
    .rv-badge { font: italic 13px/1.4 var(--serif-s, var(--sans)); padding: 1px 6px;
      border: 1px solid var(--brass-line, var(--edge)); border-radius: 2px; color: var(--muted, var(--dim)); }
    .rv-badge.ok { color: var(--ok); border-color: var(--ok); }
    .rv-badge.bad { color: var(--bad); border-color: var(--bad); }
    .rv-badge.live { color: var(--live); border-color: var(--live); }
    .rv-plus,
    .rv-minus { font: 14px/1.5 var(--num, var(--sans)); font-variant-numeric: tabular-nums; }
    .rv-plus { color: var(--ok); }
    .rv-minus { color: var(--bad); }
    .rv-meta { font: italic 13px/1.5 var(--serif-s, var(--sans)); color: var(--muted, var(--dim)); word-break: break-all; }
    .rv-dirty { font: italic 13px/1.5 var(--serif-s, var(--sans)); color: var(--amber); }
    .rv-close { padding: 1px 8px; border-color: var(--brass-dim, var(--edge)); }

    .rv-body { flex: 1; min-height: 0; overflow: auto; padding: 14px 16px; display: flex; flex-direction: column; gap: 14px; }
    .rv-box { border: 1px solid var(--brass-line, var(--edge)); background: var(--plate, var(--pane)); border-radius: 2px; box-shadow: none; }
    .rv-box-h { padding: 6px 10px; border-bottom: 1px solid var(--brass-line, var(--edge));
      font: italic 13px/1.5 var(--serif-s, var(--sans)); color: var(--muted, var(--dim));
      display: flex; align-items: center; gap: 8px; background: var(--plate-2, var(--raise)); }
    .rv-stream { list-style: none; margin: 0; padding: 7px 10px; max-height: 150px; overflow: auto;
      font: 12.5px/1.65 var(--code, var(--mono)); }
    .rv-stream li { padding: 1px 0; white-space: pre-wrap; word-break: break-word; }
    .rv-st { width: 16px; text-align: center; font-weight: 700; flex-shrink: 0; }
    .rv-st.A { color: var(--ok); }
    .rv-st.M { color: var(--amber); }
    .rv-st.D { color: var(--bad); }
    .rv-bin { font: italic 13px/1.4 var(--serif-s, var(--sans)); color: var(--muted, var(--dim));
      border: 1px solid var(--brass-line, var(--edge)); padding: 0 5px; border-radius: 2px; }

    .rv-changes { display: grid; gap: 6px; min-width: 0; }
    .rv-diff { border: 1px solid var(--brass-line, var(--edge)); background: var(--plate, var(--pane));
      border-radius: 2px; overflow: hidden; box-shadow: none; }
    .rv-card-top { position: relative; }
    .rv-card-top > input { position: absolute; z-index: 1; top: 10px; left: 8px; margin: 0; accent-color: var(--amber); }
    .rv-dh { cursor: pointer; padding: 6px 8px 6px 29px; background: var(--plate-2, var(--raise));
      display: flex; align-items: center; gap: 8px; font: 14px/1.5 var(--serif-s, var(--sans)); }
    .rv-dh::before { content: "▸"; color: var(--muted, var(--dim)); }
    .rv-card[open] .rv-dh::before { content: "▾"; }
    .rv-dh::-webkit-details-marker { display: none; }
    .rv-dh-path { font: 600 12.5px/1.65 var(--code, var(--mono)); flex: 1; min-width: 0; overflow-wrap: anywhere; }
    .rv-hunk { border-top: 1px solid var(--brass-line, var(--edge)); }
    .rv-hunk:first-of-type { border-top: 0; }
    .rv-hh { padding: 5px 10px; background: var(--plate-2, var(--raise)); color: var(--muted, var(--dim)); overflow-wrap: anywhere;
      font: italic 13px/1.5 var(--serif-s, var(--sans)); display: flex; align-items: center; gap: 8px; }
    .rv-lines { font: 12.5px/1.65 var(--code, var(--mono)); }
    .rv-line { display: grid; grid-template-columns: 4ch 4ch 2ch minmax(0, 1fr); padding: 0 5px;
      white-space: pre-wrap; overflow-wrap: anywhere; }
    .rv-line.add { background: #9cc98a29; }
    .rv-line.del { background: #e8735e29; }
    .rv-line.ctx { color: var(--muted, var(--dim)); }
    .rv-line.noeol { color: var(--muted, var(--dim)); font-style: italic; }
    .rv-ln { color: var(--faint, var(--idle)); font-family: var(--num, var(--sans)); font-variant-numeric: tabular-nums;
      text-align: right; padding-right: 8px; user-select: none; }
    .rv-sig { text-align: center; user-select: none; }
    .rv-line.add :is(.rv-sig, .rv-code) { color: var(--ok); }
    .rv-line.del :is(.rv-sig, .rv-code) { color: var(--bad); }
    .rv-line:is(.add, .del) .rv-sig { font-weight: 700; }
    .rv-code { min-width: 0; }
    .rv-tok-kw { color: var(--brass, var(--amber)); }
    .rv-tok-str { color: var(--ok); }
    .rv-tok-com { color: var(--faint, var(--idle)); font-style: italic; }
    .rv-tok-num { color: var(--live); }

    @keyframes rv-in { from { opacity: 0; transform: translateY(4px); } to { opacity: 1; transform: translateY(0); } }
    .rv-diff.rv-anim .rv-line.rv-chg { animation: rv-in 180ms ease-out both; animation-delay: var(--rv-d, 0ms); }
    @media (prefers-reduced-motion: reduce) {
      .rv-diff.rv-anim .rv-line.rv-chg { animation: none !important; }
    }

    .rv-ft { padding: 12px 16px; border-top: 1px solid var(--brass-line, var(--edge)); background: var(--plate, var(--pane));
      display: flex; flex-direction: column; gap: 8px; }
    .rv-actions { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
    .rv-apply,
    .rv-dr .rv-apply { background: var(--brass, var(--amber)); border-color: var(--brass, var(--amber));
      color: #1b1407; font-weight: 600; border-radius: 2px; }
    .rv-dr .rv-apply:hover:not(:disabled) { background: #d8b46c; border-color: #d8b46c; color: #1b1407; }
    .rv-discard,
    .rv-dr .rv-discard { background: none; border-color: var(--bad); color: var(--bad); border-radius: 2px; }
    .rv-dr .rv-discard:hover:not(:disabled) { border-color: var(--bad); color: var(--bad); background: #e8735e17; }
    .rv-msg { font: 14px/1.5 var(--serif-s, var(--sans)); color: var(--parch, var(--tx)); }
    .rv-msg.bad { color: var(--bad); }
    .rv-msg.ok { color: var(--ok); }
    .rv-conflicts { list-style: none; margin: 0; padding: 0; font: 12.5px/1.65 var(--code, var(--mono)); color: var(--bad); }
    .rv-empty { color: var(--muted, var(--dim)); font: italic 13px/1.5 var(--serif-s, var(--sans)); padding: 8px 10px; }
    .rv-pruebas pre { max-height: 180px; overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere;
      font: 12px/1.5 var(--code, var(--mono)); margin: 4px 0; }
    .rv-pruebas .ok { color: var(--ok); }
    .rv-pruebas .bad { color: var(--bad); }
    .rv-verify { padding: 6px 10px; border: 1px solid var(--brass-line, var(--edge)); border-radius: 2px;
      font: 13px/1.45 var(--serif-s, var(--sans)); }
    .rv-verify.ok { color: var(--ok); border-color: var(--ok); background: #9cc98a14; }
    .rv-verify.bad { color: var(--bad); border-color: var(--bad); background: #e8735e17; }
    .rv-undo-preview { margin-top: 6px; padding: 8px 10px; border: 1px solid var(--brass-line, var(--edge));
      background: var(--plate-2, var(--raise)); border-radius: 2px; display: flex; flex-direction: column; gap: 6px; }
    .rv-undo-title { font: 600 13px/1.4 var(--serif-s, var(--sans)); color: var(--parch, var(--tx)); }
    .rv-undo-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 3px;
      font: 12.5px/1.5 var(--code, var(--mono)); }
    .rv-undo-item.restore, .rv-undo-item.recreate { color: var(--ok); }
    .rv-undo-item.delete { color: var(--amber); }
    .rv-undo-item.noop { color: var(--muted, var(--dim)); }
    .rv-undo-item.conflict { color: var(--bad); }
    .rv-undo-acts { display: flex; gap: 8px; flex-wrap: wrap; align-items: center; }

    /* formulario de agente en compositor */
    #c-agent { margin-top: 8px; font: italic 13px/1.5 var(--serif-s, var(--sans)); color: var(--muted, var(--dim)); }
    #c-agent summary { cursor: pointer; color: var(--muted, var(--dim)); display: inline-block; }
    #c-agent[open] summary { color: var(--brass, var(--amber)); }
    .rv-form { margin-top: 6px; padding: 10px 12px; border: 1px solid var(--brass-line, var(--edge));
      background: var(--plate, var(--pane)); border-radius: 2px; display: flex; flex-direction: column; gap: 8px;
      color: var(--parch, var(--tx)); font: 14px/1.5 var(--serif-s, var(--sans)); box-shadow: none; }
    .rv-form-row { display: flex; gap: 6px; flex-wrap: wrap; align-items: center; }
    .rv-form-row input[type=text] { flex: 1; min-width: 260px; }
    .rv-form input,
    .rv-form select { background: var(--night, var(--bg)); border: 1px solid var(--brass-dim, var(--edge));
      border-radius: 2px; color: var(--parch, var(--tx)); font: 14px/1.5 var(--serif-s, var(--sans)); box-shadow: none; }
    .rv-form input[type=number] { font-family: var(--num, var(--sans)); font-variant-numeric: tabular-nums; }
    .rv-form input[type=checkbox] { accent-color: var(--brass, var(--amber)); }
    .rv-form textarea { width: 100%; background: var(--night, var(--bg)); border: 1px solid var(--brass-dim, var(--edge));
      border-radius: 2px; padding: 5px 8px; resize: vertical; min-height: 44px;
      font: 14px/1.5 var(--serif-s, var(--sans)); color: var(--parch, var(--tx)); box-shadow: none; }
    .rv-form input::placeholder,
    .rv-form textarea::placeholder { color: var(--muted, var(--dim)); font: italic 13px/1.5 var(--serif-s, var(--sans)); }
    .rv-form-go,
    #c-agent .rv-form-go { background: var(--brass, var(--amber)); border-color: var(--brass, var(--amber));
      color: #1b1407; font-weight: 600; margin-left: auto; border-radius: 2px; }
    #c-agent .rv-form-go:hover:not(:disabled) { background: #d8b46c; border-color: #d8b46c; color: #1b1407; }
    .rv-form-msg { font: italic 13px/1.5 var(--serif-s, var(--sans)); color: var(--amber); }
    .rv-form-msg.ok { color: var(--ok); }
  `;

  const KW = new Set([
    "def", "class", "return", "import", "from", "as", "if", "elif", "else", "for", "while",
    "break", "continue", "try", "except", "finally", "raise", "with", "yield", "async",
    "await", "pass", "None", "True", "False", "and", "or", "not", "in", "is", "lambda",
    "function", "const", "let", "var", "export", "default", "switch", "case", "new",
    "this", "typeof", "null", "undefined", "true", "false", "throw", "catch", "of",
  ]);
  const PY_EXT = /\.(py|pyw|sh|bash|yml|yaml|toml|ini|cfg|rb)$/i;
  const JS_EXT = /\.(js|mjs|cjs|ts|tsx|jsx|json|css|c|cc|cpp|h|rs|go|java)$/i;

  function injectCss() {
    if (document.getElementById("rv-css")) return;
    const s = document.createElement("style");
    s.id = "rv-css";
    s.textContent = CSS;
    document.head.appendChild(s);
  }

  function highlightLine(text, path) {
    const frag = document.createDocumentFragment();
    if (!text || text.length > 2000) {
      frag.append(text || "");
      return frag;
    }
    const com = PY_EXT.test(path) ? "#[^\\n]*" : JS_EXT.test(path) ? "//[^\\n]*" : "(?:#|//)[^\\n]*";
    const re = new RegExp(`(${com})|("(?:\\\\.|[^"\\\\])*"|'(?:\\\\.|[^'\\\\])*'|\`(?:\\\\.|[^\`\\\\])*\`)|(\\b0x[0-9a-fA-F]+\\b|\\b\\d+(?:\\.\\d+)?\\b)|(\\b[A-Za-z_]\\w*\\b)`, "g");
    let idx = 0;
    let m;
    while ((m = re.exec(text)) !== null) {
      if (m.index > idx) frag.append(text.slice(idx, m.index));
      const tok = m[0];
      if (m[1]) frag.append(el("span", "rv-tok-com", tok));
      else if (m[2]) frag.append(el("span", "rv-tok-str", tok));
      else if (m[3]) frag.append(el("span", "rv-tok-num", tok));
      else if (m[4] && KW.has(tok)) frag.append(el("span", "rv-tok-kw", tok));
      else frag.append(tok);
      idx = m.index + tok.length;
    }
    if (idx < text.length) frag.append(text.slice(idx));
    return frag;
  }

  const STATUS_CHAR = { added: "A", modified: "M", deleted: "D" };
  const FOCUS_SEL = 'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])';

  let st = null;
  const pendingChanges = new Map();

  function fetchChanges(taskId) {
    if (!pendingChanges.has(taskId)) {
      const request = api("/api/changes?task=" + encodeURIComponent(taskId))
        .finally(() => pendingChanges.delete(taskId));
      pendingChanges.set(taskId, request);
    }
    return pendingChanges.get(taskId);
  }

  function clearTimers() {
    if (!st) return;
    if (st.streamTimer) { clearTimeout(st.streamTimer); st.streamTimer = null; }
    if (st.animTimer) { clearTimeout(st.animTimer); st.animTimer = null; }
  }

  function close() {
    if (!st) return;
    const prev = st.prevFocus;
    clearTimers();
    if (st.onKey) document.removeEventListener("keydown", st.onKey, true);
    document.removeEventListener("visibilitychange", st.onVis);
    if (st.bd && st.bd.parentNode) st.bd.parentNode.removeChild(st.bd);
    if (st.dr && st.dr.parentNode) st.dr.parentNode.removeChild(st.dr);
    st = null;
    if (prev && document.contains(prev)) prev.focus();
  }

  function appliedCount(applied) {
    if (!applied) return 0;
    if (Array.isArray(applied)) return applied.length;
    if (Array.isArray(applied.applied)) return applied.applied.length;
    return 0;
  }

  function testLabel(result) {
    return !result ? reviewText("tests_not_run") : result.rc === 0 ? reviewText("tests_passed") : reviewText("tests_failed");
  }

  function testAction(taskId, scope, saved, onResult) {
    injectCss();
    const box = el("div", "rv-pruebas");
    const button = el("button", "ghost", scope === "copia" ? reviewText("test_copy") : reviewText("test_live_folder"));
    button.type = "button";
    const display = el("div");
    display.setAttribute("aria-live", "polite");
    const show = result => {
      display.replaceChildren();
      if (!result) return;
      display.append(el("div", result.rc === 0 ? "ok" : "bad", `${testLabel(result)} · ${result.duracion} s`));
      if (result.salida) {
        const detail = el("details");
        detail.append(el("summary", null, reviewText("test_output")), el("pre", null, result.salida));
        display.append(detail);
      }
    };
    show(saved);
    button.onclick = async () => {
      button.disabled = true;
      display.textContent = reviewText("running_tests");
      try {
        const request = { task: taskId, scope };
        let [code, data] = await api("/api/pruebas", request);
        if (code !== 200) throw Error(data.error);
        if (!data.resultado) {
          if (!data.sugerencia) throw Error(reviewText("configure_tests"));
          if (!confirm(reviewText("confirm_test_command", {project: data.project, command: JSON.stringify(data.sugerencia)}))) {
            show(saved);
            return;
          }
          const [status, settings] = await api("/api/settings", { project: data.project, pruebas: data.sugerencia });
          if (status !== 200) throw Error(settings.error);
          [code, data] = await api("/api/pruebas", request);
          if (code !== 200 || !data.resultado) throw Error(data.error || reviewText("test_failed_to_run"));
        }
        saved = data.resultado;
        show(saved);
        onResult?.(saved);
        if (typeof poll === "function") poll();
      } catch (e) {
        display.replaceChildren(el("div", "bad", e.message));
      } finally {
        button.disabled = false;
      }
    };
    box.append(button, display);
    return box;
  }

  function undoReasonText(reason) {
    const keys = {
      modified_by_user: "undo_reason_modified",
      deleted_by_user: "undo_reason_deleted",
      recreated_by_user: "undo_reason_recreated",
      replaced_with_dir: "undo_reason_dir",
      missing_backup: "undo_reason_missing_backup",
      already_reverted: "undo_reason_already",
    };
    return keys[reason] ? reviewText(keys[reason]) : String(reason || "");
  }

  function undoAction(taskId, onDone) {
    injectCss();
    const box = el("div", "rv-pruebas");
    const button = el("button", "ghost", reviewText("undo_applied_btn"));
    button.type = "button";
    const display = el("div");
    display.setAttribute("aria-live", "polite");
    button.onclick = async () => {
      button.disabled = true;
      display.replaceChildren(el("div", null, reviewText("undo_loading_preview")));
      try {
        const [code, preview] = await api("/api/undo?task=" + encodeURIComponent(taskId));
        if (code !== 200) throw Error((preview && preview.error) || reviewText("undo_preview_error"));
        const wrap = el("div", "rv-undo-preview");
        wrap.append(el("div", "rv-undo-title", reviewText("undo_preview_title")));
        const list = el("ul", "rv-undo-list");
        const labels = {
          restore: "undo_action_restore",
          recreate: "undo_action_recreate",
          delete: "undo_action_delete",
          noop: "undo_action_noop",
        };
        for (const item of preview.items || []) {
          const text = item.action === "conflict"
            ? reviewText("undo_conflict_item", { path: item.path, reason: undoReasonText(item.reason) })
            : `${item.path}: ${reviewText(labels[item.action] || "undo_action_noop")}`;
          list.append(el("li", `rv-undo-item ${item.action}`, text));
        }
        wrap.append(list);
        const conflicts = preview.conflicts || [];
        const revertible = preview.revertible || [];
        if (conflicts.length) {
          wrap.append(el("div", "bad", reviewText("undo_preserves_user_work")));
        }
        const acts = el("div", "rv-undo-acts");
        if (revertible.length) {
          const confirmBtn = el("button", "rv-discard", reviewText("undo_confirm_btn"));
          confirmBtn.type = "button";
          confirmBtn.onclick = async () => {
            confirmBtn.disabled = true;
            cancelBtn.disabled = true;
            try {
              const [uCode, res] = await api("/api/undo", { task: taskId, confirm: true });
              if (uCode !== 200) throw Error((res && res.error) || reviewText("undo_error"));
              display.replaceChildren();
              const reverted = res.reverted || [];
              const resConflicts = res.conflicts || [];
              display.append(el("div", reverted.length ? "ok" : resConflicts.length ? "bad" : "",
                reviewText("undo_done_summary", { count: reverted.length })));
              if (resConflicts.length) {
                const cList = el("ul", "rv-undo-list");
                for (const c of resConflicts) {
                  cList.append(el("li", "rv-undo-item conflict",
                    reviewText("undo_conflict_item", { path: c.path, reason: undoReasonText(c.reason) })));
                }
                display.append(cList);
              }
              onDone?.(res);
              if (typeof poll === "function") poll();
            } catch (e) {
              display.replaceChildren(el("div", "bad", e.message));
            }
          };
          acts.append(confirmBtn);
        } else {
          wrap.append(el("div", conflicts.length ? "bad" : "",
            reviewText(conflicts.length ? "undo_only_conflicts" : "undo_nothing")));
        }
        const cancelBtn = el("button", "ghost", reviewText("undo_cancel_btn"));
        cancelBtn.type = "button";
        cancelBtn.onclick = () => { display.replaceChildren(); };
        acts.append(cancelBtn);
        wrap.append(acts);
        display.replaceChildren(wrap);
      } catch (e) {
        display.replaceChildren(el("div", "bad", e.message));
      } finally {
        button.disabled = false;
      }
    };
    box.append(button, display);
    return box;
  }

  function renderVerifyBanner() {
    if (!st || !st.verifyBox) return;
    st.verifyBox.replaceChildren();
    if (!st.data || st.data.discarded || st.streamLive) return;
    const violations = st.data.scope_violations || [];
    if (violations.length) {
      const sample = violations.slice(0, 5).map(v => v.path).join(", ") + (violations.length > 5 ? ` (+${violations.length - 5})` : "");
      const warn = el("div", "rv-verify bad", reviewText("scope_banner_warn", { count: violations.length, files: sample }));
      warn.setAttribute("role", "alert");
      st.verifyBox.append(warn);
    }
    const verify = st.data.pruebas?.copia;
    if (!verify) return;
    const ok = verify.rc === 0;
    const key = ok ? "verify_banner_ok" : "verify_banner_fail";
    const banner = el("div", `rv-verify ${ok ? "ok" : "bad"}`,
      reviewText(key, { rc: verify.rc, duration: verify.duracion ?? 0 }));
    banner.setAttribute("role", "status");
    st.verifyBox.append(banner);
  }

  function renderTests() {
    st.testsBox.replaceChildren();
    renderVerifyBanner();
    if (st.data.discarded || st.streamLive) return;
    const scope = appliedCount(st.data.applied) ? "real" : "copia";
    const cur = st;
    st.testsBox.append(testAction(st.taskId, scope, st.data.pruebas?.[scope], result => {
      if (st === cur) {
        (cur.data.pruebas ||= {})[scope] = result;
        renderHeader(cur.data);
        renderVerifyBanner();
      }
    }));
    if (scope === "real" && st.data.undo_available) {
      st.testsBox.append(undoAction(st.taskId, () => {
        if (st === cur) loadChanges(st.taskId, false);
      }));
    }
    if (scope === "real" && !st.data.undone?.undone) {
      st.testsBox.append(commitAction(st.taskId, st.data.objective, st.data.commit));
    }
    if (st.data.reiniciar) st.testsBox.append(restartAction(st.taskId));
  }

  function restartAction(tid) {
    const box = el("div", "rv-pruebas");
    const status = el("div", null, reviewText("restart_notice"));
    const action = el("button", "ghost", reviewText("restart"));
    action.type = "button";
    let force = false, retry = false;
    action.onclick = async () => {
      if (!confirm(retry ? reviewText("restart_server_question") : force ? reviewText("force_restart_question") : reviewText("test_restart_question"))) return;
      action.disabled = true;
      status.textContent = retry || force ? reviewText("restarting") : reviewText("testing_restart");
      try {
        const [code, result] = await api(retry ? "/api/app-retry" : "/api/app-restart", { task: tid, force, confirm: true });
        if (code === 200 && result.ready) { location.reload(); return; }
        status.textContent = result.error || reviewText("restart_failed");
        if (result.resultado?.salida) status.append(el("pre", null, result.resultado.salida));
        force = result.force_allowed === true;
        retry = code === 200 && result.ready === false;
        action.textContent = retry ? reviewText("retry") : force ? reviewText("restart_anyway") : reviewText("restart");
      } catch (e) {
        status.textContent = e.message;
      } finally {
        action.disabled = false;
      }
    };
    box.append(status, action);
    return box;
  }

  function commitAction(tid, objective, committed) {
    if (committed) return el("div", "rv-msg ok", `${reviewText("commit_label")} ${committed.sha.slice(0, 12)}`);
    const detail = el("details");
    detail.append(el("summary", null, reviewText("commit_label")));
    const input = el("textarea"), button = el("button", "ghost", reviewText("review_commit"));
    input.value = (objective || reviewText("default_commit_message")).trim().split(/\r?\n/, 1)[0].slice(0, 100);
    input.setAttribute("aria-label", reviewText("commit_message"));
    button.type = "button";
    button.onclick = async () => {
      const args = { tarea: tid, mensaje: input.value.trim() };
      if (!args.mensaje) { input.focus(); return; }
      if (typeof run === "function") return run("commit-tarea", args, result => {
        detail.replaceWith(el("div", "rv-msg ok", result.out));
        if (st?.taskId === tid) loadChanges(tid, false);
      });
      const [status, preview] = await api("/api/run", { id: "commit-tarea", args });
      if (status !== 200 || !preview.confirm || !confirm(preview.preview)) return;
      const [code, result] = await api("/api/run", { id: "commit-tarea", args, confirm: true });
      detail.append(el("div", code === 200 && result.ok ? "rv-msg ok" : "rv-msg bad", result.out || result.error));
      if (st?.taskId === tid) loadChanges(tid, false);
    };
    detail.append(input, button);
    return detail;
  }

  function renderHeader(data) {
    if (!st) return;
    const files = data.files || [];
    let plus = 0;
    let minus = 0;
    for (const f of files) { plus += f.plus || 0; minus += f.minus || 0; }
    st.topRow.textContent = "";
    st.topRow.append(el("span", "rv-title", reviewText("changes")));
    st.topRow.append(el("span", "rv-badge", data.mode === "worktree" ? reviewText("mode_worktree") : reviewText("mode_copy")));
    const tot = el("span", "rv-badge");
    tot.append(el("span", "rv-plus", `+${plus}`), " ", el("span", "rv-minus", `−${minus}`));
    st.topRow.append(tot);
    if (data.discarded) st.topRow.append(el("span", "rv-badge bad", reviewText("discarded")));
    else if (data.undone?.undone) st.topRow.append(el("span", "rv-badge", reviewText("undone_badge")));
    else {
      const nApp = appliedCount(data.applied);
      if (nApp > 0) st.topRow.append(el("span", "rv-badge ok", reviewText("applied_count", { count: nApp })));
      if (data.pruebas?.copia) {
        const ok = data.pruebas.copia.rc === 0;
        st.topRow.append(el("span", ok ? "rv-badge ok" : "rv-badge bad",
          reviewText(ok ? "verify_badge_ok" : "verify_badge_fail")));
      }
    }
    if (st.streamLive) st.topRow.append(el("span", "rv-badge live", reviewText("live")));
    st.topRow.append(st.closeBtn);

    st.metaRow.textContent = reviewText("real_folder", {folder: data.folder || "?"});
    const dirty = data.dirty || [];
    if (dirty.length) {
      st.dirtyRow.hidden = false;
      const sample = dirty.slice(0, 5).join(", ") + (dirty.length > 5 ? ` (+${dirty.length - 5})` : "");
      st.dirtyRow.textContent = reviewText("dirty_copy_warning", { files: sample });
    } else {
      st.dirtyRow.hidden = true;
      st.dirtyRow.textContent = "";
    }
  }

  function renderChanges(data, animate) {
    if (!st) return;
    const previous = new Map(st.fileControls.map(control => [control.file.path, control]));
    st.data = data;
    st.fileControls = [];
    renderHeader(data);
    renderTests();
    st.changesBox.textContent = "";

    const files = data.files || [];
    const disabled = Boolean(data.discarded || st.streamLive);
    st.applyBtn.disabled = disabled || !files.length;
    st.discardBtn.disabled = disabled;

    if (!files.length) {
      st.changesBox.append(el("div", "rv-box rv-empty", data.discarded ? reviewText("copy_discarded") : reviewText("no_base_changes")));
      return;
    }

    const diffsFrag = document.createDocumentFragment();
    const diffBoxes = [];
    const blockedPaths = new Set((data.scope_violations || []).map(v => v.path));

    files.forEach(f => {
      const ch = STATUS_CHAR[f.status] || "M";
      const outOfScope = blockedPaths.has(f.path);

      const fCb = document.createElement("input");
      fCb.type = "checkbox";
      fCb.checked = !outOfScope;
      fCb.disabled = disabled || outOfScope;
      fCb.setAttribute("aria-label", reviewText("select_file", {path: f.path}));

      const hunkControls = [];
      fCb.onchange = () => {
        fCb.indeterminate = false;
        for (const hc of hunkControls) hc.cb.checked = fCb.checked;
      };

      const syncFromHunks = () => {
        if (!hunkControls.length) return;
        const on = hunkControls.filter(hc => hc.cb.checked).length;
        const all = on === hunkControls.length;
        const some = on > 0 && !all;
        fCb.checked = all;
        fCb.indeterminate = some;
      };

      const diffBox = el("section", "rv-diff" + (animate ? " rv-anim" : ""));
      diffBoxes.push(diffBox);
      const top = el("div", "rv-card-top"), card = el("details", "rv-card"), dh = el("summary", "rv-dh");
      card.open = previous.get(f.path)?.card.open ?? false;
      dh.append(el("span", `rv-st ${ch}`, ch), el("span", "rv-dh-path", f.path));
      if (f.binary) dh.append(el("span", "rv-bin", reviewText("binary")));
      if (outOfScope) dh.append(el("span", "rv-badge bad", reviewText("scope_badge_blocked")));
      dh.append(el("span", "rv-plus", `+${f.plus}`), el("span", "rv-minus", `−${f.minus}`));
      card.append(dh);
      top.append(fCb, card);
      diffBox.append(top);

      if (f.binary) {
        card.append(el("div", "rv-empty", reviewText("binary_full")));
      } else if (!f.hunks?.length) {
        card.append(el("div", "rv-empty", reviewText("no_line_changes")));
      } else {
        let chgIdx = 0;
        for (const h of f.hunks || []) {
          const hBox = el("div", "rv-hunk");
          const hh = el("div", "rv-hh");
          const hCb = document.createElement("input");
          hCb.type = "checkbox";
          hCb.checked = !outOfScope;
          hCb.disabled = disabled || outOfScope;
          hCb.setAttribute("aria-label", reviewText("select_hunk", {id: h.id, path: f.path}));
          hCb.onchange = syncFromHunks;
          hunkControls.push({ id: h.id, cb: hCb });
          hh.append(hCb, el("span", null, h.header));
          hBox.append(hh);

          const linesEl = el("div", "rv-lines");
          let oldLn = h.old_start;
          let newLn = h.new_start;
          for (const pair of h.lines || []) {
            const op = pair[0];
            const txt = pair[1];
            let cls = "ctx";
            let oStr = "";
            let nStr = "";
            let sig = " ";
            if (op === "+") {
              cls = "add rv-chg";
              nStr = String(newLn++);
              sig = "+";
            } else if (op === "-") {
              cls = "del rv-chg";
              oStr = String(oldLn++);
              sig = "−";
            } else if (op === "\\") {
              cls = "noeol";
              sig = "";
            } else {
              oStr = String(oldLn++);
              nStr = String(newLn++);
            }
            const row = el("div", `rv-line ${cls}`);
            if (op === "+" || op === "-") {
              row.style.setProperty("--rv-d", Math.min(chgIdx * 20, 220) + "ms");
              chgIdx++;
            }
            const code = el("span", "rv-code");
            if (op === "\\") code.textContent = txt;
            else code.append(highlightLine(txt, f.path));
            row.append(el("span", "rv-ln", oStr), el("span", "rv-ln", nStr), el("span", "rv-sig", sig), code);
            linesEl.append(row);
          }
          hBox.append(linesEl);
          card.append(hBox);
        }
      }

      st.fileControls.push({ file: f, fCb, hunkControls, card });
      diffsFrag.append(diffBox);
    });

    st.changesBox.append(diffsFrag);
    if (animate) {
      if (st.animTimer) clearTimeout(st.animTimer);
      st.animTimer = setTimeout(() => {
        for (const box of diffBoxes) box.classList.remove("rv-anim");
        if (st) st.animTimer = null;
      }, 450);
    }
  }

  async function loadChanges(taskId, animate) {
    const cur = st;
    if (!cur || cur.taskId !== taskId) return;
    const request = ++cur.changeRequest;
    try {
      const [code, data] = await fetchChanges(taskId);
      if (st !== cur || request !== cur.changeRequest) return;
      if (code === 404 && st.streamLive) {
        st.changesBox.textContent = "";
        st.changesBox.append(el("div", "rv-box rv-empty", reviewText("preparing_copy")));
        return;
      }
      if (code !== 200) {
        st.changesBox.textContent = "";
        st.changesBox.append(el("div", "rv-box rv-empty", (data && data.error) || reviewText("cannot_load_changes")));
        return;
      }
      renderChanges(data, animate);
    } catch (e) {
      if (st !== cur || request !== cur.changeRequest) return;
      st.changesBox.textContent = "";
      st.changesBox.append(el("div", "rv-box rv-empty", String(e.message || e)));
    }
  }

  async function pollStream() {
    const cur = st;
    if (!cur || cur.streamPolling) return;
    cur.streamPolling = true;
    cur.streamTimer = null;
    try {
      const [code, res] = await api(`/api/agent/stream?task=${encodeURIComponent(cur.taskId)}&offset=${cur.streamOffset}`);
      if (!st || st !== cur) return;
      if (code !== 200) {
        cur.streamLive = false;
        cur.streamDot.className = "rv-badge";
        cur.streamDot.textContent = reviewText("no_events");
        return;
      }
      const lines = res.lines || [];
      if (lines.length) {
        cur.streamBox.hidden = false;
        const empty = cur.streamList.querySelector(".rv-empty");
        if (empty) empty.remove();
        for (const line of lines) cur.streamList.append(el("li", null, line));
        cur.streamList.scrollTop = cur.streamList.scrollHeight;
      }
      if (typeof res.offset === "number") cur.streamOffset = res.offset;
      const prevLive = cur.streamLive;
      cur.streamLive = Boolean(res.live);
      if (cur.streamLive) {
        cur.wasLive = true;
        cur.streamBox.hidden = false;
        cur.streamDot.className = "rv-badge live";
        cur.streamDot.textContent = reviewText("live");
        if (cur.data) renderHeader(cur.data);
        if (!document.hidden) cur.streamTimer = setTimeout(pollStream, 700);
      } else {
        cur.streamDot.className = "rv-badge";
        cur.streamDot.textContent = reviewText("event_finished");
        cur.streamBox.open = false;
        if (cur.wasLive || prevLive) {
          cur.wasLive = false;
          await loadChanges(cur.taskId, true);
          if (typeof poll === "function") poll();
        } else if (cur.data) {
          renderHeader(cur.data);
        }
      }
    } catch (_e) {
      if (st && st === cur && cur.streamLive && !document.hidden) {
        cur.streamTimer = setTimeout(pollStream, 700);
      }
    } finally {
      if (cur) cur.streamPolling = false;
    }
  }

  function buildSelection() {
    if (!st || !st.fileControls) return { selection: {}, files: 0, hunks: 0 };
    const selection = Object.create(null);
    let nFiles = 0;
    let nHunks = 0;
    for (const fc of st.fileControls) {
      const f = fc.file;
      if (fc.fCb.checked && !fc.fCb.indeterminate) {
        selection[f.path] = null;
        nFiles++;
        nHunks += (f.hunks || []).length || 1;
      } else {
        const ids = fc.hunkControls.filter(hc => hc.cb.checked).map(hc => hc.id);
        if (ids.length) {
          selection[f.path] = ids;
          nFiles++;
          nHunks += ids.length;
        }
      }
    }
    return { selection, files: nFiles, hunks: nHunks };
  }

  async function doApply() {
    if (!st || !st.data) return;
    const cur = st;
    const { selection, files, hunks } = buildSelection();
    st.resMsg.className = "rv-msg";
    st.resMsg.textContent = "";
    st.conflictsList.textContent = "";
    if (!files) {
      st.resMsg.className = "rv-msg bad";
      st.resMsg.textContent = reviewText("select_changes");
      return;
    }
    if (!confirm(reviewText("confirm_apply", {
      files: reviewText("confirm_apply_files", { count: files }),
      hunks: reviewText("confirm_apply_blocks", { count: hunks }),
      folder: st.data.folder, tests: testLabel(st.data.pruebas?.copia)}))) return;
    st.applyBtn.disabled = true;
    st.discardBtn.disabled = true;
    try {
      const [code, res] = await api("/api/apply", { task: st.taskId, selection });
      if (st !== cur) {
        if (code === 200 && typeof poll === "function") poll();
        return;
      }
      if (code !== 200) {
        st.resMsg.className = "rv-msg bad";
        st.resMsg.textContent = (res && res.error) || reviewText("apply_changes_error");
        return;
      }
      const applied = res.applied || [];
      const conflicts = res.conflicts || [];
      st.resMsg.className = "rv-msg " + (applied.length ? "ok" : conflicts.length ? "bad" : "");
      st.resMsg.textContent = applied.length
        ? reviewText("applied_summary", { count: applied.length, files: applied.join(", "), plus: res.plus || 0, minus: res.minus || 0 })
        : reviewText("no_files_applied");
      for (const c of conflicts) {
        st.conflictsList.append(el("li", null, reviewText("change_conflict", c)));
      }
      if (st.data && applied.length) {
        st.data.applied = applied;
        renderHeader(st.data);
        renderTests();
        loadChanges(st.taskId, false);
      }
      if (typeof poll === "function") poll();
    } catch (e) {
      if (st === cur) {
        st.resMsg.className = "rv-msg bad";
        st.resMsg.textContent = String(e.message || e);
      }
    } finally {
      if (st === cur && st.data) {
        const dis = Boolean(st.data.discarded);
        st.applyBtn.disabled = dis || !(st.data.files || []).length;
        st.discardBtn.disabled = dis;
      }
    }
  }

  async function doDiscard() {
    if (!st) return;
    const cur = st;
    st.resMsg.className = "rv-msg";
    st.resMsg.textContent = "";
    st.conflictsList.textContent = "";
    if (!confirm(reviewText("confirm_discard", {task: st.taskId}))) return;
    st.applyBtn.disabled = true;
    st.discardBtn.disabled = true;
    try {
      const [code, res] = await api("/api/discard", { task: st.taskId });
      if (st !== cur) {
        if (code === 200 && typeof poll === "function") poll();
        return;
      }
      if (code !== 200) {
        st.resMsg.className = "rv-msg bad";
        st.resMsg.textContent = (res && res.error) || reviewText("discard_copy_error");
        return;
      }
      st.resMsg.className = "rv-msg ok";
      st.resMsg.textContent = reviewText("copy_discarded");
      await loadChanges(st.taskId, false);
      if (typeof poll === "function") poll();
    } catch (e) {
      if (st === cur) {
        st.resMsg.className = "rv-msg bad";
        st.resMsg.textContent = String(e.message || e);
      }
    } finally {
      if (st === cur && st.data) {
        const disabled = Boolean(st.data.discarded || st.streamLive);
        st.applyBtn.disabled = disabled || !(st.data.files || []).length;
        st.discardBtn.disabled = disabled;
      }
    }
  }

  function mount(host, taskId, live) {
    if (st?.host === host && st.taskId === taskId) return;
    open(taskId, { host, live });
  }

  function unmount(host) {
    if (st?.host === host) close();
  }

  function open(taskId, { host = null, live = false } = {}) {
    injectCss();
    const prevFocus = host ? null : st?.prevFocus || document.activeElement;
    close();

    const dr = el(host ? "section" : "aside", host ? "rv-dr rv-inline" : "rv-dr");
    dr.setAttribute("aria-label", reviewText("change_review"));
    const bd = host ? null : el("div", "rv-bd");
    if (!host) {
      dr.setAttribute("role", "dialog");
      dr.setAttribute("aria-modal", "true");
    }

    const hd = el("div", "rv-hd");
    const topRow = el("div", "rv-top");
    const closeBtn = el("button", "rv-close", "✕");
    closeBtn.type = "button";
    closeBtn.setAttribute("aria-label", reviewText("close_review"));
    closeBtn.onclick = close;
    closeBtn.hidden = Boolean(host);
    topRow.append(el("span", "rv-title", reviewText("changes")), closeBtn);
    const metaRow = el("div", "rv-meta", reviewText("loading"));
    const dirtyRow = el("div", "rv-dirty");
    dirtyRow.hidden = true;
    hd.append(topRow, metaRow, dirtyRow);

    const body = el("div", "rv-body");
    const streamBox = el("details", "rv-box");
    streamBox.hidden = true;
    streamBox.open = live;
    const streamHead = el("summary", "rv-box-h");
    const streamDot = el("span", "rv-badge", reviewText("events_badge"));
    streamHead.append(el("span", null, reviewText("agent_events")), streamDot);
    const streamList = el("ul", "rv-stream");
    streamBox.append(streamHead, streamList);
    const changesBox = el("div", "rv-changes");
    changesBox.append(el("div", "rv-box rv-empty", live ? reviewText("changes_when_complete") : reviewText("loading_changes")));
    body.append(streamBox, changesBox);

    const ft = el("div", "rv-ft");
    const actions = el("div", "rv-actions");
    const applyBtn = el("button", "rv-apply", reviewText("apply_selection"));
    applyBtn.type = "button";
    applyBtn.disabled = true;
    applyBtn.onclick = doApply;
    const discardBtn = el("button", "rv-discard", reviewText("discard_copy"));
    discardBtn.type = "button";
    discardBtn.disabled = true;
    discardBtn.onclick = doDiscard;
    const closeFootBtn = el("button", null, reviewText("close"));
    closeFootBtn.type = "button";
    closeFootBtn.onclick = close;
    actions.append(applyBtn, discardBtn);
    if (!host) actions.append(closeFootBtn);
    const resMsg = el("div", "rv-msg");
    const conflictsList = el("ul", "rv-conflicts");
    const verifyBox = el("div");
    const testsBox = el("div");
    ft.append(verifyBox, actions, testsBox, resMsg, conflictsList);

    dr.append(hd, body, ft);
    if (host) host.replaceChildren(dr);
    else {
      bd.onclick = close;
      document.body.append(bd, dr);
    }

    const onKey = (e) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        close();
        return;
      }
      if (e.key === "Tab") {
        const items = [...dr.querySelectorAll(FOCUS_SEL)].filter(x => x.offsetParent !== null);
        if (!items.length) { e.preventDefault(); return; }
        const first = items[0];
        const last = items[items.length - 1];
        if (e.shiftKey && (document.activeElement === first || !dr.contains(document.activeElement))) {
          e.preventDefault();
          last.focus();
        } else if (!e.shiftKey && (document.activeElement === last || !dr.contains(document.activeElement))) {
          e.preventDefault();
          first.focus();
        }
      }
    };

    const onVis = () => {
      if (!document.hidden && st && st.streamLive && !st.streamTimer && !st.streamPolling) {
        pollStream();
      }
    };

    st = {
      taskId, host, prevFocus, bd, dr, topRow, metaRow, dirtyRow, closeBtn,
      streamBox, streamDot, streamList, changesBox,
      applyBtn, discardBtn, verifyBox, testsBox, resMsg, conflictsList,
      data: null, fileControls: [],
      streamOffset: 0, streamLive: live, wasLive: live, streamPolling: false,
      streamTimer: null, animTimer: null, changeRequest: 0, onKey: host ? null : onKey, onVis,
    };

    if (!host) document.addEventListener("keydown", onKey, true);
    document.addEventListener("visibilitychange", onVis);
    if (!host) closeBtn.focus();

    if (!live) loadChanges(taskId, true);
    pollStream();
  }

  function agentForm(container) {
    if (!container) return;
    injectCss();
    container.textContent = "";
    const form = el("div", "rv-form");

    const row1 = el("div", "rv-form-row");
    const folderIn = document.createElement("input");
    folderIn.type = "text";
    folderIn.placeholder = reviewText("agent_folder_placeholder");
    folderIn.setAttribute("aria-label", reviewText("agent_folder"));

    const provSel = document.createElement("select");
    provSel.setAttribute("aria-label", reviewText("agent_provider"));
    for (const p of ["claude", "agy", "codex"]) {
      const opt = document.createElement("option");
      opt.value = p;
      opt.textContent = reviewText("agent_provider_option", { provider: p });
      provSel.append(opt);
    }

    const dataSel = document.createElement("select");
    dataSel.setAttribute("aria-label", reviewText("agent_data_class"));
    for (const [val, lbl] of [["personal", reviewText("data_personal")], ["public", reviewText("data_public")], ["synthetic", reviewText("data_synthetic")], ["work", reviewText("data_work")]]) {
      const opt = document.createElement("option");
      opt.value = val;
      opt.textContent = lbl;
      dataSel.append(opt);
    }

    const effSel = document.createElement("select");
    effSel.setAttribute("aria-label", reviewText("agent_effort"));
    for (const [val, lbl] of [["", reviewText("effort_default")], ["low", reviewText("effort_low")], ["medium", reviewText("effort_medium")], ["high", reviewText("effort_high")]]) {
      const opt = document.createElement("option");
      opt.value = val;
      opt.textContent = lbl;
      effSel.append(opt);
    }

    row1.append(folderIn, provSel, dataSel, effSel);

    const taskIn = document.createElement("textarea");
    taskIn.rows = 2;
    taskIn.placeholder = reviewText("agent_task_placeholder");
    taskIn.setAttribute("aria-label", reviewText("agent_task"));

    const row2 = el("div", "rv-form-row");
    const msg = el("span", "rv-form-msg");
    msg.setAttribute("role", "status");
    const goBtn = el("button", "rv-form-go", reviewText("launch_agent"));
    goBtn.type = "button";

    goBtn.onclick = async () => {
      msg.className = "rv-form-msg";
      msg.textContent = "";
      const folder = folderIn.value.trim();
      const task = taskIn.value.trim();
      if (!folder) { msg.textContent = reviewText("enter_folder"); folderIn.focus(); return; }
      if (!task) { msg.textContent = reviewText("enter_agent_task"); taskIn.focus(); return; }
      goBtn.disabled = true;
      try {
        const [code, r] = await api("/api/agent", {
          folder,
          task,
          provider: provSel.value,
          data: dataSel.value,
          effort: effSel.value,
        });
        if (code !== 202) {
          msg.textContent = (r && r.error) || reviewText("agent_start_error");
          return;
        }
        taskIn.value = "";
        msg.className = "rv-form-msg ok";
        msg.textContent = reviewText("agent_outside_session");
        if (typeof poll === "function") poll();
      } catch (e) {
        msg.textContent = String(e.message || e);
        if (typeof showErr === "function") showErr({ error: String(e.message || e) });
      } finally {
        goBtn.disabled = false;
      }
    };

    row2.append(msg, goBtn);
    form.append(row1, taskIn, row2);
    container.append(form);
  }

  window.Review = { open, close, mount, unmount, agentForm, fetchChanges, testAction, commitAction, undoAction };
})();
