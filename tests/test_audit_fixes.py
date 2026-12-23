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

from chorastra import cli, provider_setup, ui
from chorastra.policy import DEFAULT_CONFIG, PolicyError
from chorastra.store import Store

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
        patch.dict(os.environ, {"CHORASTRA_HOME": str(home), "NO_COLOR": "1"}),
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
        db = self.home / "chorastra.db"
        db.write_text("not a sqlite database at all", encoding="utf-8")
        with self.assertRaises(PolicyError) as ctx:
            Store(db)
        self.assertIn("chorastra.db", str(ctx.exception))

        rc, _, err = _run_cli(self.home, ["list"])
        self.assertEqual(rc, 2)
        self.assertIn("chorastra.db", err)
        self.assertNotIn("Traceback", err)

    def test_missing_commercial_client_rejected_before_task_creation(self):
        provider_setup.configure_paid(self.home, True)
        with (
            patch("chorastra.adapters.Codex.available", return_value=False),
            patch("chorastra.adapters.Claude.available", return_value=False),
        ):
            for prov in ("codex", "claude"):
                rc, _, err = _run_cli(self.home, ["ask", "hello", "-p", prov, "--data", "synthetic"])
                self.assertEqual(rc, 2)
                self.assertNotIn("Traceback", err)
                self.assertIn("http", err)
        # Zero failed tasks should have been recorded
        st = Store(self.home / "chorastra.db")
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
            ("codex", "rate_limited", "HTTP 429: limit reached", "chorastra reassign"),
            ("ollama", "unavailable", "WinError 10061 refused", "ollama serve"),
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
            self.assertNotIn(err_msg, rendered)

    def test_native_client_not_on_path_includes_official_installation(self):
        from chorastra import adapters

        with patch.object(adapters, "find_exe", return_value=None), self.assertRaises(ValueError) as error:
            adapters.native_exe("codex")
        self.assertIn("PATH", str(error.exception))
        self.assertIn(provider_setup.CLIENTS["codex"][2], str(error.exception))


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
        self._check_not_imported("import chorastra.app", ["chorastra.ui", "http.server", "chorastra.ui_agent"])

    def test_router_import_does_not_eagerly_import_urllib(self):
        self._check_not_imported("import chorastra.router", ["urllib.request"])

    def test_cli_help_does_not_eagerly_import_heavy_runtime_modules(self):
        self._check_not_imported(
            "import chorastra.cli",
            ["chorastra.usage", "statistics", "chorastra.handoff", "chorastra.runner", "chorastra.store"],
        )


