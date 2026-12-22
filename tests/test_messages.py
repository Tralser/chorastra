"""Check catalogue parity and guard the migrated Planetarium shell."""
import contextlib
import io
import os
import re
import ast
import json
import tempfile
import threading
import unittest
import urllib.request
from html.parser import HTMLParser
from pathlib import Path
from unittest.mock import patch

from chorastra import (
    agent,
    asistente,
    cli,
    cli_admin,
    cli_ask,
    cli_common,
    cli_help,
    cli_tasks,
    commit_tarea,
    consumo,
    eval_recuerda,
    ficha,
    ficha_cli,
    health,
    herramientas_cli,
    messages,
    models,
    orquestar,
    permisos,
    provider_setup,
    proyectos_cli,
    report,
    ui,
    ui_cmds,
    workcopy,
)
from chorastra.policy import load_config
from chorastra.store import Store


class ShellText(HTMLParser):
    """Locate text and accessible labels in static markup, excluding scripts and styles."""

    def __init__(self):
        super().__init__()
        self.ignored = False
        self.labels = []

    def handle_starttag(self, tag, attrs):
        if tag in ("style", "script"):
            self.ignored = True
        self.labels.extend(value for name, value in attrs if name in ("title", "aria-label", "placeholder") and value)

    def handle_endtag(self, tag):
        if tag in ("style", "script"):
            self.ignored = False

    def handle_data(self, data):
        if not self.ignored and data.strip():
            self.labels.append(data.strip())


def js_tokens(source):
    """Tokenize JS code into (kind, text, line) skipping comments and regex literals."""
    tokens = []
    i = 0
    line = 1
    n = len(source)
    prev_kind = "punct"
    prev_val = ""
    regex_after = set("([{:;,=!?&|+-*%^~<>")

    while i < n:
        ch = source[i]
        if ch in " \t\r\n":
            if ch == "\n":
                line += 1
            i += 1
            continue
        if ch == "/" and i + 1 < n and source[i + 1] == "/":
            i += 2
            while i < n and source[i] != "\n":
                i += 1
            continue
        if ch == "/" and i + 1 < n and source[i + 1] == "*":
            i += 2
            while i + 1 < n and not (source[i] == "*" and source[i + 1] == "/"):
                if source[i] == "\n":
                    line += 1
                i += 1
            i += 2
            continue
        if ch in ("'", '"'):
            start_line = line
            quote = ch
            i += 1
            buf = []
            while i < n and source[i] != quote:
                if source[i] == "\\" and i + 1 < n:
                    nxt = source[i + 1]
                    if nxt == "\n":
                        line += 1
                    buf.append(source[i:i + 2])
                    i += 2
                else:
                    if source[i] == "\n":
                        line += 1
                    buf.append(source[i])
                    i += 1
            i += 1
            val = "".join(buf)
            tokens.append(("str", val, start_line))
            prev_kind, prev_val = "str", val
            continue
        if ch == "`":
            start_line = line
            i += 1
            buf = []
            while i < n and source[i] != "`":
                if source[i] == "\\" and i + 1 < n:
                    if source[i + 1] == "\n":
                        line += 1
                    buf.append(source[i:i + 2])
                    i += 2
                elif source[i] == "$" and i + 1 < n and source[i + 1] == "{":
                    if buf:
                        tokens.append(("tpl", "".join(buf), start_line))
                        buf = []
                    tokens.append(("punct", "${", line))
                    i += 2
                    depth = 1
                    sub_start = i
                    while i < n and depth > 0:
                        if source[i] == "\n":
                            line += 1
                        if source[i] in ("'", '"'):
                            q = source[i]
                            i += 1
                            while i < n and source[i] != q:
                                if source[i] == "\\" and i + 1 < n:
                                    i += 2
                                else:
                                    i += 1
                            i += 1
                        elif source[i] == "`":
                            i += 1
                            while i < n and source[i] != "`":
                                if source[i] == "\\" and i + 1 < n:
                                    i += 2
                                else:
                                    i += 1
                            i += 1
                        elif source[i] == "{":
                            depth += 1
                            i += 1
                        elif source[i] == "}":
                            depth -= 1
                            if depth == 0:
                                break
                            i += 1
                        else:
                            i += 1
                    tokens.extend(js_tokens(source[sub_start:i]))
                    tokens.append(("punct", "}", line))
                    i += 1
                    start_line = line
                else:
                    if source[i] == "\n":
                        line += 1
                    buf.append(source[i])
                    i += 1
            i += 1
            if buf:
                tokens.append(("tpl", "".join(buf), start_line))
            prev_kind, prev_val = "tpl", ""
            continue
        if ch == "/" and (prev_kind == "punct" and (not prev_val or prev_val[-1] in regex_after)
                          or prev_val in ("return", "case", "throw", "typeof", "in", "of")):
            i += 1
            in_class = False
            while i < n:
                if source[i] == "\\" and i + 1 < n:
                    i += 2
                elif source[i] == "[":
                    in_class = True
                    i += 1
                elif source[i] == "]":
                    in_class = False
                    i += 1
                elif source[i] == "/" and not in_class:
                    i += 1
                    while i < n and source[i].isalpha():
                        i += 1
                    break
                else:
                    i += 1
            prev_kind, prev_val = "regex", ""
            continue
        if ch.isalpha() or ch in "_$":
            j = i + 1
            while j < n and (source[j].isalnum() or source[j] in "_$"):
                j += 1
            val = source[i:j]
            tokens.append(("id", val, line))
            prev_kind, prev_val = "id", val
            i = j
            continue
        if ch.isdigit():
            j = i + 1
            while j < n and (source[j].isalnum() or source[j] == "."):
                j += 1
            val = source[i:j]
            tokens.append(("num", val, line))
            prev_kind, prev_val = "num", val
            i = j
            continue
        tokens.append(("punct", ch, line))
        prev_kind, prev_val = "punct", ch
        i += 1
    return tokens


