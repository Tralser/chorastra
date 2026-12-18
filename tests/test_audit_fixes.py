"""Regression tests for critical robustness, performance, UI, and accessibility audit fixes."""
from __future__ import annotations

import contextlib
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from synodia import cli, provider_setup, ui
from synodia.policy import DEFAULT_CONFIG, PolicyError
from synodia.store import Store

ROOT = Path(__file__).resolve().parent.parent


def _contrast_ratio(hex_a: str, hex_b: str) -> float:
    def lum(h: str) -> float:
        h = h.lstrip("#")
        r, g, b = (int(h[i:i + 2], 16) / 255.0 for i in (0, 2, 4))
        lin = [c / 12.92 if c <= 0.03928 else ((c + 0.055) / 1.055) ** 2.4 for c in (r, g, b)]
        return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]

    la, lb = lum(hex_a), lum(hex_b)
    hi, lo = max(la, lb), min(la, lb)
    return (hi + 0.05) / (lo + 0.05)


def _run_cli(home: Path, argv: list[str], *, stdin_text: str | None = None) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with (
        patch.dict(os.environ, {"SYNODIA_HOME": str(home), "NO_COLOR": "1"}),
        contextlib.redirect_stdout(out),
        contextlib.redirect_stderr(err),
    ):
        if stdin_text is not None:
            with patch.object(sys, "stdin", io.StringIO(stdin_text)):
                rc = cli.main(["--plain", *argv])
        else:
            rc = cli.main(["--plain", *argv])
    return rc, out.getvalue(), err.getvalue()


