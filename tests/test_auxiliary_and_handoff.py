"""Tests for explicit local auxiliary model setting and Architect->Implementer handoff."""
from __future__ import annotations

import contextlib
import io
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from chorastra import cli, ui, ui_actions
from chorastra.policy import PolicyError, load_config


class AuxiliaryModelTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name)
        cfg = {
            "language": "en",
            "allow_commercial": False,
            "auto_commercial": False,
            "local_models": [
                {"name": "helper-local", "model": "qwen3.5:4b", "url": "http://127.0.0.1:11434", "style": "ollama", "vision": False},
            ],
        }
        (self.home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")

    def tearDown(self):
        self.tmp.cleanup()

    def test_settings_accept_local_auxiliary_and_reject_commercial_or_unknown(self):
        cfg = load_config(self.home)
        before = ui_actions.settings_get(self.home, cfg, "demo")
        self.assertIn("helper-local", before["local_providers"])
        self.assertEqual(before["auxiliary_model"], "")

        after = ui_actions.settings_post(self.home, cfg, {"project": "demo", "auxiliary_model": "helper-local"})
        self.assertEqual(after["auxiliary_model"], "helper-local")
        self.assertEqual(load_config(self.home)["session_summarizer"], "helper-local")

        with self.assertRaisesRegex(ValueError, "paid provider"):
            ui_actions.settings_post(self.home, load_config(self.home), {"project": "demo", "auxiliary_model": "claude"})
        with self.assertRaisesRegex(ValueError, "Unknown local model"):
            ui_actions.settings_post(self.home, load_config(self.home), {"project": "demo", "auxiliary_model": "ghost"})

        cleared = ui_actions.settings_post(self.home, load_config(self.home), {"project": "demo", "auxiliary_model": ""})
        self.assertEqual(cleared["auxiliary_model"], "")
        self.assertNotIn("session_summarizer", load_config(self.home))

    def test_cli_settings_auxiliary_en_and_es(self):
        with patch.dict(os.environ, {"CHORASTRA_HOME": str(self.home), "NO_COLOR": "1"}):
            out, err = io.StringIO(), io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                rc = cli.main(["settings", "auxiliary", "helper-local"])
            self.assertEqual(rc, 0, err.getvalue())
            self.assertIn("helper-local", out.getvalue())

            out_show = io.StringIO()
            with contextlib.redirect_stdout(out_show):
                rc = cli.main(["settings"])
            self.assertEqual(rc, 0)
            self.assertIn("Auxiliary model", out_show.getvalue())
            self.assertIn("helper-local", out_show.getvalue())

            cfg = load_config(self.home)
            cfg["language"] = "es"
            (self.home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")
            out_es = io.StringIO()
            with contextlib.redirect_stdout(out_es):
                rc = cli.main(["settings", "auxiliary", "none"])
            self.assertEqual(rc, 0)
            self.assertIn("Modelo auxiliar local guardado", out_es.getvalue())

            with self.assertRaises(ValueError):
                ui_actions.set_auxiliary_model(self.home, load_config(self.home), "claude")

    def test_js_syntax_clean(self):
        for name in ("ui_settings.js", "ui_chat.js"):
            path = Path(ui.__file__).with_name(name)
            res = subprocess.run(["node", "--check", str(path)], capture_output=True, text=True, check=False)
            self.assertEqual(res.returncode, 0, f"{name}: {res.stderr}")


if __name__ == "__main__":
    unittest.main()
