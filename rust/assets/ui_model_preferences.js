/* Remember explicit picks. Compute replacements as separate, one-use choices. */
const emptyModelChoice = () => ({ providers: [], model: "", auditor: "", auditor_model: "" });
let modelChoice = emptyModelChoice();
let modelScope, modelDraft = null, modelReplacement = null, modelUnavailable = false;
let modelWrite = Promise.resolve();
const modelPending = new Map();
const councilMode = () => mode === "council";
const chatMode = () => ["chat", "audit", "council"].includes(mode);
const modelVariants = () => mode === "chat" || mode === "agente";

function modelPreference() {
  const pending = modelPending.get(modelScope);
  return pending ? pending.selection : settingsCache[view?.project]?.model_preferences?.[mode];
}

function providerForModel(name) {
  return S?.providers.find(provider => provider.name === name);
}

function modelBlock(name, model = "") {
  const provider = providerForModel(name);
  if (!provider?.installed || provider.local_ready === false) return "model_pref_offline";
  const group = pool();
  if ((provider.allowed_data && !provider.allowed_data.includes(opts.data))
      || (opts.data === "work" && provider.commercial)
      || (group !== "todos" && (group === "pago") !== provider.commercial)
      || (mode === "agente" && !AGENTS.includes(name) && provider.commercial !== false)
      || (chatMode() && imgs.length && provider.vision === false)) return "model_pref_policy";
  if (provider.reserve || remaining(provider) === 0) return "model_pref_quota";
  if (provider.quota_needs_confirmation || provider.confirmed === false) return "model_pref_account";
  if (model && !provider.models?.includes(model)) return "model_pref_variant";
  return "";
}

function modelProblems(choice) {
  const refs = choice.providers.map(name => [name, choice.model]);
  if (choice.auditor) refs.push([choice.auditor, choice.auditor_model]);
  return refs.map(([name, model]) => ({ name, model, reason: modelBlock(name, model) })).filter(item => item.reason);
}

function validModelChoice(choice) {
  const n = choice.providers.length;
  if (mode === "plan") return n > 0 && n <= 6;
  if (councilMode()) return n >= 2 && n <= 6;
  if (duelOn()) return n >= 2 && n <= DUEL_MAX;
  if (n !== 1) return false;
  if (mode !== "audit") return true;
  if (choice.auditor !== choice.providers[0]) return Boolean(choice.auditor);
  return Boolean(choice.model && choice.auditor_model && choice.model !== choice.auditor_model);
}

function alternativeModels(saved) {
  const ranked = (S?.providers || []).filter(p => p.in_auto !== false && !modelBlock(p.name))
    .sort((a, b) => Number(a.commercial) - Number(b.commercial)
      || (remaining(b) ?? 50) - (remaining(a) ?? 50)).map(p => p.name);
  const replacement = emptyModelChoice();
  const kept = saved.providers.filter(name => !modelBlock(name));
  if (mode === "audit") {
    const first = kept[0];
    const auditor = !modelBlock(saved.auditor) ? saved.auditor : "";
    for (const solver of [...new Set([first, ...ranked].filter(Boolean))]) {
      for (const reviewer of [...new Set([auditor, ...ranked].filter(Boolean))]) {
        const choice = { providers: [solver], model: solver === saved.providers[0] && !modelBlock(solver, saved.model) ? saved.model : "",
          auditor: reviewer, auditor_model: reviewer === saved.auditor && !modelBlock(reviewer, saved.auditor_model) ? saved.auditor_model : "" };
        if (validModelChoice(choice)) return choice;
      }
    }
    return null;
  }
  const size = councilMode() || saved.providers.length > 1 && mode === "agente" ? saved.providers.length : Math.max(1, kept.length);
  for (const name of [...new Set([...kept, ...ranked])]) {
    if (councilMode() && providerForModel(name).exclusive_local
        && replacement.providers.some(p => providerForModel(p).exclusive_local)) continue;
    replacement.providers.push(name);
    if (replacement.providers.length === size) break;
  }
  if (replacement.providers[0] === saved.providers[0] && !modelBlock(saved.providers[0], saved.model)) {
    replacement.model = saved.model;
  }
  return validModelChoice(replacement) ? replacement : null;
}