class TestRobustnessFixes(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        provider_setup.configure_language(self.home, "en")

    def tearDown(self):
        self.tmp.cleanup()

    def test_corrupt_sqlite_db_raises_controlled_policy_error(self):
        db = self.home / "synodia.db"
        db.write_text("not a sqlite database at all", encoding="utf-8")
        with self.assertRaises(PolicyError) as ctx:
            Store(db)
        self.assertIn("synodia.db", str(ctx.exception))

        rc, _, err = _run_cli(self.home, ["list"])
        self.assertEqual(rc, 2)
        self.assertIn("synodia.db", err)
        self.assertNotIn("Traceback", err)

    def test_missing_commercial_client_rejected_before_task_creation(self):
        provider_setup.configure_paid(self.home, True)
        with (
            patch("synodia.adapters.Codex.available", return_value=False),
            patch("synodia.adapters.Claude.available", return_value=False),
        ):
            for prov in ("codex", "claude"):
                rc, _, err = _run_cli(self.home, ["ask", "hello", "-p", prov, "--data", "synthetic"])
                self.assertEqual(rc, 2)
                self.assertNotIn("Traceback", err)
                self.assertIn("http", err)
        # Zero failed tasks should have been recorded
        st = Store(self.home / "synodia.db")
        self.assertEqual(st.query("SELECT count(*) n FROM tasks")[0]["n"], 0)

    def test_empty_prompt_rejected_and_stdin_dash_supported(self):
        for empty in ("", "   \n\t  "):
            rc, _, err = _run_cli(self.home, ["ask", empty, "-p", "fake"])
            self.assertEqual(rc, 2)
            self.assertIn("empty", " ".join(err.split()).lower())

        rc, out, err = _run_cli(self.home, ["ask", "-", "-p", "fake"], stdin_text="Hello from stdin")
        self.assertEqual(rc, 0, err)
        self.assertIn("Hello from stdin", out)

    def test_ui_ask_argv_separates_empty_and_too_long_prompt_errors(self):
        with self.assertRaises(ValueError) as e_empty:
            ui.ask_argv({"prompt": "   ", "providers": ["ollama"]}, self.home)
        self.assertIn("Write a message", str(e_empty.exception))

        with self.assertRaises(ValueError) as e_long:
            ui.ask_argv({"prompt": "x" * 20001, "providers": ["ollama"]}, self.home)
        self.assertIn("20,000", str(e_long.exception))

    def test_render_task_includes_actionable_hints_for_failures(self):
        cfg = {**DEFAULT_CONFIG, "language": "en"}
        cases = [
            ("claude", "auth", '{"is_error": true, "result": "Not logged in"}', "claude auth login"),
            ("codex", "rate_limited", "HTTP 429: limit reached", "synodia reassign"),
            ("ollama", "unavailable", "WinError 10061 refused", "local-models"),
            ("codex", "provider_error", "Network error: getaddrinfo ENOTFOUND api.openai.com", "internet"),
        ]
        for prov, err_cls, err_msg, expected in cases:
            task = {"id": "T-1", "status": "failed", "objective": "test"}
            att = [{
                "provider": prov, "status": "failed", "simulated": 0, "duration_s": 0.1,
                "model": None, "native_id": None, "usage": "{}", "output": "",
                "error_class": err_cls, "error": err_msg,
            }]
            rendered = " ".join(cli.render_task(task, att, cfg).split())
            self.assertIn(expected, rendered)


class TestStartupPerformanceFixes(unittest.TestCase):
    def _check_not_imported(self, snippet: str, forbidden: list[str]):
        code = (
            snippet
            + f"\nimport sys, json; print(json.dumps([m for m in {forbidden!r} if m in sys.modules]))"
        )
        proc = subprocess.run(
            [sys.executable, "-B", "-c", code],
            cwd=ROOT,
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=15,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        loaded = json.loads(proc.stdout.strip().splitlines()[-1])
        self.assertEqual(loaded, [], f"Eagerly imported forbidden modules: {loaded}")

    def test_app_import_does_not_eagerly_import_ui(self):
        self._check_not_imported("import synodia.app", ["synodia.ui", "http.server", "synodia.ui_agent"])

    def test_router_import_does_not_eagerly_import_urllib(self):
        self._check_not_imported("import synodia.router", ["urllib.request"])

    def test_cli_help_does_not_eagerly_import_heavy_runtime_modules(self):
        self._check_not_imported(
            "import synodia.cli",
            ["synodia.consumo", "statistics", "synodia.handoff", "synodia.runner", "synodia.store"],
        )


class TestUiAndAccessibilityFixes(unittest.TestCase):
    def test_wcag_aa_contrast_ratios_for_faint_and_classic_idle(self):
        v2_html = (ROOT / "synodia" / "ui_v2.html").read_text(encoding="utf-8")
        m = re.search(r"--faint:\s*(#[0-9a-fA-F]{6})", v2_html)
        self.assertIsNotNone(m)
        faint = m.group(1)
        for bg in ("#080c17", "#0c1324", "#101a30", "#15203a"):
            ratio = _contrast_ratio(faint, bg)
            self.assertGreaterEqual(ratio, 4.5, f"--faint {faint} vs {bg} contrast {ratio:.2f} < 4.5")

        classic_html = (ROOT / "synodia" / "ui_page.html").read_text(encoding="utf-8")
        m2 = re.search(r"--idle:\s*(#[0-9a-fA-F]{6})", classic_html)
        self.assertIsNotNone(m2)
        idle = m2.group(1)
        for bg in ("#0e1621", "#121c28", "#172332"):
            ratio = _contrast_ratio(idle, bg)
            self.assertGreaterEqual(ratio, 4.5, f"--idle {idle} vs {bg} contrast {ratio:.2f} < 4.5")

    def test_accessibility_and_ui_guards_in_markup_and_js(self):
        v2_html = (ROOT / "synodia" / "ui_v2.html").read_text(encoding="utf-8")
        v2_js = (ROOT / "synodia" / "ui_v2.js").read_text(encoding="utf-8")

        # High #2: Escape closes #ctx and role="menuitem" + arrow nav exist
        self.assertIn('["menu", "fmenu", "moreMenu", "ctx"]', v2_js)
        self.assertIn('setAttribute("role", "menuitem")', v2_js)
        self.assertIn("function menuKeyNav(", v2_js)

        # High #3: #sky uses role="group" (not role="img") and planets have aria-label
        self.assertIn('id="sky"', v2_html)
        self.assertNotIn('id="sky" viewBox="0 0 760 230" preserveAspectRatio="xMidYMid meet" role="img"', v2_html)
        self.assertIn('role="group"', v2_html)
        self.assertIn('pg.setAttribute("aria-label", pLabel)', v2_js)

        # High #4: #keys and #gate have aria-modal="true", close button, and Tab trap
        self.assertIn('id="keys" hidden role="dialog" aria-modal="true"', v2_html)
        self.assertIn('id="gate" hidden role="alertdialog" aria-modal="true"', v2_html)
        self.assertIn('id="keysClose"', v2_html)
        self.assertIn("function trapFocus(", v2_js)

        # High #5: visible focus rings on .find, .clist li, .orrery, and 2px global outline
        self.assertIn(".find:focus-within", v2_html)
        self.assertIn(".clist li:focus-visible", v2_html)
        self.assertIn(".orrery .planet:focus-visible", v2_html)
        self.assertIn(":focus-visible { outline: 2px solid var(--amber);", v2_html)

        # Medium #6, #7, #8, #9, #11
        self.assertIn('class="skip" href="#main"', v2_html)
        self.assertIn('aria-controls="pbody"', v2_html)
        self.assertIn('id="log" role="log" aria-live="polite"', v2_html)
        self.assertIn('id="fold" aria-pressed="false" aria-label=', v2_html)
        self.assertIn('id="palBtn" aria-label=', v2_html)
        self.assertIn('id="dials" aria-label=', v2_html)

        # UI bug: ctxMenu guards empty items, .set > .seg wraps, choose_model used in fillModels
        self.assertIn("if (again || !items || !items.length) return;", v2_js)
        self.assertIn(".set > .seg { justify-self: start; flex-wrap: wrap;", v2_html)
        self.assertIn('uiText("choose_model")', v2_js)


if __name__ == "__main__":
    unittest.main()
