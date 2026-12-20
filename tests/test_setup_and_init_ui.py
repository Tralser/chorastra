"""Tests for CLI guided setup (`chorastra setup`) and app project-init endpoints."""
from __future__ import annotations

import contextlib
import io
import json
import os
import tempfile
import threading
import unittest
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from unittest.mock import patch

from chorastra import cli, provider_setup, setup_cli, term, ui
from chorastra.policy import DEFAULT_CONFIG, load_config
from chorastra.store import Store


def _sample_setup_data(*, ready=None, detected=None, local=None, allow_commercial=False, client_status="missing"):
    clients = [
        {
            "name": "codex",
            "status": client_status,
            "login": "codex login",
            "install": "https://developers.openai.com/codex/cli/",
            "enabled": bool(allow_commercial and client_status == "ready"),
            "windows": [],
        },
        {
            "name": "claude",
            "status": "signed_out" if client_status == "signed_out" else "missing",
            "login": "claude auth login",
            "install": "https://code.claude.com/docs/en/setup",
            "enabled": False,
            "windows": [],
        },
        {
            "name": "agy",
            "status": "missing",
            "login": "agy login",
            "install": "https://antigravity.google/docs/install/",
            "enabled": False,
            "windows": [],
        },
    ]
    return {
        "clients": clients,
        "local": local or [],
        "detected": detected or [],
        "ready": ready or [],
        "allow_commercial": allow_commercial,
    }


