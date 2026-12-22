"""Tests for chorastra.term: colors, symbols, bars, truncation, tables, and fallbacks."""
import contextlib
import io
import unittest

from chorastra import term


class FakeStream(io.StringIO):
    def __init__(self, *, tty: bool = True, encoding: str = "utf-8"):
        super().__init__()
        self._tty = tty
        self._encoding = encoding

    @property
    def encoding(self):
        return self._encoding

    def isatty(self):
        return self._tty


class TestColorAndEncodingDetection(unittest.TestCase):
    def test_no_color_when_not_tty_unless_forced(self):
        pipe = FakeStream(tty=False)
        self.assertEqual(term.detect_color_mode(pipe, env={}), "none")
        self.assertEqual(term.detect_color_mode(pipe, env={"FORCE_COLOR": "1"}), "16")
        self.assertEqual(
            term.detect_color_mode(pipe, env={"FORCE_COLOR": "1", "COLORTERM": "truecolor"}),
            "24",
        )

    def test_no_color_and_plain_always_disable_color(self):
        tty = FakeStream(tty=True)
        env = {"COLORTERM": "truecolor", "FORCE_COLOR": "1", "NO_COLOR": "1"}
        self.assertEqual(term.detect_color_mode(tty, env=env, vt_enabler=lambda _: True), "none")
        env2 = {"COLORTERM": "truecolor", "FORCE_COLOR": "1"}
        self.assertEqual(term.detect_color_mode(tty, env=env2, plain=True, vt_enabler=lambda _: True), "none")

    def test_truecolor_vs_16color_and_windows_vt_fallback(self):
        tty = FakeStream(tty=True)
        self.assertEqual(
            term.detect_color_mode(tty, env={"WT_SESSION": "abc"}, vt_enabler=lambda _: True),
            "24",
        )
        self.assertEqual(
            term.detect_color_mode(tty, env={"TERM_PROGRAM": "vscode"}, vt_enabler=lambda _: True),
            "24",
        )
        self.assertEqual(
            term.detect_color_mode(tty, env={}, vt_enabler=lambda _: True),
            "16",
        )
        # If Windows VT cannot be enabled on a classic console without FORCE_COLOR, fall back to no color.
        if term.os.name == "nt":
            self.assertEqual(
                term.detect_color_mode(tty, env={}, vt_enabler=lambda _: False),
                "none",
            )

    def test_unicode_detection_and_ascii_fallback(self):
        self.assertTrue(term.supports_unicode(FakeStream(encoding="utf-8")))
        self.assertFalse(term.supports_unicode(FakeStream(encoding="cp1252")))
        self.assertFalse(term.supports_unicode(FakeStream(encoding="ascii")))
        self.assertFalse(term.supports_unicode(FakeStream(encoding="cp437")))


class TestThemeRendering(unittest.TestCase):
    def test_24bit_and_16color_ansi_codes(self):
        t24 = term.Theme(color_mode="24", unicode_ok=True, width=80)
        s24 = t24.style("Chorastra", "brass_bright", bold=True)
        self.assertIn("\x1b[1;38;2;240;176;70m", s24)
        self.assertTrue(s24.endswith("\x1b[0m"))
        self.assertEqual(term.strip_ansi(s24), "Chorastra")

        t16 = term.Theme(color_mode="16", unicode_ok=True, width=80)
        s16 = t16.style("ready", "cyan")
        self.assertEqual(s16, "\x1b[96mready\x1b[0m")

        t0 = term.Theme(color_mode="none", unicode_ok=True, width=80)
        self.assertEqual(t0.style("Chorastra", "brass_bright", bold=True), "Chorastra")

    def test_symbols_unicode_and_ascii(self):
        tu = term.Theme(color_mode="none", unicode_ok=True, width=80)
        self.assertEqual(
            (tu.sym("brand"), tu.sym("paid"), tu.sym("local"), tu.sym("warn"), tu.sym("off"), tu.sym("error"), tu.sym("summary")),
            ("◉", "●", "○", "◐", "◌", "✗", "✦"),
        )
        ta = term.Theme(color_mode="none", unicode_ok=False, width=80)
        self.assertEqual(
            (ta.sym("brand"), ta.sym("paid"), ta.sym("local"), ta.sym("warn"), ta.sym("off"), ta.sym("error"), ta.sym("summary")),
            ("*", "*", "o", "~", "-", "x", "*"),
        )

    def test_quota_bars_tones_and_ascii_fallback(self):
        tu = term.Theme(color_mode="24", unicode_ok=True, width=80)
        # Always 10 cells wide in Unicode
        for pct in (0, 3, 15, 48, 84, 96, 100):
            raw = term.strip_ansi(tu.quota_bar(pct))
            self.assertEqual(len(raw), 10, f"pct={pct}: {raw!r}")
        # Tone thresholds: <5 red, <=15 amber, >15 cyan
        self.assertEqual(tu.quota_tone(3, reserve=5), "error")
        self.assertEqual(tu.quota_tone(12, reserve=5), "warn")
        self.assertEqual(tu.quota_tone(48, reserve=5), "cyan")
        # Numeric percentage always accompanies bar in quota_meter
        meter = term.strip_ansi(tu.quota_meter(48))
        self.assertIn("48%", meter)
        self.assertIn("▐", meter)

        ta = term.Theme(color_mode="none", unicode_ok=False, width=80)
        self.assertEqual(ta.quota_bar(30), "[###-------]")
        self.assertEqual(ta.quota_meter(30), "[###-------]  30%")

    def test_truncation_respects_width_and_closes_ansi(self):
        t = term.Theme(color_mode="24", unicode_ok=True, width=80)
        styled = t.style("A very long line of text that must not wrap", "cyan")
        cut = t.truncate(styled, 15)
        self.assertEqual(term.visible_len(cut), 15)
        self.assertTrue(term.strip_ansi(cut).endswith("…"))
        # Closing reset must appear before ellipsis so color does not leak
        self.assertIn("\x1b[0m", cut)

        ta = term.Theme(color_mode="none", unicode_ok=False, width=80)
        self.assertEqual(ta.truncate("abcdefghijkl", 8), "abcde...")

    def test_header_section_item_summary_and_table_fit_80_and_120_cols(self):
        for width in (80, 120):
            t = term.Theme(color_mode="none", unicode_ok=True, width=width)
            lines = [
                t.header("health check", "0 tokens"),
                t.section("Paid plans"),
                t.item(t.icon("paid"), "Codex", t.quota_meter(48) + "  week · resets 20 Dec"),
                t.subitem(t.quota_meter(3) + "  5 h · resets 21:46"),
                t.summary("2 paid, 3 local ready · 1 warning"),
            ]
            lines.extend(
                t.table(
                    ["Provider", "Model", "Input", "Notes"],
                    [["codex", "gpt-5.4-codex", "12,340", "A very long note " * 8]],
                    aligns=["<", "<", ">", "<"],
                )
            )
            for line in lines:
                self.assertLessEqual(term.visible_len(line), width, f"Line exceeded {width}: {line!r}")

    def test_progress_clears_on_exit_and_is_silent_in_plain_or_pipe(self):
        tty = FakeStream(tty=True, encoding="utf-8")
        t = term.Theme(color_mode="24", unicode_ok=True, width=80, stream=tty)
        with term.Progress(t, stream=tty) as p:
            p.update("  ◐ Codex · working 3 s")
        out = tty.getvalue()
        self.assertIn("Codex", out)
        self.assertTrue(out.endswith("\r\x1b[2K"))

        pipe = FakeStream(tty=False, encoding="utf-8")
        tp = term.Theme(color_mode="none", unicode_ok=True, width=80, stream=pipe)
        with term.Progress(tp, stream=pipe) as p:
            p.update("  ◐ Codex · working 3 s")
        self.assertEqual(pipe.getvalue(), "")

        tty2 = FakeStream(tty=True, encoding="utf-8")
        tplain = term.Theme(color_mode="none", unicode_ok=True, width=80, stream=tty2, plain=True)
        with term.Progress(tplain, stream=tty2) as p:
            p.update("  ◐ Codex · working 3 s")
        self.assertEqual(tty2.getvalue(), "")

    def test_functional_primitives_markdown_diff_and_prop_bar(self):
        sample_md = (
            "# Architecture\n\n"
            "Use `workcopy.prepare` with **zero** extra tokens.\n"
            "- First bullet item with enough words to verify clean wrapping at narrow widths\n"
            "1. Numbered step\n"
            "> Quoted note\n\n"
            "```python\n"
            "def greet(name: str) -> str:\n"
            "    return f'Hello {name}'\n"
            "```\n"
        )
        diff_lines = [
            (" ", "def greet(name: str) -> str:"),
            ("-", "    return f'Hello {name}'"),
            ("+", "    return f'Hola {name}'"),
        ]
        for width in (80, 120):
            for color_mode in ("24", "none"):
                for unicode_ok in (True, False):
                    th = term.Theme(color_mode=color_mode, unicode_ok=unicode_ok, width=width, plain=(color_mode == "none"))
                    bar = th.prop_bar(30, 100, cells=8)
                    rule = th.rule("Section")
                    md = th.markdown(sample_md)
                    hunk = "\n".join(th.diff_hunk(0, "@@ -4,3 +4,3 @@ def module():", diff_lines))
                    for rendered in (bar, rule, md, hunk):
                        if color_mode == "none":
                            self.assertNotIn("\x1b[", rendered)
                        if not unicode_ok:
                            term.strip_ansi(rendered).encode("ascii")
                    self.assertIn("Architecture", term.strip_ansi(md))
                    self.assertIn("`workcopy.prepare`", term.strip_ansi(md))
                    self.assertIn("- First bullet item", term.strip_ansi(md))
                    self.assertIn("def greet(name: str) -> str:", term.strip_ansi(md))
                    for line in md.splitlines():
                        self.assertLessEqual(term.visible_len(line), width, line)
                    plain_hunk = term.strip_ansi(hunk)
                    self.assertIn("[#0] @@ -4,3 +4,3 @@", plain_hunk)
                    self.assertIn(" 4  4 ", plain_hunk)
                    self.assertIn(" 5    ", plain_hunk)
                    self.assertIn("    5 ", plain_hunk)
                    self.assertIn("+    return f'Hola {name}'", plain_hunk)
                    self.assertIn("-    return f'Hello {name}'", plain_hunk)