class TestUiAndAccessibilityFixes(unittest.TestCase):
    def test_compact_settings_and_composer_keep_readable_labels(self):
        source = ROOT / "chorastra"
        shell = (source / "ui_v2.html").read_text(encoding="utf-8")
        settings = (source / "ui_settings.js").read_text(encoding="utf-8")
        self.assertIn("@container center (max-width:", shell)
        self.assertIn('class="mode-pick"', shell)
        self.assertIn('class="bar-tools"', shell)
        self.assertNotIn(".bar .sel > .k { display: none;", shell)
        self.assertIn('el("details", "test-editor")', settings)
        self.assertIn('uiText("project_test_outcome"', settings)

    def test_panel_headings_and_palette_focus(self):
        source = ROOT / "chorastra"
        shell = (source / "ui_v2.html").read_text(encoding="utf-8")
        panels = (source / "ui_panels.js").read_text(encoding="utf-8")
        palette = (source / "ui_palette.js").read_text(encoding="utf-8")
        self.assertIn('<h2>{{shortcuts}}</h2>', shell)
        for key in ("context", "threads", "no_plan", "proposed_changes", "quotas"):
            self.assertIn(f'el("h2", null, uiText("{key}"))', panels)
        self.assertRegex(palette, r"#chorastra-palette :focus-visible \{\s*outline: 2px ")
        self.assertIn("option.textContent = command.title", palette)
        self.assertNotIn('"pal-id"', palette)

    def test_wcag_aa_contrast_in_every_sky_and_classic_idle(self):
        v2_html = (ROOT / "chorastra" / "ui_v2.html").read_text(encoding="utf-8")
        for sky in ("cyanotype", "daylight", "brass"):
            block = re.search(rf'\[data-sky="{sky}"\] \{{(.*?)\n  \}}', v2_html, re.S)
            self.assertIsNotNone(block, sky)
            colors = dict(re.findall(r"(--[a-z0-9-]+):\s*(#[0-9a-f]{6})\b", block.group(1)))
            texts = ("--ink", "--muted", "--faint", "--star", "--live", "--ok", "--bad", *(f"--v{n}" for n in range(1, 8)))
            for text in texts:
                for bg in ("--ground", "--side", "--surface", "--menu"):
                    ratio = _contrast_ratio(colors[text], colors[bg])
                    self.assertGreaterEqual(ratio, 4.5, f"{sky}: {text} on {bg} is {ratio:.2f}")
            for on in ("--accent", "--accent-2"):
                self.assertGreaterEqual(_contrast_ratio(colors["--on-accent"], colors[on]), 4.5, f"{sky}: {on}")

        classic_html = (ROOT / "chorastra" / "ui_page.html").read_text(encoding="utf-8")
        m2 = re.search(r"--idle:\s*(#[0-9a-fA-F]{6})", classic_html)
        self.assertIsNotNone(m2)
        idle = m2.group(1)
        for bg in ("#0e1621", "#121c28", "#172332"):
            ratio = _contrast_ratio(idle, bg)
            self.assertGreaterEqual(ratio, 4.5, f"--idle {idle} vs {bg} contrast {ratio:.2f} < 4.5")

    def test_accessibility_and_ui_guards_in_markup_and_js(self):
        from html.parser import HTMLParser
        import shutil
        from ui_js_harness import node_available, run_ui_v2_probe

        v2_html = (ROOT / "chorastra" / "ui_v2.html").read_text(encoding="utf-8")

        class MarkupInspector(HTMLParser):
            def __init__(self):
                super().__init__()
                self.by_id = {}
                self.skip_hrefs = []
                self.aria_controls = set()

            def handle_starttag(self, tag, attrs):
                d = {k: v for k, v in attrs}
                if "id" in d:
                    self.by_id[d["id"]] = (tag, d)
                if d.get("class") == "skip" and "href" in d:
                    self.skip_hrefs.append(d["href"])
                if "aria-controls" in d:
                    self.aria_controls.add(d["aria-controls"])

        insp = MarkupInspector()
        insp.feed(v2_html)

        # Structural ARIA and landmark checks on parsed HTML
        self.assertEqual(insp.by_id["sky"][1].get("role"), "group")
        self.assertEqual(insp.by_id["keys"][1].get("role"), "dialog")
        self.assertEqual(insp.by_id["keys"][1].get("aria-modal"), "true")
        self.assertIn("keysClose", insp.by_id)
        self.assertEqual(insp.by_id["gate"][1].get("role"), "alertdialog")
        self.assertEqual(insp.by_id["gate"][1].get("aria-modal"), "true")
        self.assertEqual(insp.by_id["log"][1].get("role"), "log")
        self.assertEqual(insp.by_id["log"][1].get("aria-live"), "polite")
        self.assertIn("#main", insp.skip_hrefs)
        self.assertIn("pbody", insp.aria_controls)
        self.assertIn("aria-pressed", insp.by_id["fold"][1])
        self.assertTrue(insp.by_id["fold"][1].get("aria-label"))
        self.assertTrue(insp.by_id["palBtn"][1].get("aria-label"))
        self.assertTrue(insp.by_id["dials"][1].get("aria-label"))

        # Focus-ring and wrapping CSS rules (whitespace-normalized)
        flat_css = " ".join(v2_html.split())
        for rule in (".find:focus-within", ".clist li:focus-visible", ".score .voice:focus-visible",
                     ":focus-visible { outline: 2px solid var(--star);", ".set > .seg { justify-self: start; flex-wrap: wrap;"):
            self.assertIn(rule, flat_css)

        if not node_available():
            self.skipTest("node is not installed")

        # Syntax check all frontend JS files
        from chorastra import ui
        for path in (*ui.V2_SCRIPTS, ui.REVIEW_JS, ui.PALETTE_JS, ui.MD_JS):
            proc = subprocess.run(["node", "--check", str(path)], capture_output=True, text=True)
            self.assertEqual(proc.returncode, 0, f"{path.name}: {proc.stderr}")

        # Execute real ui_v2.js handlers for focus trap, menu keyboard nav, ctxMenu guards, and Escape dismissal
        result = run_ui_v2_probe(r"""
const box = document.createElement("div");
const b1 = document.createElement("button");
const b2 = document.createElement("button");
const b3 = document.createElement("button");
b2.disabled = true;
box.append(b1, b2, b3);

b3.focus();
let preventedTab = false;
trapFocus(box, { key: "Tab", shiftKey: false, preventDefault() { preventedTab = true; } });
const wrappedForward = document.activeElement === b1 && preventedTab;

let preventedShift = false;
trapFocus(box, { key: "Tab", shiftKey: true, preventDefault() { preventedShift = true; } });
const wrappedBackward = document.activeElement === b3 && preventedShift;

let preventedOther = false;
trapFocus(box, { key: "Enter", shiftKey: false, preventDefault() { preventedOther = true; } });
const ignoredNonTab = !preventedOther;

// menuKeyNav skips disabled items and supports ArrowDown/ArrowUp/Home/End
const menu = document.createElement("div");
fillMenu(menu, [{ label: "First", fn() {} }, { label: "Second", fn() {} }]);
const roleItems = menu.querySelectorAll("button").map(b => b.getAttribute("role"));
menu.children[0].focus();
menuKeyNav(menu, { key: "ArrowDown", preventDefault() {} });
const movedDown = document.activeElement === menu.children[1];
menuKeyNav(menu, { key: "Home", preventDefault() {} });
const movedHome = document.activeElement === menu.children[0];
menuKeyNav(menu, { key: "End", preventDefault() {} });
const movedEnd = document.activeElement === menu.children[1];
menuKeyNav(menu, { key: "ArrowUp", preventDefault() {} });
const movedUp = document.activeElement === menu.children[0];

// ctxMenu ignores empty items, opens with items, and Escape closes it restoring focus
const anchor = document.createElement("button");
anchor.focus();
$("ctx").hidden = true;
ctxMenu(anchor, []);
const stayedHiddenOnEmpty = $("ctx").hidden === true;

ctxMenu(anchor, [{ label: "Rename", fn() {} }]);
const openedWithItems = $("ctx").hidden === false && anchor.getAttribute("aria-expanded") === "true";
document.dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {}, stopPropagation() {} });
const escapeClosedCtx = $("ctx").hidden === true && document.activeElement === anchor;

console.log(JSON.stringify({
  wrappedForward, wrappedBackward, ignoredNonTab,
  roleItems, movedDown, movedHome, movedEnd, movedUp,
  stayedHiddenOnEmpty, openedWithItems, escapeClosedCtx,
}));
""")
        self.assertTrue(result["wrappedForward"])
        self.assertTrue(result["wrappedBackward"])
        self.assertTrue(result["ignoredNonTab"])
        self.assertEqual(result["roleItems"], ["menuitem", "menuitem"])
        self.assertTrue(result["movedDown"])
        self.assertTrue(result["movedHome"])
        self.assertTrue(result["movedEnd"])
        self.assertTrue(result["movedUp"])
        self.assertTrue(result["stayedHiddenOnEmpty"])
        self.assertTrue(result["openedWithItems"])
        self.assertTrue(result["escapeClosedCtx"])


if __name__ == "__main__":
    unittest.main()
