"""Tests for CLI local model management (add, remove, test, discover) and multi-engine detection."""
from __future__ import annotations

import contextlib
import http.server
import io
import json
import os
import tempfile
import threading
import unittest
from pathlib import Path
from unittest.mock import patch

from chorastra import cli, local_models, provider_setup, term
from chorastra.policy import PolicyError, load_config


class _MockLocalServer:
    """Minimal loopback HTTP server emulating Ollama, LM Studio, or llama.cpp."""

    def __init__(self, mode: str, models: list[str], reply: str = "OK"):
        self.mode = mode
        self.models = models
        self.reply = reply
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, fmt, *args):
                pass

            def _json(self, code: int, payload: dict):
                raw = json.dumps(payload).encode("utf-8")
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def do_GET(self):
                if outer.mode == "ollama" and self.path == "/api/tags":
                    self._json(200, {"models": [{"name": m} for m in outer.models]})
                elif outer.mode == "lmstudio" and self.path == "/v1/models":
                    self._json(200, {"data": [{"id": m} for m in outer.models]})
                elif outer.mode == "llamacpp" and self.path == "/v1/models":
                    self._json(200, {"models": [{"name": m} for m in outer.models]})
                else:
                    self._json(404, {"error": "not found"})

            def do_POST(self):
                n = int(self.headers.get("Content-Length") or 0)
                body = json.loads(self.rfile.read(n) or b"{}")
                if outer.mode == "ollama" and self.path == "/api/chat":
                    self._json(200, {"message": {"role": "assistant", "content": outer.reply}, "done": True})
                elif outer.mode in ("lmstudio", "llamacpp") and self.path == "/v1/chat/completions":
                    self._json(200, {
                        "model": body.get("model"),
                        "choices": [{"message": {"role": "assistant", "content": outer.reply}}],
                    })
                else:
                    self._json(404, {"error": "not found"})

        self._srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self._srv.server_address[1]}"
        self._thread = threading.Thread(target=self._srv.serve_forever, daemon=True)
        self._thread.start()

    def close(self):
        self._srv.shutdown()
        self._srv.server_close()


def _run_cli(home: Path, argv: list[str]) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with (
        patch.dict(os.environ, {"CHORASTRA_HOME": str(home), "NO_COLOR": "1"}),
        contextlib.redirect_stdout(out),
        contextlib.redirect_stderr(err),
    ):
        rc = cli.main(["--plain", *argv])
    return rc, out.getvalue(), err.getvalue()