function syncModelChoice() {
  const scope = JSON.stringify([view?.project, mode]);
  if (scope !== modelScope) {
    modelScope = scope;
    modelDraft = null;
  }
  const saved = modelPreference();
  const problems = saved && S ? modelProblems(saved) : [];
  if (modelDraft?.temporary && modelProblems(modelDraft.choice).length) modelDraft = null;
  modelUnavailable = Boolean(problems.length && !modelDraft);
  modelReplacement = problems.length ? alternativeModels(saved) : null;
  modelChoice = modelDraft?.choice || (modelUnavailable ? null : saved) || emptyModelChoice();
  picked = modelChoice.providers.slice();
  return { saved, problems };
}

function modelChoiceLabel(choice) {
  const names = choice.providers.map((name, i) => providerModelLabel(name, i === 0 ? choice.model : ""));
  if (choice.auditor) names.push(providerModelLabel(choice.auditor, choice.auditor_model));
  return names.join(mode === "plan" || mode === "audit" ? " → " : mode === "agente" ? uiText("duel_versus") : ", ");
}

function providerModelLabel(name, model) {
  return model ? uiText("model_pref_variant_label", { provider: nice(name), model }) : nice(name);
}

function paintModelPreference(saved, problems) {
  const box = $("modelPreference");
  const key = JSON.stringify([modelScope, saved, problems, modelReplacement, modelDraft?.temporary]);
  if (box.dataset.selection === key) return;
  box.dataset.selection = key;
  box.hidden = !saved;
  if (!saved) {
    box.replaceChildren();
    return;
  }
  keepFocus(box, () => {
    const text = el("span", "model-pref-text");
    text.append(uiText("model_pref_remembered", { models: modelChoiceLabel(saved) }));
    if (problems.length) {
      const reasons = problems.map(({name, model, reason}) =>
        uiText("model_pref_problem", { model: providerModelLabel(name, model), reason: uiText(reason) }));
      text.append(el("span", "model-pref-warning", reasons.join(" ")));
    }
    const actions = [];
    if (modelReplacement && !modelDraft?.temporary) {
      const suggestion = ghostBtn(uiText("model_pref_use_once", { models: modelChoiceLabel(modelReplacement) }), () => {
        modelDraft = { choice: modelReplacement, temporary: true };
        paintModels();
        $("mbtn").focus();
      }, "model-pref-once");
      actions.push(suggestion);
    } else if (modelDraft?.temporary) {
      text.append(el("span", "model-pref-warning", uiText("model_pref_using_once", { models: modelChoiceLabel(modelChoice) })));
    }
    const forget = ghostBtn(uiText("model_pref_forget"), () => {
      modelDraft = null;
      writeModelPreference(null);
      $("mbtn").focus();
    }, "model-pref-forget");
    box.replaceChildren(text, ...actions, forget);
  });
}

function writeModelPreference(selection) {
  const project = view.project, selectedMode = mode, key = modelScope;
  const entry = { selection };
  modelPending.set(key, entry);
  modelWrite = modelWrite.then(async () => {
    try {
      const [code, result] = await api("/api/model-preference", { project, mode: selectedMode, selection });
      if (code !== 200) { showErr(result); return; }
      const saved = settingsCache[project] || await ensureSettings(project);
      const selections = saved ? (saved.model_preferences ||= {}) : {};
      if (selection === null) delete selections[selectedMode];
      else selections[selectedMode] = selection;
      if (modelScope === key && modelDraft?.choice === selection) modelDraft = null;
    } catch (e) {
      if (e.message !== "403") showErr({ error: e.message });
    } finally {
      if (modelPending.get(key) === entry) modelPending.delete(key);
      if (modelScope === key) paintModels();
    }
  });
  paintModels();
}

function chooseModels(choice) {
  modelDraft = { choice, temporary: false };
  if (view?.project && validModelChoice(choice) && !modelProblems(choice).length) {
    writeModelPreference(choice);
  } else {
    paintModels();
  }
}

function chooseProvider(name, checked) {
  if (checked && !["plan", "council"].includes(mode) && !duelOn()) {
    chooseModels({ ...modelChoice, providers: [name], model: "" });
    return;
  }
  const providers = checked ? [...picked.filter(p => p !== name), name] : picked.filter(p => p !== name);
  if (providers.length <= (duelOn() ? DUEL_MAX : 6)) chooseModels({ ...modelChoice, providers, ...(duelOn() ? { model: "" } : {}) });
  else say(uiText("duel_max"), true);
}