class TestCheckAndModelsPlanetarium(unittest.TestCase):
    def _seeded_store(self, temp_dir):
        import time
        from pathlib import Path
        from chorastra.store import Store

        now = time.time()
        in_2h = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now + 7200))
        in_3d = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now + 3 * 86400))
        store = Store(Path(temp_dir) / "chorastra.db")
        store.observe_quota("codex", "available", "codex app-server", window="Five Hour Limit Remaining", remaining=3.0, resets_at=in_2h)
        store.observe_quota("codex", "available", "codex app-server", window="Weekly Limit Remaining", remaining=48.0, resets_at=in_3d)
        store.observe_quota("agy", "available", "agy", scope="Gemini Models", window="Gemini Models / Five Hour Limit Remaining", remaining=96.0)
        store.observe_quota("agy", "available", "agy", scope="Gemini Models", window="Gemini Models / Weekly Limit Remaining", remaining=84.0, resets_at=in_3d)
        return store

    def test_check_and_models_fit_80_and_120_cols_plain_ascii_and_bilingual(self):
        import tempfile
        from chorastra import health, models
        from chorastra.policy import DEFAULT_CONFIG

        with tempfile.TemporaryDirectory() as tmp:
            store = self._seeded_store(tmp)
            for lang in ("en", "es"):
                cfg = {**DEFAULT_CONFIG, "language": lang}
                for width in (80, 120):
                    for unicode_ok in (True, False):
                        th = term.Theme(color_mode="none", unicode_ok=unicode_ok, width=width, plain=True)
                        chk, rc = health.render_check(store, cfg, inside=frozenset({"claude"}), theme=th)
                        self.assertEqual(rc, 0)
                        mod = models.render(models.overview(store, cfg), cfg, theme=th)
                        for out in (chk, mod):
                            self.assertNotIn("\x1b[", out)
                            self.assertNotIn("D13", out)
                            self.assertNotIn("Five Hour Limit Remaining", out)
                            self.assertNotIn("Weekly Limit Remaining", out)
                            self.assertNotIn("quick_check", out)
                            self.assertNotIn("AVISO", out)
                            if not unicode_ok:
                                out.encode("ascii" if lang == "en" else "cp1252")
                            for line in out.splitlines():
                                self.assertLessEqual(
                                    term.visible_len(line),
                                    width,
                                    f"lang={lang} width={width} unicode={unicode_ok} overflow: {line!r}",
                                )
                        if not unicode_ok:
                            self.assertIn("[", mod)
                        self.assertIn("3%", mod)
                        self.assertIn("48%", mod)
                        self.assertIn("96%", mod)
                        self.assertIn("84%", mod)


