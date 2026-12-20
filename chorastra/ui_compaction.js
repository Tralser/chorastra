/* Preview and approve changes to the context of the current chat. */
function paintCompactionButton() {
  const button = $("compactChat");
  const count = view?.kind === "chat" ? Math.max(turns.length, curSession().n || 0) : 0;
  button.hidden = count < 2;
  button.textContent = uiText(count >= 8 ? "compact_suggest" : "compact_open");
  button.classList.toggle("go", count >= 8);
}

function compactSavings(savings) {
  return uiText("compact_savings", {
    before: kfmt(savings.before), after: kfmt(savings.after), saved: kfmt(savings.saved),
  });
}

function openCompaction() {
  if (view?.kind !== "chat") return;
  const project = view.project, session = view.session, budget = opts.budget;
  const dialog = composerDialog(uiText("compact_title"));
  dialog.classList.add("compaction-dialog");
  const body = el("div", "compact-body"), status = el("p", "note");
  status.setAttribute("role", "status");
  const actions = el("div", "acts-row");
  const close = ghostBtn(uiText("close"), () => dialog.close());
  const reload = ghostBtn(uiText("compact_refresh"), () => load());
  actions.append(reload, close);
  dialog.append(el("p", "muted", uiText("compact_intro")), body, status, actions);
  close.focus();

  let pending = false;
  async function request(action, extra = {}) {
    const [code, data] = await api("/api/compaction", {action, project, session, budget, ...extra});
    if (code !== 200) throw new Error(data.error || uiText("error_generic"));
    return data;
  }
  function operate(button, progress, fn) {
    if (pending) return;
    pending = true;
    reload.disabled = button.disabled = true;
    status.textContent = progress;
    fn().catch(error => { status.textContent = error.message; })
      .finally(() => { pending = false; reload.disabled = button.disabled = false; });
  }
  function rendering(summary, label) {
    const area = el("section", "compact-result"), text = el("pre", "compact-text", summary.text);
    area.append(el("h3", null, uiText(label)), el("p", "muted", compactSavings(summary.savings)), text);
    return area;
  }
  function showDraft(draft) {
    const area = rendering(draft, "compact_draft");
    if (draft.savings.saved > 0) {
      const apply = mainBtn(uiText("compact_apply"), () => operate(apply, "", async () => {
        await request("apply", {task: draft.task, confirm: true});
        dialog.close();
        say(uiText("compact_applied"));
        await refresh();
        scheduleContext();
      }), "go");
      area.append(apply);
      body.replaceChildren(area);
      apply.focus();
    } else {
      area.append(el("p", "note err", uiText("compact_no_saving")));
      body.replaceChildren(area);
    }
  }
  function render(data) {
    body.replaceChildren();
    if (data.active) body.append(rendering(data.active, "compact_active"));
    if (data.can_restore) {
      const restore = ghostBtn(uiText("compact_restore"), () => operate(restore, "", async () => {
        await request("restore", {confirm: true});
        say(uiText("compact_restored"));
        await refresh();
        scheduleContext();
        render(await request("preview"));
        status.textContent = "";
      }));
      body.append(restore);
    }
    if (data.draft) {
      const draft = mainBtn(uiText("compact_draft"), () => showDraft(data.draft));
      body.append(draft);
    }
    if (!data.local_available) {
      body.append(el("p", "note", uiText("compact_no_local")));
    }
    if (!data.options.length) {
      body.append(el("p", "note", uiText("compact_no_options")));
      return;
    }
    const picker = el("select"), label = templateInput(uiText("choose_provider"), picker), estimate = el("div");
    for (const option of data.options) picker.append(new Option(nice(option.provider), option.provider));
    const generate = mainBtn("", () => {
      const option = data.options.find(row => row.provider === picker.value);
      operate(generate, uiText("compact_generating"), async () => {
        picker.disabled = true;
        try {
          const draft = await request("generate", {ticket: option.ticket, confirm: true});
          status.textContent = "";
          if (dialog.open) showDraft(draft);
        } finally {
          picker.disabled = false;
        }
      });
    }, "go");
    function update() {
      const option = data.options.find(row => row.provider === picker.value);
      const cost = option.cost, total = cost.total;
      estimate.replaceChildren(
        el("p", "muted", uiText(cost.commercial ? "compact_paid_cost" : "compact_local_cost")),
        el("p", "muted", uiText(total == null ? "compact_cost_unknown" : "compact_cost", {
          input: kfmt(total ?? cost.prompt), output: kfmt(option.output),
        })),
        el("p", "muted", uiText("compact_turns", {count: option.covered, total: data.turns})),
        el("p", "muted", compactSavings(option.savings)),
      );
      generate.textContent = uiText(cost.commercial ? "compact_pay" : "compact_generate");
    }
    picker.onchange = update;
    body.append(label, estimate, generate);
    update();
  }
  function load() {
    operate(reload, uiText("loading"), async () => {
      render(await request("preview"));
      status.textContent = "";
    });
  }
  load();
}

$("compactChat").onclick = openCompaction;
