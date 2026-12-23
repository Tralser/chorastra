(function () {
  "use strict";
  const paletteText = (key, values) => globalThis.chorastraLocale?.text(key, values) ?? key;

  let dialog;
  let content;
  let title;
  let previousFocus = null;
  let commandsPromise = null;
  let prefill = {};
  let generation = 0;
  let searchValue = "";
  let selectedId = null;
  let folderClose = null;

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined && text !== null) {
      node.textContent = String(text);
    }
    return node;
  }

  function button(text, handler, className) {
    const node = el("button", className, text);
    node.type = "button";
    if (handler) node.addEventListener("click", handler);
    return node;
  }

  function normalize(value) {
    return String(value ?? "")
      .normalize("NFD")
      .replace(/[\u0300-\u036f]/g, "")
      .toLowerCase();
  }

  function errorText(error) {
    return error instanceof Error ? error.message : String(error);
  }

  async function request(path, body) {
    const [status, data] = body === undefined
      ? await api(path)
      : await api(path, body);

    if (status < 200 || status >= 300 || data?.error) {
      throw new Error(data?.error || paletteText("http_error", { status }));
    }

    return data;
  }

  function active(token) {
    return dialog.open && generation === token;
  }

  function showError(container, error) {
    const message = el("pre", "pal-error", errorText(error));
    message.setAttribute("role", "alert");
    container.replaceChildren(message);
  }

  function installStyle() {
    const style = el("style");
    style.id = "chorastra-palette-style";
    style.textContent = `
      #chorastra-palette,
      #chorastra-palette * {
        box-sizing: border-box;
      }

      #chorastra-palette {
        position: fixed;
        inset: 6vh 0 auto;
        width: min(720px, calc(100vw - 24px));
        max-width: 720px;
        max-height: 88vh;
        margin: 0 auto;
        padding: 0;
        overflow: hidden;
        background: var(--ground, var(--bg));
        color: var(--ink, var(--tx));
        border: 1px solid var(--line-2, var(--edge));
        border-radius: var(--radius);
        box-shadow: var(--shadow);
        font: 15px/1.5 var(--ui, var(--sans));
      }

      #chorastra-palette[open] {
        display: flex;
        flex-direction: column;
      }

      #chorastra-palette::backdrop {
        background: var(--veil);
      }

      #chorastra-palette [hidden] {
        display: none !important;
      }

      #chorastra-palette .pal-header,
      #chorastra-palette .pal-row,
      #chorastra-palette .pal-actions {
        display: flex;
        align-items: center;
        gap: 8px;
      }

      #chorastra-palette .pal-header {
        flex: none;
        justify-content: space-between;
        padding: 14px 16px;
        background: var(--surface, var(--pane));
        border-bottom: 1px solid var(--line, var(--edge));
      }

      #chorastra-palette h2,
      #chorastra-palette h3,
      #chorastra-palette p,
      #chorastra-palette pre {
        margin: 0;
        overflow-wrap: anywhere;
      }

      #chorastra-palette h2 {
        min-width: 0;
        color: var(--accent, var(--star));
        font: 400 27px/1.2 var(--display, var(--sans));
      }

      #chorastra-palette h3 {
        color: var(--ink, var(--tx));
        font: 600 15px/1.5 var(--ui, var(--sans));
      }

      #chorastra-palette .pal-content {
        min-height: 0;
        overflow-y: auto;
        overscroll-behavior: contain;
        padding: 16px;
      }

      #chorastra-palette .pal-stack {
        display: flex;
        flex-direction: column;
        gap: 14px;
        min-width: 0;
      }

      #chorastra-palette button,
      #chorastra-palette input,
      #chorastra-palette textarea,
      #chorastra-palette select {
        min-width: 0;
        border: 1px solid var(--line-2, var(--edge));
        border-radius: var(--radius);
        background: var(--ground, var(--bg));
        color: var(--ink, var(--tx));
        font: 15px/1.5 var(--ui, var(--sans));
        padding: 7px 10px;
        box-shadow: none;
      }

      #chorastra-palette input:not([type="checkbox"]),
      #chorastra-palette textarea,
      #chorastra-palette select {
        width: 100%;
      }

      #chorastra-palette textarea {
        display: block;
        min-height: 96px;
        resize: vertical;
      }

      #chorastra-palette input[type="checkbox"] {
        flex: none;
        margin: 0;
        accent-color: var(--accent, var(--star));
      }

      #chorastra-palette input[type="number"] {
        font-family: var(--num, var(--sans));
        font-variant-numeric: tabular-nums;
      }

      #chorastra-palette input::placeholder,
      #chorastra-palette textarea::placeholder {
        color: var(--muted, var(--dim));
        font: 14px/1.5 var(--ui, var(--sans));
      }

      #chorastra-palette button {
        flex: none;
        cursor: pointer;
        background: none;
      }

      #chorastra-palette button:hover:not(:disabled) {
        border-color: var(--accent, var(--star));
      }

      #chorastra-palette :focus-visible {
        outline: 2px solid var(--star);
        outline-offset: 3px;
      }

      #chorastra-palette :disabled {
        cursor: default;
        opacity: .55;
      }

      #chorastra-palette .pal-primary {
        background: var(--accent, var(--star));
        color: var(--on-accent);
        border-color: var(--accent, var(--star));
        font-weight: 600;
      }

      #chorastra-palette .pal-primary:hover:not(:disabled) {
        background: var(--accent-2);
        border-color: var(--accent-2);
        color: var(--on-accent);
      }

      #chorastra-palette .pal-danger {
        color: var(--bad);
        border-color: var(--bad);
      }

      #chorastra-palette .pal-danger:hover:not(:disabled) {
        background: var(--bad-wash);
        border-color: var(--bad);
        color: var(--bad);
      }

      #chorastra-palette .pal-muted,
      #chorastra-palette .pal-help {
        color: var(--muted, var(--dim));
        font: 14px/1.5 var(--ui, var(--sans));
      }

      #chorastra-palette .pal-help {
        white-space: pre-wrap;
      }

      #chorastra-palette .pal-search {
        position: sticky;
        top: -16px;
        z-index: 1;
        padding: 16px 0 10px;
        margin-top: -16px;
        background: var(--ground, var(--bg));
      }

      #chorastra-palette .pal-group {
        padding: 12px 8px 5px;
        color: var(--muted, var(--dim));
        font: 600 13.5px/1.5 var(--ui, var(--sans));
      }

      #chorastra-palette .pal-item {
        display: flex;
        width: 100%;
        align-items: baseline;
        justify-content: space-between;
        gap: 12px;
        padding: 8px 10px;
        border: 1px solid transparent;
        border-radius: var(--radius);
        background: transparent;
        text-align: left;
        overflow-wrap: anywhere;
      }

      #chorastra-palette .pal-item:hover:not(:disabled) {
        background: var(--surface-2, var(--raise));
        border-color: var(--line, var(--edge));
      }

      #chorastra-palette .pal-item[aria-selected="true"],
      #chorastra-palette .pal-item[aria-selected="true"]:hover:not(:disabled) {
        background: var(--hover);
        border-color: var(--line, var(--edge));
        box-shadow: inset 3px 0 0 var(--accent);
      }

      #chorastra-palette fieldset {
        min-width: 0;
        margin: 0;
        padding: 0;
        border: 0;
      }

      #chorastra-palette .pal-field {
        display: flex;
        flex-direction: column;
        gap: 5px;
        min-width: 0;
      }

      #chorastra-palette .pal-label {
        display: block;
        padding: 0;
        overflow-wrap: anywhere;
        color: var(--muted, var(--dim));
        font: 14px/1.5 var(--ui, var(--sans));
      }

      #chorastra-palette .pal-required {
        color: var(--star);
      }

      #chorastra-palette .pal-checks {
        display: flex;
        flex-wrap: wrap;
        gap: 8px 18px;
        padding: 5px 0;
      }

      #chorastra-palette .pal-check {
        display: flex;
        align-items: center;
        gap: 7px;
        cursor: pointer;
        overflow-wrap: anywhere;
        font: 15px/1.5 var(--ui, var(--sans));
      }

      #chorastra-palette .pal-actions {
        flex-wrap: wrap;
        justify-content: flex-end;
      }

      #chorastra-palette .pal-actions .pal-back {
        margin-right: auto;
      }

      #chorastra-palette .pal-output:empty {
        display: none;
      }

      #chorastra-palette pre {
        max-height: 38vh;
        overflow: auto;
        padding: 12px;
        border: 1px solid var(--line, var(--edge));
        border-radius: var(--radius);
        background: var(--surface, var(--pane));
        color: var(--ink, var(--tx));
        font: 12.5px/1.65 var(--code, var(--mono));
        white-space: pre-wrap;
        word-break: break-word;
        box-shadow: none;
      }

      #chorastra-palette .pal-error {
        color: var(--bad);
      }

      #chorastra-palette .pal-success {
        color: var(--ok);
      }

      #chorastra-palette .pal-confirm {
        padding: 12px;
        border: 1px solid var(--bad);
        border-radius: var(--radius);
        background: var(--surface, var(--pane));
        box-shadow: none;
      }

      #chorastra-palette .pal-confirm.pal-cost {
        border-color: var(--accent, var(--star));
      }

      #chorastra-palette .pal-risk {
        color: var(--bad);
      }

      #chorastra-palette .pal-cost .pal-risk {
        color: var(--star);
        font-family: var(--num, var(--sans));
        font-variant-numeric: tabular-nums;
      }

      #chorastra-palette .pal-roots {
        display: flex;
        flex-wrap: wrap;
        gap: 6px;
      }

      #chorastra-palette .pal-path {
        padding: 8px 10px;
        background: var(--surface, var(--pane));
        border: 1px solid var(--line, var(--edge));
        border-radius: var(--radius);
        overflow-wrap: anywhere;
        font: 12.5px/1.65 var(--code, var(--mono));
        box-shadow: none;
      }

      #chorastra-palette .pal-dirs {
        max-height: 40vh;
        overflow-y: auto;
        border: 1px solid var(--line, var(--edge));
        border-radius: var(--radius);
        background: var(--surface, var(--pane));
        box-shadow: none;
      }

      #chorastra-palette .pal-dirs .pal-item,
      #chorastra-palette .pal-roots button {
        font: 12.5px/1.65 var(--code, var(--mono));
      }

      #chorastra-palette .pal-dirs .pal-muted {
        padding: 10px;
      }

      @media (max-width: 480px) {
        #chorastra-palette {
          inset-block-start: 3vh;
          max-height: 94vh;
        }

        #chorastra-palette .pal-item {
          flex-wrap: wrap;
          gap: 2px 8px;
        }

      }
    `;
    document.head.appendChild(style);
  }

  function init() {
    if (dialog) return;

    installStyle();

    dialog = el("dialog");
    dialog.id = "chorastra-palette";
    dialog.setAttribute("aria-labelledby", "chorastra-palette-title");

    const header = el("div", "pal-header");
    title = el("h2", "", paletteText("command_palette"));
    title.id = "chorastra-palette-title";

    const dismiss = button("Esc", close);
    dismiss.setAttribute("aria-label", paletteText("close_palette"));

    header.append(title, dismiss);
    content = el("div", "pal-content");
    dialog.append(header, content);

    dialog.addEventListener("cancel", (event) => {
      event.preventDefault();
      if (folderClose) {
        folderClose();
      } else {
        close();
      }
    });

    dialog.addEventListener("close", () => {
      if (!dialog.open) cleanup();
    });

    document.body.appendChild(dialog);
  }

  function cleanup() {
    generation++;
    folderClose = null;
    prefill = {};
    content.replaceChildren();

    const target = previousFocus;
    previousFocus = null;

    if (target && target.isConnected && typeof target.focus === "function") {
      target.focus({ preventScroll: true });
    }
  }

  function close() {
    if (!dialog?.open) return;
    dialog.close();
    cleanup();
  }

  function open(initial) {
    init();

    if (!dialog.open) {
      previousFocus = document.activeElement;
      dialog.showModal();
    }

    prefill = initial && typeof initial === "object" ? { ...initial } : {};
    searchValue = "";
    selectedId = null;
    folderClose = null;
    showCommands();
  }

  function loadCommands() {
    if (!commandsPromise) {
      commandsPromise = request("/api/commands").then((data) => {
        if (!Array.isArray(data?.commands)) {
          throw new Error(paletteText("invalid_commands_response"));
        }
        return data.commands;
      });
    }

    return commandsPromise;
  }

  async function showCommands() {
    const token = ++generation;
    folderClose = null;
    title.textContent = paletteText("command_palette");
    content.replaceChildren();
    content.scrollTop = 0;

    const searchBox = el("div", "pal-search");
    const search = el("input");
    search.type = "search";
    search.placeholder = paletteText("palette_search_placeholder");
    search.autocomplete = "off";
    search.spellcheck = false;
    search.value = searchValue;
    search.setAttribute("aria-label", paletteText("palette_search_aria"));
    search.setAttribute("role", "combobox");
    search.setAttribute("aria-autocomplete", "list");
    search.setAttribute("aria-expanded", "true");
    search.setAttribute("aria-controls", "chorastra-palette-list");

    searchBox.appendChild(search);

    const list = el("div");
    list.id = "chorastra-palette-list";
    list.setAttribute("role", "listbox");
    list.setAttribute("aria-label", paletteText("palette_commands_aria"));

    const status = el("p", "pal-muted", paletteText("loading_commands"));
    status.setAttribute("role", "status");

    content.append(searchBox, list, status);
    search.focus();
    search.setSelectionRange(search.value.length, search.value.length);

    let commands = [];
    let items = [];
    let index = -1;
    let loaded = false;

    function select(next, scroll) {
      if (!items.length) {
        index = -1;
        search.removeAttribute("aria-activedescendant");
        return;
      }

      if (items[index]) {
        items[index].node.setAttribute("aria-selected", "false");
      }

      index = (next + items.length) % items.length;
      const item = items[index];
      selectedId = item.command.id;
      item.node.setAttribute("aria-selected", "true");
      search.setAttribute("aria-activedescendant", item.node.id);

      if (scroll) {
        const bounds = item.node.getBoundingClientRect();
        const upper = searchBox.getBoundingClientRect().bottom;
        const lower = content.getBoundingClientRect().bottom;

        if (bounds.top < upper) {
          content.scrollTop -= upper - bounds.top;
        } else if (bounds.bottom > lower) {
          content.scrollTop += bounds.bottom - lower;
        }
      }
    }

    function render() {
      if (!loaded) return;

      const terms = normalize(search.value).trim().split(/\s+/).filter(Boolean);
      const groups = new Map();

      for (const command of commands) {
        const haystack = normalize(
          [command.title, command.group, command.id].join(" ")
        );

        if (!terms.every((term) => haystack.includes(term))) continue;

        const group = command.group || paletteText("palette_group_other");
        if (!groups.has(group)) groups.set(group, []);
        groups.get(group).push(command);
      }

      list.replaceChildren();
      items = [];
      index = -1;

      for (const [name, groupCommands] of groups) {
        const group = el("div");
        group.setAttribute("role", "group");
        group.setAttribute("aria-label", name);

        const heading = el("h3", "pal-group", name);
        heading.setAttribute("aria-hidden", "true");
        group.appendChild(heading);

        for (const command of groupCommands) {
          const position = items.length;
          const option = button("", () => {
            selectedId = command.id;
            showForm(command);
          }, "pal-item");

          option.id = `chorastra-palette-option-${position}`;
          option.tabIndex = -1;
          option.setAttribute("role", "option");
          option.setAttribute("aria-selected", "false");
          option.textContent = command.title;

          option.addEventListener("pointermove", () => {
            if (index !== position) select(position, false);
          });

          option.addEventListener("mousedown", (event) => {
            event.preventDefault();
          });

          items.push({ node: option, command });
          group.appendChild(option);
        }

        list.appendChild(group);
      }

      status.textContent = items.length ? "" : paletteText("no_results");
      status.hidden = items.length > 0;

      const remembered = items.findIndex(
        (item) => item.command.id === selectedId
      );

      select(remembered >= 0 ? remembered : 0, true);
    }

    search.addEventListener("input", () => {
      searchValue = search.value;
      selectedId = null;
      content.scrollTop = 0;
      render();
    });

    search.addEventListener("keydown", (event) => {
      if (event.isComposing) return;

      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        select(index + (event.key === "ArrowDown" ? 1 : -1), true);
      } else if (event.key === "Enter") {
        event.preventDefault();
        if (items[index]) showForm(items[index].command);
      } else if (event.key === "Escape") {
        event.preventDefault();
        close();
      }
    });

    try {
      const project = typeof view === "undefined" ? null : view?.project;
      const [catalogue, templates] = await Promise.all([
        loadCommands(),
        project && globalThis.templateRequest ? templateRequest(project).catch(() => []) : [],     // the classic view has no templates
      ]);
      if (!active(token)) return;
      commands = [...catalogue, ...templates.map(item => ({
        id: "template:" + item.name, title: item.name,
        group: paletteText("template_heading"), template: item, project,
      }))];
      const command = commands.find(item => item.id === prefill.command);
      if (command) {
        delete prefill.command;
        showForm(command);
        return;
      }
      loaded = true;
      render();
    } catch (error) {
      if (!active(token)) return;
      status.hidden = false;
      status.className = "pal-error";
      status.textContent = errorText(error);
    }
  }

  function choiceParts(choice) {
    if (Array.isArray(choice)) {
      return {
        value: choice[0],
        label: choice[1] ?? choice[0]
      };
    }

    if (choice && typeof choice === "object") {
      const value = choice.value ?? choice.id ?? choice.n ?? choice.label;
      return {
        value,
        label: choice.label ?? choice.title ?? value
      };
    }

    return { value: choice, label: choice };
  }

  function defaultList(value, join) {
    if (Array.isArray(value)) return value.map(String);
    if (value === undefined || value === null || value === "") return [];

    const separator = typeof join === "string" && join ? join : /\r?\n/;
    return String(value).split(separator).map((part) => part.trim());
  }

  function fieldLabel(field, tag) {
    const label = el(tag, "pal-label", field.label || field.n);

    if (field.req) {
      const mark = el("span", "pal-required", " *");
      mark.setAttribute("aria-hidden", "true");
      label.appendChild(mark);
    }

    return label;
  }

  function createField(field, position, formView) {
    const id = `chorastra-palette-field-${position}`;
    const initial = prefill.args?.[field.n] ?? (field.t === "task" ? prefill.task : undefined) ?? field.dflt;

    const choices = Array.isArray(field.choices)
      ? field.choices.map(choiceParts)
      : [];

    if (field.t === "multi" && choices.length) {
      const wrapper = el("fieldset", "pal-field");
      const legend = fieldLabel(field, "legend");
      const checks = el("div", "pal-checks");
      const defaults = new Set(defaultList(initial, field.join));
      const inputs = [];

      choices.forEach((choice, choiceIndex) => {
        const label = el("label", "pal-check");
        const input = el("input");
        input.type = "checkbox";
        input.id = `${id}-${choiceIndex}`;
        input.name = field.n;
        input.value = String(choice.value);
        input.checked = defaults.has(input.value);
        label.append(input, el("span", "", choice.label));
        checks.appendChild(label);
        inputs.push(input);
      });

      function validate() {
        inputs[0].setCustomValidity(
          field.req && !inputs.some((input) => input.checked)
            ? paletteText("select_at_least_one")
            : ""
        );
      }

      checks.addEventListener("change", validate);
      validate();
      wrapper.append(legend, checks);

      return {
        field,
        wrapper,
        control: inputs[0],
        read: () => inputs
          .filter((input) => input.checked)
          .map((input) => input.value)
      };
    }

    const wrapper = el("div", "pal-field");
    const label = fieldLabel(field, "label");
    label.htmlFor = id;

    let control;
    let read;

    if (field.t === "bool") {
      control = el("input");
      control.type = "checkbox";
      control.checked = initial === true ||
        initial === 1 ||
        /^(true|1|yes|on|sí)$/i.test(String(initial ?? ""));

      label.classList.add("pal-check");
      label.prepend(control);
      wrapper.appendChild(label);
      read = () => control.checked;
    } else {
      wrapper.appendChild(label);

      if (field.t === "choice") {
        control = el("select");

        if (!field.req || initial == null || initial === "") {
          const empty = el("option", "", paletteText("select_placeholder"));
          empty.value = "";
          control.appendChild(empty);
        }

        for (const choice of choices) {
          const option = el("option", "", choice.label);
          option.value = String(choice.value);
          control.appendChild(option);
        }

        if (initial != null) control.value = String(initial);
        read = () => control.value;
      } else if (field.t === "area" || field.t === "multi") {
        control = el("textarea");
        control.rows = field.t === "multi" ? 5 : 4;

        if (field.t === "multi") {
          control.placeholder = paletteText("one_value_per_line");
          control.value = defaultList(initial, field.join).join("\n");
          read = () => control.value
            .split(/\r?\n/)
            .map((line) => line.trim())
            .filter(Boolean);
        } else {
          control.value = String(initial ?? "");
          read = () => control.value;
        }
      } else {
        control = el("input");
        control.type = field.t === "int" ? "number" : "text";
        control.autocomplete = "off";

        if (field.t === "int") {
          control.step = "1";
          read = () => control.value === "" ? undefined : control.valueAsNumber;
        } else {
          read = () => control.value.trim();
        }

        control.value = Array.isArray(initial)
          ? initial.join(" ")
          : String(initial ?? "");

        if (["folder", "task", "attempt", "name"].includes(field.t)) {
          control.spellcheck = false;
        }
      }

      if (field.t === "folder") {
        const row = el("div", "pal-row");
        const choose = button(paletteText("choose_ellipsis"), () => {
          showFolders(control, choose, formView);
        });

        row.append(control, choose);
        wrapper.appendChild(row);
      } else {
        wrapper.appendChild(control);
      }
    }

    control.id = id;
    control.name = field.n;
    control.required = Boolean(field.req);

    if (
      field.req &&
      field.t !== "bool" &&
      field.t !== "int" &&
      field.t !== "choice"
    ) {
      const validate = () => {
        control.setCustomValidity(
          control.value && !control.value.trim()
            ? paletteText("enter_value")
            : ""
        );
      };

      control.addEventListener("input", validate);
      validate();
    }

    return { field, wrapper, control, read };
  }

  function showForm(command) {
    if (command.template) {
      close();
      fillTemplate(command.project, command.template);
      return;
    }
    const token = ++generation;
    folderClose = null;
    title.textContent = command.title || command.id;
    content.replaceChildren();
    content.scrollTop = 0;

    const form = el("form", "pal-stack");
    const fields = el("fieldset", "pal-stack");
    const output = el("div", "pal-output pal-stack");
    output.setAttribute("aria-live", "polite");

    if (command.help) {
      form.appendChild(el("p", "pal-help", command.help));
    }

    const controls = (command.fields || []).map((field, position) => {
      const entry = createField(field, position, form);
      fields.appendChild(entry.wrapper);
      return entry;
    });

    const actions = el("div", "pal-actions");
    const back = button(paletteText("palette_back"), showCommands, "pal-back");
    const run = el("button", "pal-primary", paletteText("run_action"));
    run.type = "submit";

    actions.append(back, run);
    fields.appendChild(actions);
    form.append(fields, output);
    content.appendChild(form);

    let busy = false;
    let confirming = false;

    function setBusy(value) {
      busy = value;
      fields.disabled = value || confirming;
      form.setAttribute("aria-busy", String(value));
    }

    function revealOutput() {
      output.scrollIntoView({ block: "nearest" });
    }

    function cancelConfirmation() {
      confirming = false;
      setBusy(false);
      output.replaceChildren();
      run.focus();
    }

    function showConfirmation(data, args) {
      confirming = true;
      setBusy(false);

      const cost = data.risk === "gasto";
      const box = el(
        "section",
        `pal-confirm pal-stack${cost ? " pal-cost" : ""}`
      );

      box.setAttribute("role", "alertdialog");
      box.setAttribute("aria-labelledby", "chorastra-palette-confirm-title");
      box.setAttribute("aria-describedby", "chorastra-palette-confirm-risk");

      const heading = el("h3", "", data.title || command.title || command.id);
      heading.id = "chorastra-palette-confirm-title";

      const risk = el("p", "pal-risk", cost ? paletteText("risk_quota") : paletteText("risk_irreversible"));
      risk.id = "chorastra-palette-confirm-risk";

      const preview = el("pre", "", Array.isArray(data.preview)
        ? data.preview.join("\n")
        : data.preview ?? "");

      const buttons = el("div", "pal-actions");
      const cancel = button(paletteText("cancel"), cancelConfirmation);
      const confirm = button(paletteText("confirm"), () => {
        if (busy) return;
        confirming = false;
        execute(args, true);
      }, cost ? "pal-primary" : "pal-danger");

      buttons.append(cancel, confirm);
      box.append(heading, risk, preview, buttons);
      output.replaceChildren(box);
      cancel.focus();
      revealOutput();
    }

    function showResult(data, args) {
      output.replaceChildren();

      if (data.started) {
        output.appendChild(
          el("p", "pal-success", paletteText("command_started"))
        );
      } else {
        const result = el(
          "pre",
          data.ok === false ? "pal-error" : "",
          data.out ?? ""
        );
        output.appendChild(result);
      }

      const success = data.ok === true ||
        (data.started === true && data.ok !== false);

      if (command.review && success) {
        const taskField = controls.find((entry) => entry.field.t === "task");
        const task = (taskField ? args[taskField.field.n] : undefined)
          ?? args.task
          ?? prefill.task;

        if (task !== undefined && task !== null && task !== "") {
          const reviewActions = el("div", "pal-actions");
          const review = button(paletteText("open_review"), () => {
            close();
            if (typeof openComparison === "function") openComparison(task);
            else window.Review.open(task);
          }, "pal-primary");

          reviewActions.appendChild(review);
          output.appendChild(reviewActions);
        }
      }

      revealOutput();
    }

    async function execute(args, confirmed) {
      if (busy || !active(token)) return;

      setBusy(true);
      output.replaceChildren(el("p", "pal-muted", paletteText("running")));

      const body = { id: command.id, args };
      if (confirmed) body.confirm = true;

      try {
        const data = await request("/api/run", body);
        if (!active(token)) return;

        if (data?.confirm === true) {
          showConfirmation(data, args);
          return;
        }

        if (!data || typeof data !== "object") {
          throw new Error(paletteText("invalid_run_response"));
        }

        setBusy(false);
        showResult(data, args);
        if (data.ok === true && typeof prefill.onSuccess === "function") await prefill.onSuccess();
      } catch (error) {
        if (!active(token)) return;
        confirming = false;
        setBusy(false);
        showError(output, error);
        revealOutput();
      }
    }

    form.addEventListener("submit", (event) => {
      event.preventDefault();
      if (busy || confirming || !active(token)) return;
      if (!form.reportValidity()) return;

      const args = Object.create(null);

      for (const entry of controls) {
        const value = entry.read();

        if (
          value === undefined ||
          value === "" ||
          (Array.isArray(value) && value.length === 0)
        ) {
          continue;
        }

        args[entry.field.n] = value;
      }

      execute(args, false);
    });

    const first = controls.find((entry) => !entry.control.disabled);
    (first ? first.control : run).focus();
  }

  function directoryPath(base, entry) {
    if (entry && typeof entry === "object") {
      if (entry.path != null) return String(entry.path);
      entry = entry.name ?? entry.label ?? "";
    }

    const value = String(entry ?? "");

    if (!base || /^(?:[a-zA-Z]:[\\/]|[\\/])/.test(value)) {
      return value;
    }

    const separator = base.includes("\\") || /^[a-zA-Z]:/.test(base)
      ? "\\"
      : "/";

    return base.replace(/[\\/]+$/, "") + separator + value;
  }

  function directoryLabel(entry) {
    if (entry && typeof entry === "object") {
      return String(entry.name ?? entry.label ?? entry.path ?? "");
    }

    return String(entry ?? "");
  }

  function showFolders(input, trigger, formView) {
    const token = generation;
    const originalTitle = title.textContent;
    const originalScroll = content.scrollTop;
    let navigation = 0;
    let currentPath = "";
    let selected = null;

    formView.hidden = true;
    title.textContent = paletteText("choose_folder_cap");

    const browser = el("section", "pal-stack");
    const toolbar = el("div", "pal-row");
    const up = button(paletteText("folder_up"), () => {});
    const home = button(paletteText("folder_home"), () => {});
    const roots = el("div", "pal-roots");
    const path = el("p", "pal-path");
    const dirs = el("div", "pal-dirs");
    const status = el("div");
    const actions = el("div", "pal-actions");

    path.setAttribute("aria-label", paletteText("current_folder_aria"));
    dirs.setAttribute("aria-label", paletteText("subfolders_aria"));
    status.setAttribute("role", "status");

    let parentPath = null;
    let homePath = null;

    up.addEventListener("click", () => {
      if (parentPath != null) navigate(parentPath);
    });

    home.addEventListener("click", () => {
      if (homePath != null) navigate(homePath);
    });

    function dismiss() {
      navigation++;
      folderClose = null;
      browser.remove();
      formView.hidden = false;
      title.textContent = originalTitle;
      content.scrollTop = originalScroll;
      trigger.focus({ preventScroll: true });
    }

    folderClose = dismiss;

    const cancel = button(paletteText("cancel"), dismiss, "pal-back");
    const use = button(paletteText("use_this_folder"), () => {
      if (use.disabled) return;
      input.value = currentPath;
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input.dispatchEvent(new Event("change", { bubbles: true }));
      dismiss();
      input.focus();
    }, "pal-primary");

    toolbar.append(up, home);
    actions.append(cancel, use);
    browser.append(toolbar, roots, path, dirs, status, actions);
    content.appendChild(browser);
    content.scrollTop = 0;

    function valid(sequence) {
      return active(token) &&
        folderClose === dismiss &&
        navigation === sequence;
    }

    async function navigate(destination) {
      const sequence = ++navigation;
      selected = null;
      up.disabled = true;
      home.disabled = true;
      use.disabled = true;
      dirs.replaceChildren();
      status.replaceChildren(el("p", "pal-muted", paletteText("loading_folders")));
      browser.setAttribute("aria-busy", "true");

      try {
        const data = await request(
          `/api/dirs?path=${encodeURIComponent(destination ?? "")}`
        );

        if (!valid(sequence)) return;

        if (typeof data?.path !== "string" || !Array.isArray(data.dirs)) {
          throw new Error(paletteText("invalid_folders_response"));
        }

        currentPath = data.path;
        parentPath = data.parent;
        homePath = data.home;

        path.textContent = currentPath;
        up.disabled = parentPath == null ||
          parentPath === "" ||
          parentPath === currentPath;
        home.disabled = !homePath || homePath === currentPath;
        use.disabled = !currentPath;
        status.replaceChildren();
        roots.replaceChildren();

        for (const root of data.roots || []) {
          const rootPath = directoryPath("", root);
          const rootButton = button(
            directoryLabel(root),
            () => navigate(rootPath)
          );

          rootButton.disabled = rootPath === currentPath;
          roots.appendChild(rootButton);
        }

        roots.hidden = !roots.childElementCount;

        for (const entry of data.dirs) {
          const destinationPath = directoryPath(currentPath, entry);
          const item = button(directoryLabel(entry), null, "pal-item");

          item.setAttribute("aria-pressed", "false");

          item.addEventListener("click", () => {
            if (selected) {
              selected.setAttribute("aria-pressed", "false");
              selected.removeAttribute("aria-selected");
            }

            selected = item;
            item.setAttribute("aria-pressed", "true");
            item.setAttribute("aria-selected", "true");
          });

          item.addEventListener("dblclick", () => {
            navigate(destinationPath);
          });

          item.addEventListener("keydown", (event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              navigate(destinationPath);
            }
          });

          dirs.appendChild(item);
        }

        if (!data.dirs.length) {
          dirs.appendChild(el("p", "pal-muted", paletteText("no_subfolders")));
        } else {
          status.appendChild(
            el("p", "pal-muted", paletteText("folder_enter_hint"))
          );
        }

        dirs.scrollTop = 0;
        const first = dirs.querySelector("button");
        (first || use).focus({ preventScroll: true });
      } catch (error) {
        if (!valid(sequence)) return;

        path.textContent = String(destination ?? "");
        showError(status, error);

        const retry = button(paletteText("retry_short"), () => navigate(destination));
        const start = button(paletteText("go_to_home"), () => navigate(""));
        const recovery = el("div", "pal-actions");

        recovery.append(start, retry);
        status.appendChild(recovery);
        start.focus();
      } finally {
        if (valid(sequence)) browser.setAttribute("aria-busy", "false");
      }
    }

    cancel.focus();
    navigate(input.value.trim());
  }

  window.Palette = { open, close };

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init, { once: true });
  } else {
    init();
  }
})();