class TestFullCliPlanetariumRedesign(unittest.TestCase):
    """Verify all redesigned CLI commands at 80 and 120 cols, EN/ES, plain/NO_COLOR/ASCII, and --json."""

    def test_no_raw_ansi_outside_term_module(self):
        import re
        from pathlib import Path

        pkg = Path(term.__file__).parent
        ansi_pat = re.compile(r"\\x1b\[|\\033\[|\\u001b\[")
        offenders = []
        for path in sorted(pkg.glob("*.py")):
            if path.name == "term.py":
                continue
            src = path.read_text(encoding="utf-8")
            if ansi_pat.search(src):
                offenders.append(path.name)
        self.assertEqual(offenders, [], f"Raw ANSI codes found outside term.py: {offenders}")

    def test_help_covers_all_subcommands_and_fits_80_and_120_cols(self):
        import argparse
        import os
        import tempfile
        from pathlib import Path
        from unittest.mock import patch
        from chorastra import cli, messages, provider_setup

        def build_parser_for(home_dir):
            cap = {}
            orig = argparse.ArgumentParser.parse_args

            def fake(self, *a, **k):
                cap["p"] = self
                raise SystemExit(0)

            argparse.ArgumentParser.parse_args = fake
            try:
                with patch.dict(os.environ, {"CHORASTRA_HOME": str(home_dir)}):
                    cli.main(["check"])
            except SystemExit:
                pass
            finally:
                argparse.ArgumentParser.parse_args = orig
            return cap["p"]

        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / "home"
            home.mkdir()
            for lang in ("en", "es"):
                provider_setup.configure_language(home, lang)
                parser = build_parser_for(home)
                sub_action = next(a for a in parser._actions if isinstance(a, argparse._SubParsersAction))
                registered = {a.dest for a in sub_action._choices_actions}
                grouped = {name for _, names in cli.HELP_GROUPS for name in names}
                self.assertEqual(registered - grouped, set(), "Every canonical subcommand must belong to a help group")
                labels = messages.catalog(lang)
                cmd_helps = {a.dest: a.help or "" for a in sub_action._choices_actions}
                advanced = {
                    "reconcile", "dismiss", "tools", "eval", "local",
                    "handoff", "delegate", "context", "account", "map", "commit-task",
                }
                for width in (80, 120):
                    for unicode_ok in (True, False):
                        th = term.Theme(color_mode="none", unicode_ok=unicode_ok, width=width, plain=True)
                        # Default --help: essential commands only (~16), no advanced commands, no Spanish aliases
                        out_short = cli.render_help(labels, cmd_helps, show_all=False, theme=th)
                        out_all = cli.render_help(labels, cmd_helps, show_all=True, theme=th)
                        for adv in advanced:
                            self.assertNotIn(f"\n  {adv} ", out_short)
                            self.assertIn(f"\n  {adv} ", out_all)
                        self.assertIn("--help all", out_short)
                        for out in (out_short, out_all):
                            self.assertNotIn("\x1b[", out)
                            self.assertNotIn("…", out, f"Help truncated useful text at width={width} lang={lang}")
                            for tag in ("D13", "D18", "D25", "D27", "D28", "Strata", "(0 tok)"):
                                self.assertNotIn(tag, out)
                            for es_alias in cli.SPANISH_COMMAND_ALIASES:
                                self.assertNotIn(f"\n  {es_alias} ", out)
                            if not unicode_ok:
                                out.encode("ascii" if lang == "en" else "cp1252")
                            for line in out.splitlines():
                                self.assertLessEqual(
                                    term.visible_len(line),
                                    width,
                                    f"Help overflow lang={lang} width={width} uni={unicode_ok}: {line!r}",
                                )
                        for group_key, _ in cli.HELP_GROUPS:
                            self.assertIn(labels[group_key], out_all)

    def test_all_renderers_fit_80_and_120_cols_without_clipping_useful_info(self):
        import tempfile
        import time
        from pathlib import Path
        from chorastra import agent, cli, consumo, memory, orquestar, permisos, report, workcopy
        from chorastra.policy import DEFAULT_CONFIG
        from chorastra.store import Store

        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "chorastra.db")
            now = time.time()
            in_2h = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now + 7200))
            store.observe_quota("codex", "available", "codex", window="Five Hour Limit Remaining", remaining=42.0, resets_at=in_2h)
            store.observe_quota("agy", "available", "agy", window="Weekly Limit Remaining", remaining=88.0, resets_at=in_2h)
            store.add_note("objective", "Deliver fast reliable local AI orchestration without wasting quota.")
            store.add_note("rule", "Never enable automatic commercial usage without explicit user approval.")
            store.add_note("next", "Add thorough 80 and 120 column CLI rendering tests.")
            store.add_note("decision", "Use Planetarium styling across every command.", ref="docs/FICHA_CLI.md")
            tid, aids = store.create_task(
                "council",
                "Compare two candidate designs for caching local repository maps without extra tokens",
                [{"provider": "codex", "model": "gpt-5.4-codex", "simulated": False, "prompt_chars": 400},
                 {"provider": "ollama", "model": "qwen3.5:9b", "simulated": False, "prompt_chars": 400}],
                meta={"project": "demo", "session": "arch"},
            )
            store.claim(aids[0])
            store.attempt_finish(
                aids[0],
                "succeeded",
                output="Design A keeps a hash index in SQLite.",
                usage={"input_total": 3200, "input_cached": 1800, "output": 140, "reasoning": 60},
                native_id="sess-001",
            )
            store.claim(aids[1])
            store.attempt_finish(
                aids[1],
                "succeeded",
                output="Design B stores parsed symbols per file.",
                usage={"input_total": 450, "output": 95},
            )
            task, attempts = store.task(tid)
            list_rows = store.query(
                "SELECT t.id, t.status, t.objective, group_concat(a.provider||':'||a.status, ' ') s "
                "FROM tasks t JOIN attempts a ON a.task_id=t.id GROUP BY t.id"
            )
            quota_rows = store.query(
                "SELECT provider, window, remaining, unit, resets_at, state, max(observed_at) o "
                "FROM quota_obs GROUP BY provider, window ORDER BY provider, window"
            )
            rep = report.build(store, 7)
            bundle = memory.brief(store, "chorastra", "caching")
            model_rows = [
                {
                    "provider": "codex", "model": "gpt-5.4-codex", "commercial": True, "auto": True,
                    "attempts": 5, "succeeded": 5, "n": 5, "fixed": 2600, "fixed_regime": "liviano",
                    "input_median": 3200, "output_median": 140, "input_sum": 16000, "output_sum": 700,
                    "reasoning_sum": 300, "seconds_median": 8, "modes": {"consulta": 3, "consilio": 2},
                },
                {
                    "provider": "ollama", "model": "qwen3.5:9b", "commercial": False, "auto": True,
                    "attempts": 2, "succeeded": 2, "n": 2, "fixed": 0, "fixed_regime": None,
                    "input_median": 450, "output_median": 95, "input_sum": 900, "output_sum": 190,
                    "reasoning_sum": 0, "seconds_median": 3, "modes": {"consilio": 2},
                },
            ]
            mode_rows = consumo.por_modo(store)
            plan_data = {
                "pasos": [
                    {"n": 1, "ejecutor": "ollama", "tarea": "Inspect existing cache module and list entry points", "valido": True, "motivo": ""},
                    {"n": 2, "ejecutor": "codex", "tarea": "Implement indexed cache and verify unit tests", "valido": True, "motivo": ""},
                ],
                "riesgos": "Ensure file mtimes stay consistent across Windows and POSIX.",
            }
            diff_files = [
                {
                    "path": "chorastra/cache.py", "status": "modified", "binary": False,
                    "plus": 2, "minus": 1,
                    "hunks": [{"id": 0, "header": "@@ -1,2 +1,3 @@", "lines": [(" ", "x = 1"), ("-", "y = 2"), ("+", "y = 3"), ("+", "z = 4")]}],
                }
            ]
            approval_rows = [{"ts": now, "task_id": tid, "accion": "aplicar", "via": "cli", "archivos": ["chorastra/cache.py"]}]

            for lang in ("en", "es"):
                cfg = {**DEFAULT_CONFIG, "language": lang}
                for width in (80, 120):
                    for unicode_ok in (True, False):
                        th = term.Theme(color_mode="none", unicode_ok=unicode_ok, width=width, plain=True)
                        outputs = {
                            "list": cli.render_list(list_rows, cfg, theme=th),
                            "show": cli.render_task(task, attempts, cfg, theme=th),
                            "quota": cli.render_quota(quota_rows, cfg, theme=th),
                            "consumo": consumo.render_consumo(model_rows, mode_rows, cfg, theme=th),
                            "report": report.render(rep, cfg, theme=th),
                            "memory": memory.render_brief(bundle, "chorastra", cfg, theme=th),
                            "orquestador": orquestar.render_orquestador("demo", {"cadena": ["claude", "codex", "ollama"], "ejecutores": ["agy", "ollama"]}, cfg, theme=th),
                            "plan": orquestar.render_plan(tid, "codex", plan_data, cfg, theme=th),
                            "permisos": agent.render_permisos("demo", {"modo": "edicion", "herramientas": None, "umbral_tokens": 50000}, cfg, theme=th),
                            "aprobaciones": permisos.render(approval_rows, cfg, theme=th),
                            "sessions": cli.render_sessions([{"project": "demo", "session": "arch", "n": 2, "title": "Caching design discussion"}], cfg, theme=th),
                            "cambios": workcopy.render(diff_files, cfg, theme=th),
                        }
                        for name, out in outputs.items():
                            self.assertNotIn("\x1b[", out, f"{name} leaked ANSI in plain mode")
                            for tag in ("D13", "D18", "D25", "D27", "D28", "Five Hour Limit Remaining", "Weekly Limit Remaining"):
                                self.assertNotIn(tag, out, f"{name} leaked internal tag {tag}")
                            if unicode_ok:
                                self.assertNotIn("…", out, f"{name} clipped text with ellipsis at width={width} lang={lang}:\n{out}")
                            else:
                                out.encode("ascii" if lang == "en" else "cp1252")
                            if name not in ("show", "cambios"):
                                for line in out.splitlines():
                                    self.assertLessEqual(
                                        term.visible_len(line),
                                        width,
                                        f"{name} overflow lang={lang} width={width} uni={unicode_ok}: {line!r}",
                                    )

    def test_cli_subcommands_plain_no_color_and_json_invariants(self):
        import contextlib
        import json
        import os
        import tempfile
        from pathlib import Path
        from unittest.mock import patch
        from chorastra import cli, provider_setup

        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / "home"
            home.mkdir()
            proj = Path(tmp) / "proj"
            proj.mkdir()
            for lang in ("en", "es"):
                provider_setup.configure_language(home, lang)
                with patch.dict(os.environ, {"CHORASTRA_HOME": str(home), "NO_COLOR": "1"}):
                    for argv in (
                        ["--plain", "list"],
                        ["--plain", "quota"],
                        ["--plain", "consumo"],
                        ["--plain", "report"],
                        ["--plain", "sessions"],
                        ["--plain", "account"],
                        ["--plain", "note", "list"],
                        ["--plain", "memory", "brief"],
                        ["--plain", "memory", "pending"],
                        ["--plain", "reconcile"],
                        ["--plain", "local-models"],
                        ["--plain", "herramientas"],
                        ["--plain", "orquestador"],
                        ["--plain", "permisos"],
                        ["--plain", "aprobaciones"],
                        ["--plain", "proyecto", "demo"],
                        ["--plain", "ficha", "demo"],
                        ["--plain", "buscar", "anything"],
                        ["--plain", "nuevo", str(proj)],
                    ):
                        buf = io.StringIO()
                        with contextlib.redirect_stdout(buf):
                            rc = cli.main(argv)
                        self.assertEqual(rc, 0, f"argv={argv} lang={lang}")
                        out = buf.getvalue()
                        self.assertNotIn("\x1b[", out, f"ANSI leaked for {argv}")
                        self.assertTrue(out.strip(), f"Empty output for {argv}")

                    # --json commands stay pure JSON with zero ANSI or symbols
                    for jargv in (
                        ["consumo", "--json"],
                        ["report", "--json"],
                        ["local-models", "--json"],
                        ["ficha", "demo", "--json"],
                        ["herramientas", "--auditar", "--json"],
                    ):
                        buf = io.StringIO()
                        with contextlib.redirect_stdout(buf):
                            rc = cli.main(jargv)
                        self.assertEqual(rc, 0, f"jargv={jargv}")
                        raw = buf.getvalue()
                        self.assertNotIn("\x1b[", raw)
                        json.loads(raw)

    def test_ask_live_progress_updates_tty_and_clears_on_finish(self):
        import tempfile
        import time
        from pathlib import Path
        from chorastra import cli

        tty = FakeStream(tty=True, encoding="utf-8")
        th = term.Theme(color_mode="24", unicode_ok=True, width=80, stream=tty)
        with tempfile.TemporaryDirectory() as tmp:
            def slow():
                time.sleep(0.35)
                return "done"
            res = cli._run_with_progress(slow, ["codex"], Path(tmp), ["A-1"], {"language": "en"}, enabled=True, stream=tty, theme=th)
        self.assertEqual(res, "done")
        out = tty.getvalue()
        self.assertIn("Codex", out)
        self.assertTrue(out.endswith("\r\x1b[2K"))

        pipe = FakeStream(tty=False, encoding="utf-8")
        tp = term.Theme(color_mode="none", unicode_ok=True, width=80, stream=pipe)
        with tempfile.TemporaryDirectory() as tmp:
            res = cli._run_with_progress(lambda: "ok", ["codex"], Path(tmp), ["A-1"], {"language": "en"}, enabled=True, stream=pipe, theme=tp)
        self.assertEqual(res, "ok")
        self.assertEqual(pipe.getvalue(), "")

    def test_all_spanish_aliases_work_and_stay_hidden_from_help(self):
        import argparse
        import contextlib
        import os
        import tempfile
        from pathlib import Path
        from unittest.mock import patch
        from chorastra import cli, provider_setup, ui_cmds

        cap = {}
        orig = argparse.ArgumentParser.parse_args

        def fake(self, *a, **k):
            cap["p"] = self
            raise SystemExit(0)

        argparse.ArgumentParser.parse_args = fake
        try:
            cli.main(["check"])
        except SystemExit:
            pass
        finally:
            argparse.ArgumentParser.parse_args = orig

        parser = cap["p"]
        sub_action = next(a for a in parser._actions if isinstance(a, argparse._SubParsersAction))

        # 1. Every Spanish command alias resolves to the exact same handler as its English command.
        sample_pairs = [
            (["console"], ["consola"]),
            (["agent", ".", "task", "--mode", "edit", "--project", "p", "--confirm-spend"],
             ["agente", ".", "task", "--modo", "edicion", "--proyecto", "p", "--confirmo-gasto"]),
            (["changes", "T-1"], ["cambios", "T-1"]),
            (["apply", "T-1", "--file", "a.py", "--hunk", "a.py:0", "--yes"],
             ["aplicar", "T-1", "--archivo", "a.py", "--bloque", "a.py:0", "--si"]),
            (["undo", "T-1", "--yes"], ["deshacer", "T-1", "--si"]),
            (["discard", "T-1", "--yes"], ["descartar", "T-1", "--si"]),
            (["commit-task", "T-1", "--message", "fix", "--yes"],
             ["commit-tarea", "T-1", "--mensaje", "fix", "--si"]),
            (["orchestrator", "p", "--chain", "claude,ollama", "--executors", "ollama"],
             ["orquestador", "p", "--cadena", "claude,ollama", "--ejecutores", "ollama"]),
            (["approve-plan", "T-1", "--confirm-spend"],
             ["aprobar-plan", "T-1", "--confirmo-gasto"]),
            (["permissions", "p", "--mode", "read", "--tools", "all", "--threshold", "none"],
             ["permisos", "p", "--modo", "lectura", "--herramientas", "todas", "--umbral", "sin"]),
            (["approvals", "--days", "14"], ["aprobaciones", "--dias", "14"]),
            (["project", "p", "--instructions", "f.md", "--add", "a.md", "--remove", "b.md", "--export-bundle", "o.zip", "--import-bundle", "i.zip", "--yes"],
             ["proyecto", "p", "--instrucciones", "f.md", "--agregar", "a.md", "--quitar", "b.md", "--exportar-paquete", "o.zip", "--importar-paquete", "i.zip", "--si"]),
            (["template", "list"], ["plantilla", "list"]),
            (["brief", "p", "update"], ["ficha", "p", "actualizar"]),
            (["brief", "p", "view"], ["ficha", "p", "ver"]),
            (["brief", "p", "history"], ["ficha", "p", "historial"]),
            (["brief", "p", "accept"], ["ficha", "p", "aceptar"]),
            (["brief", "p", "discard"], ["ficha", "p", "descartar"]),
            (["search", "hello"], ["buscar", "hello"]),
            (["usage", "--days", "3", "--by", "model"], ["consumo", "--dias", "3", "--por", "modelo"]),
            (["usage", "--by", "mode"], ["consumo", "--por", "modo"]),
            (["tools", "--audit", "--days", "5"], ["herramientas", "--auditar", "--dias", "5"]),
            (["init", ".", "--approve", "1,2", "--yes"], ["nuevo", ".", "--aprobar", "1,2", "--si"]),
            (["settings", "language", "en"], ["ajustes", "language", "en"]),
            (["setup", "--check", "--language", "en"], ["asistente", "--check", "--idioma", "en"]),
            # Shared/English commands with Spanish option/value aliases:
            (["ask", "hi", "--tool", "web", "--image", "a.png", "--history-budget", "economic", "--no-history", "--and", "q2", "--estimate"],
             ["ask", "hi", "--herramienta", "web", "--imagen", "a.png", "--presupuesto", "economico", "--sin-historial", "--y", "q2", "--estimar"]),
            (["list", "--pending", "--since", "2026-12-01"], ["list", "--pendientes", "--desde", "2026-12-01"]),
            (["report", "--days", "10", "--since", "2026-12-01"], ["report", "--dias", "10", "--desde", "2026-12-01"]),
            (["verdict", "T-1", "accepted", "--attempt", "A-1", "--by", "human"],
             ["verdict", "T-1", "aceptada", "--intento", "A-1", "--por", "humano"]),
            (["verdict", "T-1", "rejected"], ["verdict", "T-1", "rechazada"]),
            (["app", "--shortcut", "desk"], ["app", "--acceso-directo", "desk"]),
            (["plan", "goal", "--budget", "deep", "--chain", "ollama", "--executors", "ollama", "--step", "1", "--yes"],
             ["plan", "goal", "--presupuesto", "profundo", "--cadena", "ollama", "--ejecutores", "ollama", "--paso", "1", "--si"]),
            (["chat", "p", "s", "--title", "t", "--pin", "--export", "o.md", "--branch", "T-1", "--include"],
             ["chat", "p", "s", "--titulo", "t", "--fijar", "--exportar", "o.md", "--rama", "T-1", "--incluir"]),
            (["chat", "p", "s", "--unpin"], ["chat", "p", "s", "--desfijar"]),
            (["eval", "recall"], ["eval", "recuerda"]),
            (["gh", "--yes", "pr", "list"], ["gh", "--si", "pr", "list"]),
        ]
        covered_aliases = set()
        for en_argv, es_argv in sample_pairs:
            if es_argv[0] in cli.SPANISH_COMMAND_ALIASES:
                covered_aliases.add(es_argv[0])
            en_ns = vars(parser.parse_args(en_argv))
            es_ns = vars(parser.parse_args(es_argv))
            self.assertEqual(en_ns["fn"], es_ns["fn"], f"{en_argv} vs {es_argv}")
            en_cmp = {k: v for k, v in en_ns.items() if k != "cmd"}
            es_cmp = {k: v for k, v in es_ns.items() if k != "cmd"}
            # Normalization differences for 'all'/'todas' and 'none'/'sin' happen in _cmd_permisos
            if en_argv[0] != "permissions":
                self.assertEqual(en_cmp, es_cmp, f"Mismatch for {en_argv} vs {es_argv}")
        self.assertEqual(covered_aliases, set(cli.SPANISH_COMMAND_ALIASES), "Every Spanish command alias must be tested")

        # 2. Hidden Spanish option flags do not appear in subcommand --help output.
        hidden_flags = (
            "--si", "--confirmo-gasto", "--modo", "--desde", "--pendientes",
            "--sin-historial", "--estimar", "--herramienta", "--imagen",
            "--acceso-directo", "--dias", "--por", "--presupuesto", "--intento",
            "--archivo", "--bloque", "--mensaje", "--cadena", "--ejecutores",
            "--paso", "--instrucciones", "--agregar", "--quitar", "--titulo",
            "--fijar", "--desfijar", "--exportar", "--rama", "--incluir",
            "--aprobar", "--auditar", "--umbral",
        )
        import re as _re
        for name in {a.dest for a in sub_action._choices_actions}:
            sub_help = sub_action.choices[name].format_help()
            for flag in hidden_flags:
                self.assertIsNone(
                    _re.search(rf"{_re.escape(flag)}(?![A-Za-z0-9_-])", sub_help),
                    f"Hidden flag {flag} leaked in `{name} --help`",
                )

        # 3. `chorastra --help all` works via cli.main and web command palette exposes only English IDs.
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            for lang in ("en", "es"):
                provider_setup.configure_language(home, lang)
                with patch.dict(os.environ, {"CHORASTRA_HOME": str(home)}):
                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        with self.assertRaises(SystemExit) as cm:
                            cli.main(["--plain", "--help", "all"])
                    self.assertEqual(cm.exception.code, 0)
                    out = buf.getvalue()
                    self.assertIn("reconcile", out)
                    self.assertIn("commit-task", out)
                    for es_alias in cli.SPANISH_COMMAND_ALIASES:
                        self.assertNotIn(f"\n  {es_alias} ", out)
                cat_ids = {c["id"] for c in ui_cmds.catalog(["ollama"], lang=lang)["commands"]}
                self.assertEqual(cat_ids & set(cli.SPANISH_COMMAND_ALIASES), set())


