"""Tests for attaching deterministic local check failures (0 tokens, EN & ES)."""
from __future__ import annotations

import contextlib
import io
import json
import os
import subprocess
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from pathlib import Path
from unittest.mock import patch

from chorastra import cli, permissions, project_tests, ui
from chorastra.policy import load_config


class AttachFailuresTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        self.repo = Path(self.tmp.name) / "repo"
        self.repo.mkdir()
        cfg = load_config(self.home)
        cfg["language"] = "en"
        (self.home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")

    def tearDown(self):
        self.tmp.cleanup()

    def _set_lang(self, lang: str) -> None:
        cfg = load_config(self.home)
        cfg["language"] = lang
        (self.home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")

    def test_extract_failures_keeps_tracebacks_and_caps_length(self):
        noise = "\n".join(f"noise line {i}" for i in range(60))
        sample = (
            f"{noise}\n"
            "FAIL: test_sum (tests.test_math.MathTests)\n"
            "Traceback (most recent call last):\n"
            '  File "math.py", line 4, in test_sum\n'
            "    self.assertEqual(2 + 2, 5)\n"
            "AssertionError: 4 != 5\n"
            "ok line after\n"
        )
        extracted = project_tests.extract_failures(sample, max_chars=2000)
        self.assertIn("FAIL: test_sum", extracted)
        self.assertIn("AssertionError: 4 != 5", extracted)
        self.assertNotIn("noise line 5\n", extracted)
        self.assertNotIn("noise line 10\n", extracted)

        capped = project_tests.extract_failures("FAIL: big\n" + ("x" * 5000), max_chars=300)
        self.assertLessEqual(len(capped), 300)
        self.assertTrue(capped.endswith("[truncated]"))

    def test_project_failures_unconfigured_pass_and_scrubbed_fail(self):
        res_none = project_tests.project_failures(self.home, "pnone", self.repo)
        self.assertFalse(res_none["configured"])
        self.assertEqual(res_none["summary"], "")

        permissions.set_(self.home, "pok", pruebas=["python", "-c", "print('all green')"], pruebas_timeout_s=30)
        res_ok = project_tests.project_failures(self.home, "pok", self.repo)
        self.assertTrue(res_ok["configured"])
        self.assertTrue(res_ok["ok"])
        self.assertEqual(res_ok["summary"], "")

        fake_tok = "ghp_" + "Q" * 32
        permissions.set_(
            self.home, "pfail",
            pruebas=["python", "-c", f"import sys; print('FAIL: broken tok={fake_tok}'); sys.exit(1)"],
            pruebas_timeout_s=30,
        )
        res_fail = project_tests.project_failures(self.home, "pfail", self.repo)
        self.assertTrue(res_fail["configured"])
        self.assertFalse(res_fail["ok"])
        self.assertIn("FAIL: broken", res_fail["summary"])
        self.assertNotIn(fake_tok, res_fail["summary"])

    def test_cli_ask_estimate_with_checks_en_and_es(self):
        permissions.set_(
            self.home, "chkproj",
            pruebas=["python", "-c", "import sys; print('AssertionError: expected 1'); sys.exit(2)"],
            pruebas_timeout_s=30,
        )
        for lang, expected in (
            ("en", "Attached check failures (exit 2"),
            ("es", "Se adjuntaron fallos de verificación (código 2"),
        ):
            self._set_lang(lang)
            out, err = io.StringIO(), io.StringIO()
            with patch.dict(os.environ, {"CHORASTRA_HOME": str(self.home), "NO_COLOR": "1"}):
                with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                    rc = cli.main([
                        "ask", "Fix the failing test", "-p", "fake", "--project", "chkproj",
                        "--repo", str(self.repo), "--with-checks", "--estimate",
                    ])
            self.assertEqual(rc, 0, err.getvalue())
            self.assertIn(expected, err.getvalue())

    def test_http_api_checks_endpoint(self):
        permissions.set_(
            self.home, "webchk",
            pruebas=["python", "-c", "import sys; print('ERROR: test_boom'); sys.exit(1)"],
            pruebas_timeout_s=30,
        )
        srv, url = ui.make_server(0, self.home)
        base = url.split("/#")[0]
        tok = srv.token
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        try:
            req = urllib.request.Request(
                base + "/api/checks",
                data=json.dumps({"project": "webchk", "repo": str(self.repo)}).encode("utf-8"),
                headers={"X-Chorastra-Token": tok, "Content-Type": "application/json"},
            )
            with urllib.request.urlopen(req, timeout=30) as resp:
                self.assertEqual(resp.status, 200)
                data = json.loads(resp.read())
            self.assertTrue(data["configured"])
            self.assertFalse(data["ok"])
            self.assertIn("ERROR: test_boom", data["summary"])
        finally:
            srv.shutdown()
            srv.server_close()

    def test_js_syntax_clean(self):
        for name in ("ui_panels.js", "ui_review.js", "ui_chat.js"):
            path = Path(ui.__file__).with_name(name)
            res = subprocess.run(["node", "--check", str(path)], capture_output=True, text=True, check=False)
            self.assertEqual(res.returncode, 0, f"{name}: {res.stderr}")


if __name__ == "__main__":
    unittest.main()
