"""Every text is in both languages, and nothing on the pages is written outside the catalogues."""
import json
import re
import unittest
from html.parser import HTMLParser

from tests.support_pages import CLASSIC, FILES, MD_JS, PAGE, PALETTE_JS, REVIEW_JS, V2_SCRIPTS, page, texts
from tests.ui_js_harness import node_available, run_ui_v2_probe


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
    @unittest.skipUnless(node_available(), "Node.js is required")
    def test_browser_uses_the_same_plural_forms(self):
        for language in ("en", "es"):
            result = run_ui_v2_probe("""
                const calls = [0, 1, 3].map(count => uiText("usage_week_calls", { count }));
                console.log(JSON.stringify({ calls }));
            """, language=language)
            self.assertEqual(result["calls"], [
                texts(language)["usage_week_calls_one" if count == 1 else "usage_week_calls_other"].replace("{count}", str(count)) for count in (0, 1, 3)
            ])

    def test_catalogue_keys_and_placeholders_match(self):
        en = texts("en")
        es = texts("es")
        self.assertEqual(en.keys(), es.keys())
        retired = {
            "cli_eval_err_failed", "cli_eval_err_no_reply", "cli_eval_header", "cli_eval_title",
            "cli_help_eval", "cli_help_eval_metric", "cmd_help_eval_recuerda", "cmd_title_eval_recuerda",
            "cli_err_provider_missing", "cli_help_local", "cli_help_local_name",
            "cli_local_already_up", "cli_local_running", "cli_local_title",
            "cli_help_tools", "cli_help_tools_audit", "cli_help_tools_json",
            "cli_tools_audit_section", "cli_tools_audit_summary", "cli_tools_col_client",
            "cli_tools_col_cost", "cli_tools_col_enables", "cli_tools_col_tool",
            "cli_tools_err_json_needs_audit", "cli_tools_footer", "cli_tools_header",
            "cli_tools_note_claude_mcp", "cli_tools_note_claude_web", "cli_tools_note_codex_web",
            "cli_tools_title", "cli_tools_unmeasured", "cmd_field_audit_argv", "cmd_title_herramientas",
            "tools_audit_live", "tools_audit_mcp", "tools_audit_missing_tools", "tools_audit_no_value",
            "tools_audit_sandbox", "tools_audit_search", "tools_audit_skip", "tools_audit_strict",
            "tools_audit_value", "tools_audit_web", "tools_audit_web_off",
            "cli_gh_approved", "cli_help_gh", "cli_help_gh_args", "cli_help_gh_timeout", "cli_help_gh_yes",
            "cmd_err_unclosed_quotes", "cmd_err_word_count", "cmd_field_gh_args", "cmd_help_gh",
            "cmd_title_gh", "sec_gh_web_forbidden", "err_gh_flag", "err_gh_args",
            "err_gh_irreversible", "err_gh_command",
        }
        self.assertEqual(retired & set(en), set(), "Retired command messages remain in messages_en.json")
        self.assertEqual(retired & set(es), set(), "Retired command messages remain in messages_es.json")
        placeholder = re.compile(r"\{([a-z_]+)(?::[^}]*)?\}")
        for key in en:
            self.assertEqual(
                set(placeholder.findall(en[key])),
                set(placeholder.findall(es[key])),
                f"Mismatched placeholders for {key}",
            )

    def test_catalogue_prose_stays_in_its_own_language(self):
        english = set("the this these that those your with from were will been have does please can "
                      "only should which whose whether use choose".split())
        spanish = set("los las del una unos unas para desde hacer puede puedes otros cuando donde "
                      "esta estos esas sobre también después antes elige pulsa con sin qué más".split())
        signals = {"en": english, "es": spanish}
        for language, other in (("en", "es"), ("es", "en")):
            for key, message in texts(language).items():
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
            cli_progress_streaming cli_verdict_saved cli_win_five_short
            cli_zero_tokens cmd_field_id cmd_help_check commit_label console_mode_chat
            console_mode_plan console_usage_in_out consumo_col_prompt_med
            consumo_type_local cost_est_badge ctx_tokens_short data_personal_short diff_label duel_fact_tokens duel_tokens error_generic
            health_what_local init_prop_type_git_init key_panel local_label local_title
            metrics_kind_local metrics_provider_row mode_worktree model_pref_problem model_pref_variant_label
            no panel panel_shortcut perm_col_via plan plans_count_one project_test_outcome provider_name_agy
            provider_name_claude provider_name_codex provider_name_llamacpp provider_name_lmstudio
            provider_name_ollama quota_label_personal report_col_ok risk_irreversible start_kind_node start_kind_python start_kind_rust tokens_count web_tab welcome_ollama_cmd
        """.split())
        english, spanish = texts("en"), texts("es")
        self.assertEqual({key for key, text in english.items() if text == spanish.get(key)}, shared)

    def test_static_shells_use_catalogue_for_visible_strings(self):
        template = PAGE.read_text(encoding="utf-8")
        parser = ShellText()
        parser.feed(template)
        exceptions = {"Chorastra", "Alt N", "Ctrl K"}  # Brand and keyboard shortcut notation.
        strings = {value for value in parser.labels if re.search(r"[A-Za-zÀ-ÿ]", value)}
        keys = texts("en").keys()
        approved = exceptions | {"{{" + key + "}}" for key in keys}
        self.assertEqual(strings - approved, set())
        classic = ShellText()
        classic.feed(CLASSIC.read_text(encoding="utf-8"))
        self.assertEqual({value for value in classic.labels if re.search(r"[A-Za-zÀ-ÿ]", value)}
                         - approved - {"chorastra"}, set())
        self.assertEqual(keys, texts("es").keys())
        scripts = "\n".join(path.read_text(encoding="utf-8") for path in (*V2_SCRIPTS, REVIEW_JS, MD_JS, PALETTE_JS))
        classic_script = re.search(r"<script>(.*?)</script>", CLASSIC.read_text(encoding="utf-8"), re.S).group(1)
        all_scripts = scripts + "\n" + classic_script
        self.assertEqual(set(re.findall(r'(?:uiText|reviewText|mdText|paletteText|classicText)\("([a-z_]+)"', all_scripts)) - keys, set())
        self.assertIn("New chat", page(template, "en"))
        self.assertIn("Chat nuevo", page(template, "es"))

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
        for script_path in V2_SCRIPTS:
            v2_findings = uncatalogued_js_strings(script_path.read_text(encoding="utf-8"), v2_allowed)
            self.assertEqual(v2_findings, [], f"Uncatalogued strings in {script_path.name}: {v2_findings}")
        md_findings = uncatalogued_js_strings(MD_JS.read_text(encoding="utf-8"), {"use strict", "noopener noreferrer"})
        self.assertEqual(md_findings, [], f"Uncatalogued strings in ui_md.js: {md_findings}")
        pal_findings = uncatalogued_js_strings(PALETTE_JS.read_text(encoding="utf-8"), {"use strict"})
        self.assertEqual(pal_findings, [], f"Uncatalogued strings in ui_palette.js: {pal_findings}")
        rev_allowed = {
            "use strict",
            'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])',
        }
        rev_findings = uncatalogued_js_strings(REVIEW_JS.read_text(encoding="utf-8"), rev_allowed)
        self.assertEqual(rev_findings, [], f"Uncatalogued strings in ui_review.js: {rev_findings}")
        classic_script = re.search(r"<script>(.*?)</script>", CLASSIC.read_text(encoding="utf-8"), re.S).group(1)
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

    def test_the_texts_of_the_palette_are_in_the_catalogue(self):
        en = texts("en")
        for cmd in json.loads((FILES / "commands.json").read_text(encoding="utf-8"))["commands"]:
            self.assertIn(cmd["group"], en, cmd["id"])
            self.assertIn(cmd["title"], en, cmd["id"])
            if cmd["help"]:
                self.assertIn(cmd["help"], en, cmd["id"])
            for field in cmd["fields"]:
                self.assertIn(field["label"], en, f"{cmd['id']}.{field['n']}")


if __name__ == "__main__":
    unittest.main()