class HiddenCommandAliases(unittest.TestCase):
    def test_usage_and_errors_list_only_canonical_commands(self):
        from chorastra.cli_help import SPANISH_COMMAND_ALIASES, build_parser
        from chorastra.messages import catalog

        parser = build_parser(catalog("en"))
        for alias, name in SPANISH_COMMAND_ALIASES.items():
            with self.subTest(alias=alias):
                self.assertNotIn(alias, parser.format_usage())
                output = io.StringIO()
                with contextlib.redirect_stdout(output), self.assertRaises(SystemExit) as error:
                    parser.parse_args([alias, "--help"])
                self.assertEqual(error.exception.code, 0)
                self.assertIn(f"chorastra {name}", output.getvalue())
        errors = io.StringIO()
        with contextlib.redirect_stderr(errors), self.assertRaises(SystemExit) as error:
            parser.parse_args(["unknown-command"])
        self.assertEqual(error.exception.code, 2)
        for alias in SPANISH_COMMAND_ALIASES:
            self.assertNotIn(f"'{alias}'", errors.getvalue())

    def test_complete_help_aligns_wrapped_commands_without_a_marker(self):
        from chorastra.cli_help import build_parser
        from chorastra.messages import catalog

        for language in ("en", "es"):
            help_lines = build_parser(catalog(language)).format_help(show_all=True).splitlines()
            columns = {}
            for command in ("setup", "statusline", "local-models"):
                line = next((item for item in help_lines if item.startswith(f"  {command} ")), None)
                self.assertIsNotNone(line, command)
                columns[command] = len(line) - len(line[len(command) + 2:].lstrip())
            self.assertEqual(len(set(columns.values())), 1, columns)

    def test_spanish_aliases_dispatch_to_the_canonical_handler(self):
        from chorastra.cli_help import SPANISH_COMMAND_ALIASES, build_parser
        from chorastra.messages import catalog

        parser = build_parser(catalog("en"))
        samples = {
            "agent": ["sample-folder", "Sample task"],
            "approve-plan": ["T-sample"],
            "apply": ["T-sample"],
            "changes": ["T-sample"],
            "commit-task": ["T-sample"],
            "discard": ["T-sample"],
            "init": ["sample-folder"],
            "project": ["demo"],
            "template": ["list"],
            "brief": ["demo"],
            "search": ["sample"],
        }
        help_text = parser.format_help(show_all=True)
        for alias, primary in SPANISH_COMMAND_ALIASES.items():
            with self.subTest(alias=alias):
                self.assertNotRegex(help_text, fr"(?m)^  {alias}\s")
                tail = samples.get(primary, [])
                self.assertEqual(vars(parser.parse_args([alias, *tail])), vars(parser.parse_args([primary, *tail])))

    def test_missing_prompt_uses_the_selected_language(self):
        from chorastra.cli_help import build_parser
        from chorastra.messages import catalog

        for language in ("en", "es"):
            labels = catalog(language)
            errors = io.StringIO()
            with contextlib.redirect_stderr(errors), self.assertRaises(SystemExit) as error:
                build_parser(labels).parse_args(["ask"])
            self.assertEqual(error.exception.code, 2)
            self.assertIn(labels["cli_ask_missing_prompt"], errors.getvalue().replace("\n", " "))