class TestLocalModelsCliAndDiscovery(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        provider_setup.configure_language(self.home, "en")
        self.ollama = _MockLocalServer("ollama", ["qwen3.5:9b", "qwen3.5:4b"], reply="OK from Ollama")
        self.lmstudio = _MockLocalServer("lmstudio", ["lm-qwen-7b"], reply="OK from LM Studio")
        self.llamacpp = _MockLocalServer("llamacpp", ["gguf-mistral"], reply="OK from llama.cpp")
        self.mock_engines = (
            ("ollama", "Ollama", self.ollama.url, "ollama"),
            ("lmstudio", "LM Studio", self.lmstudio.url, "openai"),
            ("llamacpp", "llama.cpp", self.llamacpp.url, "openai"),
        )

    def tearDown(self):
        self.ollama.close()
        self.lmstudio.close()
        self.llamacpp.close()
        self.tmp.cleanup()

    def test_discover_all_detects_ollama_lmstudio_and_llamacpp_in_parallel(self):
        found = local_models.discover_all(engines=self.mock_engines, timeout=2.0)
        by_engine = {item["engine"]: item for item in found}
        self.assertIn("ollama", by_engine)
        self.assertIn("lmstudio", by_engine)
        self.assertIn("llamacpp", by_engine)
        self.assertEqual(by_engine["lmstudio"]["style"], "openai")
        self.assertEqual(by_engine["lmstudio"]["model"], "lm-qwen-7b")
        self.assertEqual(by_engine["llamacpp"]["style"], "openai")
        self.assertEqual(by_engine["llamacpp"]["model"], "gguf-mistral")

        # discover_url handles both Ollama and OpenAI endpoints and rejects non-loopback / port 8080
        self.assertEqual(local_models.discover_url(self.lmstudio.url)[0]["model"], "lm-qwen-7b")
        self.assertEqual(local_models.discover_url(self.ollama.url)[0]["model"], "qwen3.5:4b")
        with self.assertRaises(PolicyError):
            local_models.discover_url("http://example.com:1234")
        with self.assertRaises(PolicyError):
            local_models.discover_url("http://127.0.0.1:8080")

    def test_cli_discover_add_list_test_remove_end_to_end(self):
        with patch.object(local_models, "LOCAL_ENGINES", self.mock_engines):
            # 1. Discover all 3 engines via CLI (both subaction and --discover flag)
            rc, out, err = _run_cli(self.home, ["local-models", "discover"])
            self.assertEqual(rc, 0, err)
            self.assertIn("Ollama", out)
            self.assertIn("LM Studio", out)
            self.assertIn("llama.cpp", out)
            self.assertIn("qwen3.5:9b", out)
            self.assertIn("lm-qwen-7b", out)
            self.assertIn("gguf-mistral", out)

            rc, out_json, _ = _run_cli(self.home, ["local-models", "--discover", "--json"])
            self.assertEqual(rc, 0)
            discovered = json.loads(out_json)
            self.assertEqual(len(discovered), 4)

            # 2. Add first Ollama model -> named 'ollama' automatically; preserves commercial flags
            rc, out, err = _run_cli(self.home, ["local-models", "add", "qwen3.5:9b"])
            self.assertEqual(rc, 0, err)
            self.assertIn("ollama", out)
            cfg = load_config(self.home)
            self.assertFalse(cfg["allow_commercial"])
            self.assertFalse(cfg["auto_commercial"])
            self.assertEqual(cfg["local_models"][0]["name"], "ollama")
            self.assertEqual(cfg["local_models"][0]["model"], "qwen3.5:9b")
            self.assertTrue(list((self.home / "backups").glob("local-models-*.json")))

            # 3. Add LM Studio and llama.cpp models in one command each
            rc, _, err = _run_cli(self.home, ["local-models", "add", "lm-qwen-7b"])
            self.assertEqual(rc, 0, err)
            rc, _, err = _run_cli(self.home, ["local-models", "add", "gguf-mistral"])
            self.assertEqual(rc, 0, err)
            # Second Ollama model gets clean slug automatically
            rc, _, err = _run_cli(self.home, ["local-models", "add", "qwen3.5:4b"])
            self.assertEqual(rc, 0, err)

            rc, list_json, _ = _run_cli(self.home, ["local-models", "--json"])
            self.assertEqual(rc, 0)
            names = [row["name"] for row in json.loads(list_json)]
            self.assertEqual(names, ["ollama", "lmstudio", "llamacpp", "qwen3-5-4b"])

            # 4. List output shows style ('ollama' / 'openai'), never '-'
            rc, list_out, _ = _run_cli(self.home, ["local-models"])
            self.assertEqual(rc, 0)
            self.assertIn("ollama", list_out)
            self.assertIn("openai", list_out)

            # 5. Test live loopback profiles (Ollama + LM Studio + llama.cpp)
            for pname, expected in (("ollama", "OK from Ollama"), ("lmstudio", "OK from LM Studio"), ("llamacpp", "OK from llama.cpp")):
                rc, tout, terr = _run_cli(self.home, ["local-models", "test", pname])
                self.assertEqual(rc, 0, terr)
                self.assertIn(expected, tout)

            rc, tjson, _ = _run_cli(self.home, ["local-models", "test", "ollama", "--json"])
            self.assertEqual(rc, 0)
            self.assertTrue(json.loads(tjson)["ok"])

            # 6. Remove profile atomically (and check Spanish alias 'quitar')
            rc, rout, rerr = _run_cli(self.home, ["local-models", "remove", "ollama"])
            self.assertEqual(rc, 0, rerr)
            self.assertIn("ollama", rout)
            rc, _, rerr = _run_cli(self.home, ["local-models", "quitar", "qwen3-5-4b"])
            self.assertEqual(rc, 0, rerr)
            remaining = [row["name"] for row in local_models.profiles(load_config(self.home))]
            self.assertEqual(remaining, ["lmstudio", "llamacpp"])

            # 7. Removing unknown profile fails cleanly with exit code 2
            rc, _, rerr = _run_cli(self.home, ["local-models", "remove", "missing"])
            self.assertEqual(rc, 2)
            self.assertIn("missing", rerr)

    def test_test_profile_reports_unreachable_server_cleanly(self):
        # Pick a guaranteed closed loopback port
        dead = _MockLocalServer("ollama", [])
        dead_url = dead.url
        dead.close()
        local_models.add_profile(self.home, "dead-model", name="dead", url=dead_url, style="ollama")
        rc, out, _ = _run_cli(self.home, ["local-models", "test", "dead"])
        self.assertEqual(rc, 1)
        self.assertIn(dead_url, out)

    def test_malformed_json_from_local_server_is_handled_cleanly(self):
        class BrokenHandler(http.server.BaseHTTPRequestHandler):
            def log_message(self, fmt, *args):
                pass

            def do_GET(self):
                body = b"<html>not json</html>"
                self.send_response(200)
                self.send_header("Content-Type", "text/html")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        srv = http.server.HTTPServer(("127.0.0.1", 0), BrokenHandler)
        url = f"http://127.0.0.1:{srv.server_address[1]}"
        th = threading.Thread(target=srv.serve_forever, daemon=True)
        th.start()
        try:
            with self.assertRaises(PolicyError):
                local_models.discover_ollama(url=url, timeout=2.0)
            with self.assertRaises(PolicyError):
                local_models.discover_openai(url, timeout=2.0)
        finally:
            srv.shutdown()
            srv.server_close()

    def test_ask_p_ollama_and_lmstudio_explain_how_to_add_profile(self):
        # Case A: Ollama running -> suggests exact `chorastra local-models add <model>`
        with patch.object(local_models, "discover_ollama", return_value=["qwen3.5:9b"]):
            rc, _, err = _run_cli(self.home, ["ask", "Hello", "-p", "ollama"])
        flat = " ".join(err.split())
        self.assertEqual(rc, 2)
        self.assertIn("local-models add qwen3.5:9b", flat)
        self.assertIn("local-models --discover", flat)

        # Case B: Ollama not running -> explains how to discover and add
        with patch.object(local_models, "discover_ollama", side_effect=PolicyError("down")):
            rc, _, err = _run_cli(self.home, ["ask", "Hello", "-p", "ollama"])
        flat = " ".join(err.split())
        self.assertEqual(rc, 2)
        self.assertIn("local-models --discover", flat)
        self.assertIn("local-models add", flat)

        # Case C: Another Ollama profile exists under a custom name -> suggests using it
        local_models.add_profile(self.home, "qwen3.5:9b", name="local-qwen", url=self.ollama.url, style="ollama")
        rc, _, err = _run_cli(self.home, ["ask", "Hello", "-p", "ollama"])
        flat = " ".join(err.split())
        self.assertEqual(rc, 2)
        self.assertIn("-p local-qwen", flat)

        # Case D: LM Studio running -> suggests exact add command in Spanish too
        provider_setup.configure_language(self.home, "es")
        with patch.object(local_models, "discover_openai", return_value=["lm-qwen-7b"]):
            rc, _, err = _run_cli(self.home, ["ask", "Hola", "-p", "lmstudio"])
        flat = " ".join(err.split())
        self.assertEqual(rc, 2)
        self.assertIn("local-models add lm-qwen-7b", flat)

    def test_bilingual_80_and_120_col_rendering_without_truncation(self):
        with patch.object(local_models, "LOCAL_ENGINES", self.mock_engines):
            for lang in ("en", "es"):
                provider_setup.configure_language(self.home, lang)
                for width in (80, 120):
                    for unicode_ok in (True, False):
                        th = term.Theme(color_mode="none", unicode_ok=unicode_ok, width=width, plain=True)
                        with patch.object(term, "current", return_value=th):
                            for argv in (["local-models"], ["local-models", "discover"]):
                                rc, out, err = _run_cli(self.home, argv)
                                self.assertEqual(rc, 0, err)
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


if __name__ == "__main__":
    unittest.main()
