/* Project templates are rendered locally and inserted as editable drafts. */
async function templateRequest(project, action) {
  const path = "/api/templates";
  const [code, data] = action
    ? await api(path, { project, ...action })
    : await api(path + "?project=" + encodeURIComponent(project));
  if (code !== 200) throw new Error(data.error || uiText("error_generic"));
  return data;
}

const templateError = (status, error) => { status.textContent = error.message; };

function templateDialog(title) {
  const dialog = el("dialog", "template-dialog"), header = el("h2", null, title);
  dialog.setAttribute("aria-label", title);
  dialog.append(header);
  dialog.addEventListener("close", () => dialog.remove(), { once: true });
  document.body.append(dialog);
  dialog.showModal();
  return dialog;
}

function templateInput(label, control) {
  const wrapper = el("label", "template-field");
  wrapper.append(el("span", null, label), control);
  return wrapper;
}

function templateForm(dialog, submitLabel, handler) {
  const form = el("form", "template-form");
  const status = el("p", "note err");
  status.setAttribute("role", "alert");
  const buttons = el("div", "acts-row");
  const submit = el("button", "btn go", submitLabel);
  buttons.append(submit, ghostBtn(uiText("cancel"), () => dialog.close()));
  form.addEventListener("submit", async e => {
    e.preventDefault();
    submit.disabled = true;
    status.textContent = "";
    try {
      await handler();
    } catch (error) {
      templateError(status, error);
    } finally {
      submit.disabled = false;
    }
  });
  return { form, buttons, status };
}

function fillTemplate(project, item) {
  const dialog = templateDialog(item.name);
  const values = new Map();
  const { form, buttons, status } = templateForm(dialog, uiText("template_insert"), async () => {
    const result = await templateRequest(project, {
      action: "expand", name: item.name,
      values: Object.fromEntries([...values].map(([field, control]) => [field, control.value])),
    });
    if (!dialog.open || view.project !== project) return;
    if (view.kind === "welcome") openHome(project);
    const prompt = $("prompt");
    const start = prompt.selectionStart, end = prompt.selectionEnd;
    const prefix = start && !/\s$/.test(prompt.value.slice(0, start)) ? "\n\n" : "";
    const suffix = end < prompt.value.length && !/^\s/.test(prompt.value.slice(end)) ? "\n\n" : "";
    prompt.setRangeText(prefix + result.prompt + suffix, start, end, "end");
    prompt.dispatchEvent(new Event("input", { bubbles: true }));
    dialog.close();
    prompt.focus();
  });
  for (const field of item.fields) {
    const input = el("textarea");
    input.required = true;
    input.rows = 2;
    values.set(field, input);
    form.append(templateInput(field, input));
  }
  form.append(status, buttons);
  dialog.append(form);
  (values.values().next().value || buttons.firstChild).focus();
}

async function chooseTemplate(project) {
  if (!project) return;
  const dialog = templateDialog(uiText("template_choose"));
  const list = el("div", "template-list");
  const cancel = ghostBtn(uiText("cancel"), () => dialog.close());
  const status = el("p", "note", uiText("loading"));
  status.setAttribute("role", "status");
  dialog.append(status, list, cancel);
  cancel.focus();
  try {
    const items = await templateRequest(project);
    status.textContent = items.length ? "" : uiText("template_empty");
    for (const item of items) {
      list.append(mainBtn(item.name, () => {
        dialog.close();
        fillTemplate(project, item);
      }));
    }
    list.firstChild?.focus();
  } catch (error) {
    templateError(status, error);
  }
}

function editTemplate(project, item, afterSave = () => {}, source = "") {
  const dialog = templateDialog(uiText(item ? "template_edit" : source ? "template_from_message" : "template_new"));
  const name = el("input"), body = el("textarea");
  name.value = item?.name ?? "";
  name.maxLength = 80;
  body.value = item?.body ?? source;
  body.rows = 7;
  name.required = body.required = true;
  const { form, buttons, status } = templateForm(dialog, uiText("save"), async () => {
    const saved = await templateRequest(project, { action: "save", name: name.value, body: body.value, original: item?.name });
    dialog.close();
    afterSave(uiText("template_saved", { name: saved.name }));
  });
  form.append(templateInput(uiText("template_name"), name), templateInput(uiText("template_body"), body),
    el("p", "muted", uiText("template_field_help")), status, buttons);
  dialog.append(form);
  name.focus();
}

function templateSettings(project) {
  const box = el("div", "template-settings"), list = el("div", "template-list");
  const feedback = el("p", "note");
  feedback.setAttribute("role", "status");
  const load = async (note = "") => {
    try {
      const items = await templateRequest(project);
      list.replaceChildren();
      if (!items.length) list.append(el("p", "muted", uiText("template_empty")));
      for (const item of items) {
        const row = el("div", "template-row");
        const remove = ghostBtn(uiText("remove_lower"), async () => {
          if (!window.confirm(uiText("template_confirm_remove", { name: item.name }))) return;
          try {
            await templateRequest(project, { action: "remove", name: item.name });
            await load(uiText("template_removed", { name: item.name }));
          } catch (error) {
            templateError(feedback, error);
          }
        });
        row.append(el("span", null, item.name), mainBtn(uiText("edit"), () => editTemplate(project, item, load)), remove);
        list.append(row);
      }
      feedback.textContent = note;
    } catch (error) {
      templateError(feedback, error);
    }
  };
  box.append(el("h2", null, uiText("template_heading")), list,
    mainBtn(uiText("template_new"), () => editTemplate(project, null, load)), feedback);
  load();
  return box;
}

$("templateBtn").onclick = () => chooseTemplate(view?.project);