class TestFunctionalCliPolish(unittest.TestCase):
    def test_every_subcommand_help_has_complete_descriptions_and_fits_80_and_120_cols(self):
        import argparse
        from chorastra.cli_help import build_parser, install_argparse_translator, render_subcommand_help
        from chorastra.messages import catalog

        def collect_subparsers(root_parser):
            found = []
            for act in root_parser._actions:
                if isinstance(act, argparse._SubParsersAction):
                    for name, subp in act.choices.items():
                        found.append((name, subp))
                        found.extend(collect_subparsers(subp))
            return found

        try:
            for lang in ("en", "es"):
                install_argparse_translator(lang)
                labels = catalog(lang)
                parser = build_parser(labels)
                subparsers = collect_subparsers(parser)
                self.assertGreaterEqual(len(subparsers), 35)
                for name, subp in subparsers:
                    # Every visible argument (positional or optional) must have a non-empty help description.
                    for act in subp._actions:
                        if act.help == argparse.SUPPRESS or isinstance(act, argparse._SubParsersAction):
                            continue
                        self.assertTrue(
                            bool((act.help or "").strip()),
                            f"Missing help description on `{subp.prog}` argument `{act.dest}` ({lang})",
                        )
                    for width in (80, 120):
                        for unicode_ok in (True, False):
                            th = term.Theme(color_mode="none", unicode_ok=unicode_ok, width=width, plain=True)
                            rendered = render_subcommand_help(subp, labels, theme=th)
                            self.assertIn("Chorastra", rendered)
                            self.assertIn(subp.prog, rendered)
                            self.assertNotIn("\x1b[", rendered)
                            if not unicode_ok:
                                rendered.encode("ascii" if lang == "en" else "cp1252")
                            for line in rendered.splitlines():
                                self.assertLessEqual(
                                    term.visible_len(line),
                                    width,
                                    f"`{subp.prog} --help` overflow ({lang}, w={width}, uni={unicode_ok}): {line!r}",
                                )
        finally:
            install_argparse_translator("en")

    def test_bare_cli_shows_overview_and_polished_commands_localize_cleanly(self):
        import json
        import os
        import subprocess
        import tempfile
        from pathlib import Path
        from unittest.mock import patch
        from chorastra import cli, ficha, provider_setup, workcopy
        from chorastra.store import Store

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            home = root / "home"
            repo = root / "repo"
            home.mkdir()
            repo.mkdir()
            (repo / "app.py").write_text("def greet():\n    return 'old'\n", encoding="utf-8")
            for git_args in (
                ["init", "-q"],
                ["add", "-A"],
                ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "init"],
            ):
                subprocess.run(["git", "-C", str(repo), *git_args], check=True, stdin=subprocess.DEVNULL)

            provider_setup.configure_language(home, "es")
            with patch.dict(os.environ, {"CHORASTRA_HOME": str(home), "NO_COLOR": "1"}):
                # 1. Bare `chorastra` prints overview and exits 0.
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    rc = cli.main(["--plain"])
                self.assertEqual(rc, 0)
                self.assertIn("Chorastra", out.getvalue())
                self.assertIn("check", out.getvalue())

                # 2. Templates render with Planetarium header and summary.
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    self.assertEqual(cli.main(["--plain", "template", "add", "Rev", "Revisa {{archivo}}"]), 0)
                    self.assertEqual(cli.main(["--plain", "template", "list"]), 0)
                tpl_text = out.getvalue()
                self.assertIn("plantillas", tpl_text)
                self.assertIn("Rev  (archivo)", tpl_text)

                # 3. Project brief renders sections cleanly without raw `##` walls and localizes states.
                ficha.guardar(home, "demo", "## Objetivo\n- Mantener cero dependencias.\n\n## Hecho\n- CLI pulida.\n")
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    self.assertEqual(cli.main(["--plain", "brief", "demo"]), 0)
                    self.assertEqual(cli.main(["--plain", "brief", "demo", "update"]), 0)
                brief_es = out.getvalue()
                self.assertIn("Objetivo", brief_es)
                self.assertIn("Mantener cero dependencias.", brief_es)
                self.assertNotIn("## Decisiones", brief_es)
                self.assertIn("sin novedades", brief_es)
                self.assertNotIn("sin_eventos", brief_es)

                # 4. Localized diff status and line-numbered gutter in workcopy.render.
                diff_sample = [{
                    "path": "app.py",
                    "status": "added",
                    "binary": False,
                    "plus": 2,
                    "minus": 0,
                    "hunks": [{"id": 0, "header": "@@ -0,0 +1,2 @@", "lines": [("+", "x = 1"), ("+", "y = 2")]}],
                }]
                diff_es = workcopy.render(diff_sample, {"language": "es"},
                                          theme=term.Theme(color_mode="none", unicode_ok=True, width=80, plain=True))
                self.assertIn("app.py (añadido)", diff_es)
                self.assertIn("│ +x = 1", diff_es)

                # 5. `show` and `list` localize status labels in Spanish and never show `caché None`.
                st = Store(home / "chorastra.db")
                tid, (aid,) = st.create_task(
                    "ask", "Explica ramas",
                    [{"provider": "fake", "model": "demo", "simulated": True, "prompt_chars": 10}],
                )
                st.claim(aid)
                st.attempt_finish(aid, "succeeded", output="## Resumen\n- Usa `git worktree`.",
                                  usage={"input_total": 120, "input_cached": None, "output": 35})
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    self.assertEqual(cli.main(["--plain", "show", tid]), 0)
                    self.assertEqual(cli.main(["--plain", "list"]), 0)
                shown_es = out.getvalue()
                self.assertIn("completada", shown_es)
                self.assertIn("completado", shown_es)
                self.assertNotIn("None", shown_es)
                self.assertIn("Usa `git worktree`.", shown_es)

            # Switch to English and verify English brief localization too.
            provider_setup.configure_language(home, "en")
            with patch.dict(os.environ, {"CHORASTRA_HOME": str(home), "NO_COLOR": "1"}):
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    self.assertEqual(cli.main(["--plain", "brief", "demo"]), 0)
                    self.assertEqual(cli.main(["--plain", "brief", "demo", "update"]), 0)
                brief_en = out.getvalue()
                self.assertRegex(brief_en, r"demo [·|] view")
                self.assertIn("Goal", brief_en)
                self.assertIn("Done", brief_en)
                self.assertIn("up to date", brief_en)