class TestSetupCli(unittest.TestCase):
    def test_render_setup_fits_80_and_120_cols_en_es_ascii_and_unicode(self):
        scenarios = [
            _sample_setup_data(),
            _sample_setup_data(detected=["qwen3.5:9b"]),
            _sample_setup_data(client_status="signed_out"),
            _sample_setup_data(client_status="ready", allow_commercial=False),
            _sample_setup_data(
                ready=["ollama-abc"],
                local=[{"name": "ollama-abc", "model": "qwen3.5:9b", "style": "ollama", "ready": True}],
                client_status="ready",
                allow_commercial=True,
            ),
        ]
        for data in scenarios:
            for lang in ("en", "es"):
                cfg = {**DEFAULT_CONFIG, "language": lang}
                for width in (80, 120):
                    for unicode_ok in (True, False):
                        th = term.Theme(color_mode="none", unicode_ok=unicode_ok, width=width, plain=True)
                        out = setup_cli.render_setup(data, cfg, theme=th)
                        self.assertNotIn("\x1b[", out)
                        self.assertNotIn("…", out)
                        if not unicode_ok:
                            out.encode("ascii" if lang == "en" else "cp1252")
                        for line in out.splitlines():
                            self.assertLessEqual(
                                term.visible_len(line),
                                width,
                                f"Overflow lang={lang} width={width} uni={unicode_ok}: {line!r}",
                            )

    def test_setup_cli_check_json_language_add_local_and_alias(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / "home"
            home.mkdir()
            sample = _sample_setup_data(detected=["qwen3.5:9b"])
            with (
                patch.dict(os.environ, {"CHORASTRA_HOME": str(home)}),
                patch.object(provider_setup, "inspect", return_value=sample),
                patch.object(provider_setup, "discover_ollama", return_value=["qwen3.5:9b"]),
            ):
                # 1. Switch language via Spanish hidden alias + --idioma
                buf = io.StringIO()
                with contextlib.redirect_stdout(buf):
                    rc = cli.main(["--plain", "asistente", "--idioma", "es", "--check"])
                self.assertEqual(rc, 0)
                self.assertEqual(load_config(home)["language"], "es")
                self.assertIn("Configuración", buf.getvalue())

                # 2. Switch back to English and emit JSON
                buf = io.StringIO()
                with contextlib.redirect_stdout(buf):
                    rc = cli.main(["setup", "--language", "en", "--json"])
                self.assertEqual(rc, 0)
                payload = json.loads(buf.getvalue())
                self.assertEqual(payload["language"], "en")
                self.assertEqual(payload["detected"], ["qwen3.5:9b"])
                self.assertIn("next_step", payload)

                # 3. Add a detected local Ollama model
                buf = io.StringIO()
                with contextlib.redirect_stdout(buf):
                    rc = cli.main(["--plain", "setup", "--add-local", "qwen3.5:9b"])
                self.assertEqual(rc, 0)
                cfg = load_config(home)
                self.assertTrue(any(m.get("model") == "qwen3.5:9b" for m in cfg.get("local_models", [])))
                self.assertFalse(cfg["auto_commercial"])

    def test_setup_interactive_steps_updates_language_local_and_explicit_paid(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / "home"
            home.mkdir()
            store = Store(home / "chorastra.db")
            cfg = load_config(home)
            provider_setup.configure_language(home, "en")
            cfg = load_config(home)
            initial = _sample_setup_data(detected=["qwen3.5:9b"], client_status="ready", allow_commercial=False)
            after = _sample_setup_data(
                ready=["ollama-abc", "codex"],
                local=[{"name": "ollama-abc", "model": "qwen3.5:9b", "style": "ollama", "ready": True}],
                client_status="ready",
                allow_commercial=True,
            )
            answers = iter(["2", "1", "s"])
            with (
                patch.object(provider_setup, "discover_ollama", return_value=["qwen3.5:9b"]),
                patch.object(provider_setup, "inspect", return_value=after),
                contextlib.redirect_stdout(io.StringIO()),
            ):
                new_cfg, new_data, changed = setup_cli._interactive_steps(
                    home, store, cfg, initial, input_fn=lambda _prompt: next(answers)
                )
            self.assertTrue(changed)
            self.assertEqual(new_cfg["language"], "es")
            self.assertTrue(new_cfg["allow_commercial"])
            self.assertFalse(new_cfg["auto_commercial"])
            self.assertTrue(any(m.get("model") == "qwen3.5:9b" for m in new_cfg.get("local_models", [])))
            self.assertEqual(new_data["ready"], ["ollama-abc", "codex"])


class TestProjectInitEndpoints(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        provider_setup.configure_language(self.home, "en")
        self.project_dir = Path(self.tmp.name) / "my_project"
        self.project_dir.mkdir()
        self.srv, _ = ui.make_server(0, self.home)
        self.base = f"http://127.0.0.1:{self.srv.server_address[1]}"
        self.token = self.srv.token
        self.thread = threading.Thread(target=self.srv.serve_forever, daemon=True)
        self.thread.start()

    def tearDown(self):
        self.srv.shutdown()
        self.srv.server_close()
        self.tmp.cleanup()

    def _req(self, path: str, body: dict | None = None, *, with_token: bool = True):
        headers = {}
        if with_token:
            headers["X-Chorastra-Token"] = self.token
        data = None
        if body is not None:
            headers["Content-Type"] = "application/json"
            data = json.dumps(body).encode("utf-8")
        req = urllib.request.Request(self.base + path, data=data, headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=10) as resp:
                return resp.status, json.loads(resp.read().decode("utf-8"))
        except urllib.error.HTTPError as err:
            raw = err.read().decode("utf-8")
            err.close()
            return err.code, json.loads(raw)

    def test_project_init_requires_token_and_valid_path(self):
        q = urllib.parse.urlencode({"path": str(self.project_dir)})
        code, _ = self._req("/api/project-init?" + q, with_token=False)
        self.assertEqual(code, 403)

        code, body = self._req("/api/project-init?path=")
        self.assertEqual(code, 400)
        self.assertIn("error", body)

        missing = self.project_dir / "does-not-exist"
        code, _ = self._req("/api/project-init?" + urllib.parse.urlencode({"path": str(missing)}))
        self.assertEqual(code, 400)

    def test_project_init_diagnose_and_apply_selected_only(self):
        q = urllib.parse.urlencode({"path": str(self.project_dir)})
        code, diag = self._req("/api/project-init?" + q)
        self.assertEqual(code, 200)
        self.assertEqual(diag["status"], "nueva")
        self.assertTrue(diag["findings"])
        self.assertTrue(diag["proposals"])
        for prop in diag["proposals"]:
            self.assertNotIn("contenido", prop)

        # Reject missing confirm
        code, _ = self._req("/api/project-init", {"path": str(self.project_dir), "approved": [1]})
        self.assertEqual(code, 400)

        # Reject invalid proposal numbers
        code, _ = self._req("/api/project-init", {"path": str(self.project_dir), "approved": [999], "confirm": True})
        self.assertEqual(code, 400)

        # Apply only .gitignore proposal
        gi_prop = next(p for p in diag["proposals"] if p["path"] == ".gitignore")
        code, applied = self._req(
            "/api/project-init",
            {"path": str(self.project_dir), "approved": [gi_prop["n"]], "confirm": True},
        )
        self.assertEqual(code, 200)
        self.assertEqual(len(applied["results"]), 1)
        self.assertTrue(applied["results"][0]["done"])
        self.assertTrue((self.project_dir / ".gitignore").is_file())
        self.assertFalse((self.project_dir / "AGENTS.md").exists())
        remaining_paths = [p["path"] for p in applied["diagnosis"]["proposals"]]
        self.assertNotIn(".gitignore", remaining_paths)

    def test_provider_setup_includes_language_and_no_native_confirm_in_setup_views(self):
        with patch.object(provider_setup, "inspect", return_value=_sample_setup_data()):
            code, data = self._req("/api/provider-setup")
        self.assertEqual(code, 200)
        self.assertEqual(data["language"], "en")

        from ui_js_harness import node_available, run_ui_v2_probe
        if not node_available():
            self.skipTest("node is not installed")
        probe = run_ui_v2_probe(r"""
view = { kind: "welcome", project: "demo" };
const w = welcomeEl();
const pf = projectFolderEl("demo");
console.log(JSON.stringify({
  welcomeClass: w.className,
  welcomeChildren: w.children.length,
  folderId: pf.id,
  folderProject: pf.dataset.project,
  confirmCalls: __getConfirmCalls(),
}));
""")
        self.assertEqual(probe["welcomeClass"], "wizard")
        self.assertGreaterEqual(probe["welcomeChildren"], 4)
        self.assertEqual(probe["folderId"], "projFolderBox")
        self.assertEqual(probe["folderProject"], "demo")
        self.assertEqual(probe["confirmCalls"], 0)


if __name__ == "__main__":
    unittest.main()