def uncatalogued_js_strings(source, allowed=()):
    """Find string/template literals in JS that look like uncatalogued user-visible prose."""
    allowed_set = set(allowed)
    toks = js_tokens(source)
    findings = []
    spanish_chars = re.compile(r"[áéíóúüñÁÉÍÓÚÜÑ¿¡«»]")
    prose = re.compile(r"[A-Za-zÀ-ÿ]{2,}\s+[A-Za-zÀ-ÿ]{2,}")
    shortcut = re.compile(r"^(?:Ctrl|Alt|Shift|Enter|Esc|Tab|F\d+|Space|[A-Z]|[,+ ])+$")
    for idx, (kind, val, line) in enumerate(toks):
        if kind not in ("str", "tpl"):
            continue
        # Skip CSS style blocks
        if "\n" in val and ("{" in val and "}" in val and ":" in val and ";" in val):
            continue
        stripped = val.strip()
        if not stripped or stripped in allowed_set:
            continue
        # Identify CSS className / 2nd arg of el(tag, cls, ...)
        prev1 = toks[idx - 1][1] if idx >= 1 else ""
        prev2 = toks[idx - 2][1] if idx >= 2 else ""
        prev3 = toks[idx - 3][1] if idx >= 3 else ""
        prev4 = toks[idx - 4][1] if idx >= 4 else ""
        prev5 = toks[idx - 5][1] if idx >= 5 else ""
        is_class = (prev2 in ("className", "cls") and prev1 == "=") or (prev4 == "el" and prev3 == "(" and prev1 == ",")
        if is_class and re.fullmatch(r"[a-z0-9_\- ]+", stripped):
            continue
        # Skip technical identifiers, URLs, selectors, format strings
        if stripped.startswith(("/", "#", ".", "[", "http", "application/", "text/", "data-", "lang-", "rv-", "pal-")):
            continue
        if spanish_chars.search(stripped):
            findings.append((line, stripped))
            continue
        if prose.search(stripped):
            if shortcut.fullmatch(stripped):
                continue
            if re.fullmatch(r"[a-z0-9_.\-/: ]+", stripped) and any(
                c in stripped for c in ("--", "==", "&&", "||", "=>", "()", "[]")
            ):
                continue
            findings.append((line, stripped))
            continue
        # Check single-word literals directly passed to visible UI sinks
        is_el_text = (prev5 == "el" and prev4 == "(" and prev1 == ",")
        if (prev2 in ("textContent", "title", "placeholder") and prev1 == "="
                or prev2 in ("say", "ask", "confirm", "prompt", "ghostBtn", "mainBtn", "byLine", "button", "btn", "setTitle", "setLive")
                and prev1 == "("
                or is_el_text):
            if re.search(r"[A-Za-zÀ-ÿ]{2,}", stripped) and not shortcut.fullmatch(stripped) and not re.fullmatch(r"[a-z0-9_]+:[a-z0-9_]+", stripped):
                findings.append((line, stripped))
    return findings