class TestInteractiveConsole(unittest.TestCase):
    def test_banner_help_and_prompt_fit_80_and_120_cols_en_es_ascii_and_color(self):
        import tempfile
        from pathlib import Path
        from unittest.mock import patch
        from chorastra import console
        from chorastra.policy import DEFAULT_CONFIG
        from chorastra.store import Store

        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "chorastra.db")
            store.observe_quota("codex", "available", "codex", window="Five Hour Limit Remaining", unit="%", remaining=42.0)
            state = console.ConsoleState(project="demo", session="main", mode="chat", providers=["ollama"])
            for lang in ("en", "es"):
                cfg = {
                    **DEFAULT_CONFIG,
                    "language": lang,
                    "allow_commercial": True,
                    "local_models": [{
                        "name": "ollama",
                        "url": "http://127.0.0.1:11434",
                        "model": "qwen3.5:9b",
                        "style": "ollama",
                        "vision": False,
                    }],
                }
                for width in (60, 80, 120):
                    for color_mode in ("24", "none"):
                        for unicode_ok in (True, False):
                            th = term.Theme(color_mode=color_mode, unicode_ok=unicode_ok, width=width, plain=(color_mode == "none"))
                            with patch("chorastra.adapters.Codex.available", return_value=True):
                                banner = console.render_banner(state, cfg, store, theme=th)
                            help_box = console.render_help_box(cfg, theme=th)
                            prompt = console.format_prompt(state, cfg, theme=th)
                            for label, rendered in (("banner", banner), ("help", help_box), ("prompt", prompt)):
                                if color_mode == "none":
                                    self.assertNotIn("\x1b[", rendered)
                                if not unicode_ok:
                                    term.strip_ansi(rendered).encode("ascii" if lang == "en" else "cp1252")
                                for line in rendered.splitlines():
                                    self.assertLessEqual(
                                        term.visible_len(line),
                                        width,
                                        f"{label} overflow ({lang}, w={width}, uni={unicode_ok}): {line!r}",
                                    )
                            self.assertIn("Chorastra", term.strip_ansi(banner))
                            self.assertIn("42%", term.strip_ansi(banner))
                            self.assertIn("ollama", term.strip_ansi(banner))
                            self.assertIn("/help", term.strip_ansi(banner))
                            self.assertIn("/mode", term.strip_ansi(help_box))
                            self.assertIn("/exit", term.strip_ansi(help_box))
                            self.assertIn("demo/main", term.strip_ansi(prompt))

    def test_console_streamer_hides_only_uppercase_memoria_paren_lines_live(self):
        from chorastra import console
        buf = io.StringIO()
        th = term.Theme(color_mode="none", unicode_ok=True, width=80, plain=True)
        st = console.ConsoleStreamer(buf, th, indent="  ")
        chunks = [
            "Hel", "lo!\n",
            "Mem", "oria RAM: 16 GB\n",
            "MEM", "ORIA(next): secret note\n",
            "- MEMORIA(decision) malformed\n",
            "```\n",
            "MEMORIA(next): keep in fence\n",
            "```\n",
            "Done",
        ]
        for ch in chunks:
            st.write(ch)
        st.finish()
        out = buf.getvalue()
        self.assertIn("Hello!", out)
        self.assertIn("Memoria RAM: 16 GB", out)
        self.assertIn("MEMORIA(next): keep in fence", out)
        self.assertIn("Done", out)
        self.assertNotIn("secret note", out)
        self.assertNotIn("malformed", out)

    def test_console_slash_commands_mode_switching_chat_and_confirm_gates(self):
        import os
        import subprocess
        import tempfile
        from pathlib import Path
        from unittest.mock import patch
        from chorastra import cli, console, provider_setup, workcopy
        from chorastra.store import Store

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            home = root / "home"
            repo = root / "repo"
            home.mkdir()
            repo.mkdir()
            (repo / "app.py").write_text("print('hi')\n", encoding="utf-8")
            for g in (["init", "-q"], ["add", "-A"], ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "init"]):
                subprocess.run(["git", "-C", str(repo), *g], check=True, stdin=subprocess.DEVNULL)

            provider_setup.configure_language(home, "es")
            inputs = iter([
                "/help",
                "/mode agent",
                "/mode chat",
                "/p fake",
                "/project demo",
                "/new s1",
                f"/folder {repo}",
                "Hola consola",
                "/list 5",
                "/lang en",
                "/exit",
            ])
            out = io.StringIO()
            err = io.StringIO()
            with patch.dict(os.environ, {"CHORASTRA_HOME": str(home), "NO_COLOR": "1"}):
                with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                    rc = console.run_console(input_fn=lambda _p="": next(inputs))
            self.assertEqual(rc, 0, err.getvalue())
            txt = out.getvalue()
            self.assertIn("Chorastra", txt)
            self.assertIn("Comandos de la consola", txt)
            self.assertIn("demo/s1", txt)
            self.assertIn("eco:Hola consola", txt)
            self.assertIn("Language switched to en.", txt)

            # Verify /apply never writes without explicit confirmation.
            st = Store(home / "chorastra.db")
            info = workcopy.prepare(repo, home, "T-apply-gate")
            (Path(info["work"]) / "app.py").write_text("print('changed')\n", encoding="utf-8")
            tid = "T-apply-gate"
            with st.tx() as conn:
                conn.execute(
                    "INSERT INTO tasks (id, kind, objective, status, created_at, updated_at, meta) VALUES (?,?,?,?,?,?,?)",
                    (tid, "agent", "test", "completed", 1.0, 1.0, __import__("json").dumps({"workcopy": info, "project": "demo"})),
                )
            from chorastra.cli_help import build_parser
            from chorastra.messages import catalog
            parser = build_parser(catalog("en"))
            th = term.Theme(color_mode="none", unicode_ok=True, width=80, plain=True)
            state = console.ConsoleState(project="demo", last_agent_task=tid)
            out_apply = io.StringIO()
            with patch.dict(os.environ, {"CHORASTRA_HOME": str(home), "NO_COLOR": "1"}):
                with contextlib.redirect_stdout(out_apply):
                    console.handle_slash("/apply", state, parser, home, st, {"language": "en"}, th, input_fn=lambda _p="": "n")
            self.assertEqual((repo / "app.py").read_text(encoding="utf-8"), "print('hi')\n")
            self.assertIn("Aborted", out_apply.getvalue())

            # Bare `chorastra` opens console automatically only in interactive TTY, never when piped or --plain.
            with patch.dict(os.environ, {"CHORASTRA_HOME": str(home), "NO_COLOR": "1"}):
                piped_out = io.StringIO()
                with contextlib.redirect_stdout(piped_out), \
                        patch("sys.stdin.isatty", return_value=True), \
                        patch("sys.stdout.isatty", return_value=True), \
                        patch("chorastra.console.cmd_console", return_value=0) as mock_console:
                    self.assertEqual(cli.main([]), 0)
                    mock_console.assert_called_once()
                with contextlib.redirect_stdout(piped_out), \
                        patch("sys.stdin.isatty", return_value=True), \
                        patch("sys.stdout.isatty", return_value=True), \
                        patch("chorastra.console.cmd_console", return_value=0) as mock_console:
                    self.assertEqual(cli.main(["--plain"]), 0)
                    mock_console.assert_not_called()

    def test_console_streaming_handles_live_attempt_and_ctrl_c_cancel(self):
        import tempfile
        from pathlib import Path
        from chorastra import adapters as ad, console
        from chorastra.policy import DEFAULT_CONFIG
        from chorastra.store import Store

        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            st = Store(home / "chorastra.db")
            tid, (aid,) = st.create_task(
                "ask", "hello",
                [{"provider": "fake", "model": None, "simulated": True, "prompt_chars": 5}],
            )
            stream_out = io.StringIO()
            th = term.Theme(color_mode="none", unicode_ok=True, width=80, plain=True)
            task, attempts = console._stream_single_attempt(
                st, tid, aid, ad.Fake("fake", "ok"), None, "hello", home,
                {**DEFAULT_CONFIG, "language": "en"}, type("A", (), {"timeout": 10, "effort": None})(),
                stream=stream_out, theme=th,
            )
            self.assertEqual(task["status"], "completed")
            self.assertEqual(attempts[0]["status"], "succeeded")
            self.assertIn("eco:hello", stream_out.getvalue())
            self.assertIn("succeeded", stream_out.getvalue())

    def test_console_has_no_uncatalogued_prose_and_cli_import_stays_lazy(self):
        import ast
        import re
        from pathlib import Path
        from chorastra import console

        src = Path(console.__file__).read_text(encoding="utf-8")
        self.assertIsNone(re.search(r"\\x1b\[|\\033\[|\\u001b\[", src))
        tree = ast.parse(src)
        spanish_chars = re.compile(r"[áéíóúüñÁÉÍÓÚÜÑ¿¡«»]")
        prose = re.compile(r"[A-Za-zÀ-ÿ]{2,}\s+[A-Za-zÀ-ÿ]{2,}")
        findings = []
        for node in ast.walk(tree):
            if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id == "print":
                for arg in node.args:
                    for sub in ast.walk(arg):
                        if isinstance(sub, ast.Constant) and isinstance(sub.value, str):
                            val = sub.value.strip()
                            if val and (spanish_chars.search(val) or prose.search(val)):
                                findings.append((node.lineno, val))
        self.assertEqual(findings, [])