class TestMessages(unittest.TestCase):
    def test_plural_forms_match_counts_in_both_languages(self):
        for language, words in (("en", ("call", "calls")), ("es", ("llamada", "llamadas"))):
            config = {"language": language}
            for count, noun in ((0, words[1]), (1, words[0]), (3, words[1])):
                with self.subTest(language=language, count=count):
                    self.assertTrue(messages.plural("usage_week_calls", count, config).endswith(f"{count} {noun}"))

    def test_browser_uses_the_same_plural_forms(self):
        from ui_js_harness import node_available, run_ui_v2_probe

        if not node_available():
            self.skipTest("Node.js is required for the UI probe")
        for language in ("en", "es"):
            result = run_ui_v2_probe("""
                const calls = [0, 1, 3].map(count => uiText("usage_week_calls", { count }));
                console.log(JSON.stringify({ calls }));
            """, language=language)
            self.assertEqual(result["calls"], [
                messages.plural("usage_week_calls", count, {"language": language}) for count in (0, 1, 3)
            ])

    def test_catalogue_keys_and_placeholders_match(self):
        en = messages.catalog("en")
        es = messages.catalog("es")
        self.assertEqual(en.keys(), es.keys())
        placeholder = re.compile(r"\{([a-z_]+)(?::[^}]*)?\}")
        for key in en:
            self.assertEqual(
                set(placeholder.findall(en[key])),
                set(placeholder.findall(es[key])),
                f"Mismatched placeholders for {key}",
            )

    def test_cli_uses_language_specific_grouping(self):
        self.assertIn("12,345", messages.text("cli_progress_streaming", {"language": "en"}, tokens=12345))
        self.assertIn("12.345", messages.text("cli_progress_streaming", {"language": "es"}, tokens=12345))

    def test_catalogue_prose_stays_in_its_own_language(self):
        english = set("the this these that those your with from were will been have does please can "
                      "only should which whose whether use choose".split())
        spanish = set("los las del una unos unas para desde hacer puede puedes otros cuando donde "
                      "esta estos esas sobre también después antes elige pulsa con sin qué más".split())
        signals = {"en": english, "es": spanish}
        for language, other in (("en", "es"), ("es", "en")):
            for key, message in messages.catalog(language).items():
                prose = re.sub(r"\{[^}]*\}|\x60[^\x60]*\x60|https?://\S+", "", message.casefold())
                words = re.findall(r"[a-záéíóúüñ]+", prose)
                matches = lambda code: sum(word in signals[code] for word in words)
                self.assertLess(matches(other) - matches(language), 3, (language, key, message))

    def test_catalogues_only_share_intentionally_identical_messages(self):
        shared = set("""
            auditor auto auto_pool budget_normal chat chats_count_one chats_count_other chats_heading
            classic_no_lower classic_panel classic_tok_short classic_window_five_short cli_agent_error
            cli_chat_title cli_check_db_err cli_check_errors_one cli_consumo_auto_no cli_consumo_auto_yes
            cli_help_sym_brand cli_help_sym_error cli_perm_mode_plan cli_plan_title cli_progress_elapsed
            cli_progress_streaming cli_tools_note_codex_web cli_verdict_saved cli_win_five_short
            cli_zero_tokens cmd_field_id cmd_help_check cmd_title_gh commit_label console_mode_chat
            console_mode_plan console_usage_in_out consumo_col_prompt_med
            consumo_type_local cost_est_badge ctx_tokens_short data_personal_short diff_label error_generic
            health_mark_ok health_what_local init_prop_type_git_init key_panel local_label local_title
            metrics_kind_local metrics_provider_row mode_worktree model_pref_problem model_pref_variant_label
            no panel panel_shortcut perm_col_via plan plans_count_one project_test_outcome provider_name_agy
            provider_name_claude provider_name_codex provider_name_llamacpp provider_name_lmstudio
            provider_name_ollama quota_label_personal report_col_ok risk_irreversible tokens_count welcome_ollama_cmd
        """.split())
        english, spanish = messages.catalog("en"), messages.catalog("es")
        self.assertEqual({key for key, text in english.items() if text == spanish.get(key)}, shared)

    def test_static_shells_use_catalogue_for_visible_strings(self):
        template = ui.PAGE.read_text(encoding="utf-8")
        parser = ShellText()
        parser.feed(template)
        exceptions = {"Chorastra", "Alt N", "Ctrl K"}  # Brand and keyboard shortcut notation.
        strings = {value for value in parser.labels if re.search(r"[A-Za-zÀ-ÿ]", value)}
        keys = messages.catalog("en").keys()
        approved = exceptions | {"{{" + key + "}}" for key in keys}
        self.assertEqual(strings - approved, set())
        classic = ShellText()
        classic.feed(ui.CLASSIC.read_text(encoding="utf-8"))
        self.assertEqual({value for value in classic.labels if re.search(r"[A-Za-zÀ-ÿ]", value)}
                         - approved - {"chorastra"}, set())
        self.assertEqual(keys, messages.catalog("es").keys())
        scripts = "\n".join(path.read_text(encoding="utf-8") for path in (*ui.V2_SCRIPTS, ui.REVIEW_JS, ui.MD_JS, ui.PALETTE_JS))
        classic_script = re.search(r"<script>(.*?)</script>", ui.CLASSIC.read_text(encoding="utf-8"), re.S).group(1)
        all_scripts = scripts + "\n" + classic_script
        self.assertEqual(set(re.findall(r'(?:uiText|reviewText|mdText|paletteText|classicText)\("([a-z_]+)"', all_scripts)) - keys, set())
        self.assertIn("New chat", messages.page(template, "en"))
        self.assertIn("Chat nuevo", messages.page(template, "es"))

    def test_all_ui_scripts_have_no_uncatalogued_visible_strings(self):
        v2_allowed = {
            "use strict",
            "Agy Claude",
            "Qwen 4B",
            "Qwen IQ4",
            "translate(380 118)",
            "M6 34 A25 25 0 0 1 56 34",
            "Weekly Limit Remaining",
            r"\n\nPlan aprobado:",
            "diff --git ",
            "noopener noreferrer",
            "pre code",
            "input.pname",
            "button:not(:disabled)",
            "Chorastra",
            " · Chorastra",
            "Chorastra · ",
            "KB",
            "B",
            " s",
            " min",
            " K",
            " %",
            "403",
        }
        for script_path in ui.V2_SCRIPTS:
            v2_findings = uncatalogued_js_strings(script_path.read_text(encoding="utf-8"), v2_allowed)
            self.assertEqual(v2_findings, [], f"Uncatalogued strings in {script_path.name}: {v2_findings}")
        md_findings = uncatalogued_js_strings(ui.MD_JS.read_text(encoding="utf-8"), {"use strict", "noopener noreferrer"})
        self.assertEqual(md_findings, [], f"Uncatalogued strings in ui_md.js: {md_findings}")
        pal_findings = uncatalogued_js_strings(ui.PALETTE_JS.read_text(encoding="utf-8"), {"use strict"})
        self.assertEqual(pal_findings, [], f"Uncatalogued strings in ui_palette.js: {pal_findings}")
        rev_allowed = {
            "use strict",
            'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])',
        }
        rev_findings = uncatalogued_js_strings(ui.REVIEW_JS.read_text(encoding="utf-8"), rev_allowed)
        self.assertEqual(rev_findings, [], f"Uncatalogued strings in ui_review.js: {rev_findings}")
        classic_script = re.search(r"<script>(.*?)</script>", ui.CLASSIC.read_text(encoding="utf-8"), re.S).group(1)
        classic_allowed = {
            "use strict",
            "chorastra",
            "Chorastra",
            "Chorastra · ",
            "Weekly Limit Remaining",
            "11px ",
            "403",
            " s",
            "KB",
            "B",
        }
        classic_findings = uncatalogued_js_strings(classic_script, classic_allowed)
        self.assertEqual(classic_findings, [], f"Uncatalogued strings in ui_page.html script: {classic_findings}")

    def test_command_palette_catalog_uses_message_catalog(self):
        en = messages.catalog("en")
        es = messages.catalog("es")
        for cmd in ui_cmds.CATALOG:
            self.assertIn(cmd["group"], en, cmd["id"])
            self.assertIn(cmd["title"], en, cmd["id"])
            if cmd["help"]:
                self.assertIn(cmd["help"], en, cmd["id"])
            for field in cmd["fields"]:
                self.assertIn(field["label"], en, f"{cmd['id']}.{field['n']}")
        cat_en = ui_cmds.catalog(["ollama"], lang="en")
        cat_es = ui_cmds.catalog(["ollama"], lang="es")
        by_en = {c["id"]: c for c in cat_en["commands"]}
        by_es = {c["id"]: c for c in cat_es["commands"]}
        self.assertEqual(by_en["models"]["title"], en["cmd_title_models"])
        self.assertEqual(by_es["models"]["title"], es["cmd_title_models"])
        self.assertNotEqual(by_en["models"]["title"], by_es["models"]["title"])

    def test_core_parser_help_uses_catalogue(self):
        catalogue = messages.catalog("en")
        targets = [
            (cli, "main"),
            (__import__("chorastra.agent_cli", fromlist=["register"]), "register"),
            (commit_tarea, "register"),
            (orquestar, "register"),
            (proyectos_cli, "register"),
            (ficha_cli, "register"),
            (eval_recuerda, "register"),
            (asistente, "register"),
            (herramientas_cli, "register"),
        ]
        for module, fn_name in targets:
            tree = ast.parse(Path(module.__file__).read_text(encoding="utf-8"))
            fn = next(node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == fn_name)
            for node in ast.walk(fn):
                if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute) and node.func.attr == "add_parser":
                    help_kw = [kw for kw in node.keywords if kw.arg == "help"]
                    self.assertEqual(len(help_kw), 1, f"{module.__name__}.{fn_name}: add_parser missing help")
                if isinstance(node, ast.keyword) and node.arg == "help":
                    is_suppress = (
                        isinstance(node.value, ast.Attribute)
                        and isinstance(node.value.value, ast.Name)
                        and node.value.value.id == "argparse"
                        and node.value.attr == "SUPPRESS"
                    )
                    if is_suppress:
                        continue
                    self.assertIsInstance(node.value, ast.Subscript, f"{module.__name__}.{fn_name}: help not subscript")
                    self.assertIn(node.value.slice.value, catalogue, f"{module.__name__}.{fn_name}: unknown key")

    def test_python_message_keys_exist_in_catalogue(self):
        catalogue = messages.catalog("en")
        pkg_dir = Path(messages.__file__).parent
        missing = []
        for path in sorted(pkg_dir.glob("*.py")):
            tree = ast.parse(path.read_text(encoding="utf-8"))
            for node in ast.walk(tree):
                if not isinstance(node, ast.Call) or not node.args:
                    continue
                is_msg_call = (
                    isinstance(node.func, ast.Name) and node.func.id in ("msg_text", "text")
                ) or (
                    isinstance(node.func, ast.Attribute)
                    and node.func.attr == "text"
                    and isinstance(node.func.value, ast.Name)
                    and node.func.value.id == "messages"
                )
                if not is_msg_call:
                    continue
                arg = node.args[0]
                if isinstance(arg, ast.Constant) and isinstance(arg.value, str):
                    if arg.value not in catalogue:
                        missing.append((path.name, node.lineno, arg.value))
                elif isinstance(arg, ast.IfExp):
                    for branch in (arg.body, arg.orelse):
                        if isinstance(branch, ast.Constant) and isinstance(branch.value, str):
                            if branch.value not in catalogue:
                                missing.append((path.name, node.lineno, branch.value))
        self.assertEqual(missing, [], f"Unknown message keys in Python modules: {missing}")

    def test_cli_handlers_have_no_uncatalogued_prose(self):
        cli_modules = (
            cli,
            cli_common,
            cli_ask,
            cli_tasks,
            cli_admin,
            cli_help,
            agent,
            commit_tarea,
            orquestar,
            proyectos_cli,
            ficha_cli,
            eval_recuerda,
            asistente,
            herramientas_cli,
        )
        spanish_chars = re.compile(r"[áéíóúüñÁÉÍÓÚÜÑ¿¡«»]")
        prose = re.compile(r"[A-Za-zÀ-ÿ]{2,}\s+[A-Za-zÀ-ÿ]{2,}")

        def literal_parts(expr):
            if isinstance(expr, ast.Constant) and isinstance(expr.value, str):
                return [expr.value]
            if isinstance(expr, ast.JoinedStr):
                return [v.value for v in expr.values if isinstance(v, ast.Constant) and isinstance(v.value, str)]
            if isinstance(expr, ast.BinOp) and isinstance(expr.op, ast.Add):
                return literal_parts(expr.left) + literal_parts(expr.right)
            if isinstance(expr, ast.IfExp):
                return literal_parts(expr.body) + literal_parts(expr.orelse)
            return []

        findings = []
        for module in cli_modules:
            tree = ast.parse(Path(module.__file__).read_text(encoding="utf-8"))
            for fn in (n for n in tree.body if isinstance(n, ast.FunctionDef)):
                if not (fn.name.startswith(("cmd_", "_cmd_")) or fn.name in ("main", "guardar_manual", "actualizar_pendientes", "prepare", "details", "commit", "pedir_plan", "ejecutar", "responder", "_parse_aprobar")):
                    continue
                for node in ast.walk(fn):
                    exprs = []
                    if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id == "print":
                        exprs.extend(node.args)
                    elif isinstance(node, ast.Raise) and isinstance(node.exc, ast.Call):
                        if isinstance(node.exc.func, ast.Name) and node.exc.func.id == "PolicyError":
                            exprs.extend(node.exc.args)
                    for expr in exprs:
                        for text in literal_parts(expr):
                            stripped = text.strip()
                            if not stripped:
                                continue
                            if spanish_chars.search(stripped) or prose.search(stripped):
                                findings.append((Path(module.__file__).name, fn.name, node.lineno, stripped))
        self.assertEqual(findings, [], f"Uncatalogued CLI prose: {findings}")

    def test_cli_help_and_outputs_follow_configured_language(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            for lang in ("en", "es"):
                provider_setup.configure_language(home, lang)
                cat = messages.catalog(lang)
                with patch.dict(os.environ, {"CHORASTRA_HOME": str(home)}):
                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        with self.assertRaises(SystemExit) as cm:
                            cli.main(["--help"])
                    self.assertEqual(cm.exception.code, 0)
                    self.assertIn(cat["cli_help_show"], buf.getvalue())
                    self.assertIn(cat["cli_help_ficha"], buf.getvalue())

                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main(["cancel", "T-nonexistent"])
                    self.assertEqual(rc, 2)
                    self.assertIn(cat["cli_task_missing"], buf.getvalue())

                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main(["memory", "pending"])
                    self.assertEqual(rc, 0)
                    self.assertIn(messages.catalog(lang)["cli_memory_no_proposals"], buf.getvalue())

                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main(["ficha", "demo", "ver"])
                    self.assertEqual(rc, 0)
                    self.assertIn(messages.catalog(lang)["cli_ficha_empty"].format(project="demo"), buf.getvalue())

                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main(["herramientas"])
                    self.assertEqual(rc, 0)
                    self.assertIn(messages.catalog(lang)["cli_tools_header"], buf.getvalue())

                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main(["permisos", "demo"])
                    self.assertEqual(rc, 0)
                    self.assertIn(messages.catalog(lang)["cli_perm_all_tools"], buf.getvalue())

                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        with self.assertRaises(SystemExit) as cm:
                            cli.main(["ficha", "--help"])
                    self.assertEqual(cm.exception.code, 0)
                    self.assertIn(messages.catalog(lang)["cli_help_ficha_version"], buf.getvalue())

                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main(["models"])
                    self.assertEqual(rc, 0)
                    self.assertIn(cat["cli_models_title"], buf.getvalue())

                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main(["report"])
                    self.assertEqual(rc, 0)
                    self.assertIn(cat["report_usage_header"], buf.getvalue())

                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main(["consumo"])
                    self.assertEqual(rc, 0)
                    self.assertIn(cat["consumo_model_title"], buf.getvalue())
                    self.assertIn(cat["consumo_mode_title"], buf.getvalue())

                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main(["aprobaciones"])
                    self.assertEqual(rc, 0)
                    self.assertIn(cat["perm_no_approvals"], buf.getvalue())

                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        cli.main(["check"])
                    self.assertIn(cat["health_what_db"], buf.getvalue())
                    self.assertIn(cat["health_what_quality"], buf.getvalue())

                    self.assertEqual(workcopy.render([], {"language": lang}), cat["workcopy_no_changes"])

    def test_cli_renderers_have_no_uncatalogued_prose(self):
        targets = (
            (health, ("checks", "render", "render_check")),
            (models, ("render", "format_window_line", "short_window_label")),
            (report, ("render",)),
            (consumo, ("render_estimate", "render_por_modo", "render_por_modelo", "preview")),
            (permisos, ("render",)),
            (workcopy, ("render",)),
        )
        spanish_chars = re.compile(r"[áéíóúüñÁÉÍÓÚÜÑ¿¡«»]")
        prose = re.compile(r"[A-Za-zÀ-ÿ]{2,}\s+[A-Za-zÀ-ÿ]{2,}")
        allowed = {"elección del cliente", "5 horas", "weekly limit remaining", "five hour limit remaining"}
        findings = []
        for module, fn_names in targets:
            tree = ast.parse(Path(module.__file__).read_text(encoding="utf-8"))
            for fn in (n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name in fn_names):
                docstring = fn.body[0].value if fn.body and isinstance(fn.body[0], ast.Expr) else None
                for node in ast.walk(fn):
                    if node is docstring:
                        continue
                    if isinstance(node, ast.Constant) and isinstance(node.value, str):
                        val = node.value.strip()
                        if not val or val in allowed:
                            continue
                        # Skip SQL queries inside checks()
                        if val.startswith(("SELECT ", "PRAGMA ", "AND ", ") AND ")):
                            continue
                        if spanish_chars.search(val) or prose.search(val):
                            findings.append((Path(module.__file__).name, fn.name, node.lineno, val))
        self.assertEqual(findings, [], f"Uncatalogued prose in CLI renderers: {findings}")

    def test_ficha_accepts_english_section_headings(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            store = Store(home / "chorastra.db")
            english_brief = "## Goal\n- Build cache.\n\n## Done\n- Added tests.\n"
            saved = ficha_cli.guardar_manual(home, store, "demo", english_brief, "")
            self.assertIsNotNone(saved)
            parsed = ficha.parse(ficha.leer(home, "demo"))
            self.assertIn("Build cache.", parsed["Objetivo"])
            self.assertIn("Added tests.", parsed["Hecho"])

    def test_health_localizes_quota_window_names(self):
        self.assertEqual(health._win_label("Weekly Limit Remaining", {"language": "en"}), "weekly")
        self.assertEqual(health._win_label("Weekly Limit Remaining", {"language": "es"}), "semanal")
        self.assertEqual(health._win_label("Five Hour Limit Remaining", {"language": "en"}), "5 hours")
        self.assertEqual(health._win_label("Five Hour Limit Remaining", {"language": "es"}), "5 horas")

    def test_system_language_and_explicit_setting(self):
        with patch("chorastra.messages.locale.getlocale", return_value=("Spanish_Chile", "UTF-8")):
            self.assertEqual(messages.language({}), "es")
            self.assertEqual(messages.language({"language": "en"}), "en")
        with patch("chorastra.messages.locale.getlocale", return_value=(None, None)):
            self.assertEqual(messages.language({}), "en")
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            provider_setup.configure_language(home, "es")
            self.assertEqual(messages.language(load_config(home)), "es")

    def test_settings_language_changes_the_served_shell_and_catalogue(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            provider_setup.configure_language(home, "en")
            server, _ = ui.make_server(0, home)
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            base = f"http://127.0.0.1:{server.server_address[1]}"
            try:
                with urllib.request.urlopen(base + "/", timeout=3) as response:
                    self.assertIn(b'<html lang="en">', response.read())
                request = urllib.request.Request(
                    base + "/api/provider-setup",
                    json.dumps({"action": "language", "language": "es"}).encode(),
                    {"Content-Type": "application/json", "X-Chorastra-Token": server.token},
                )
                with urllib.request.urlopen(request, timeout=3) as response:
                    self.assertEqual(response.status, 200)
                with urllib.request.urlopen(base + "/", timeout=3) as response:
                    page = response.read()
                    self.assertIn(b'<html lang="es">', page)
                    self.assertIn(b"Chat nuevo", page)
                with urllib.request.urlopen(base + "/messages.js", timeout=3) as response:
                    self.assertIn(b'"language": "es"', response.read())
            finally:
                server.shutdown()
                server.server_close()
                thread.join()
