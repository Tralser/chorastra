"""Parity tests for `/api/provider-setup`, interactive `chorastra setup`, `/api/checks`, and `/api/app-restart`.

All official clients and local model servers are simulated on isolated PATH / localhost ports so
nothing real is ever contacted.
"""
from __future__ import annotations

import json
import os
import re
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

from chorastra.store import Store
from tests.blackbox._harness import http_request
from tests.test_rust_ask import install_program
from tests.test_rust_parity import ROOT, RUST
from tests.test_rust_ready import hide, readings, serve
from tests.test_rust_routes import StepsCase
from tests.test_rust_server import IGNORED, NO_ENGINE, RustServerCase

STATUS_CLIENT = r'''
import os, sys
from pathlib import Path
name, args = os.path.basename(sys.argv[0]).split(".")[0], sys.argv[1:]
if "usage" in args or "/usage" in args or "app-server" in args:
    sys.stderr.write("usage broken\n")
    sys.exit(1)
mode_file = os.environ.get("STUB_MODE_FILE")
mode = Path(mode_file).read_text(encoding="utf-8").strip() if mode_file and Path(mode_file).is_file() else os.environ.get("STUB_MODE", "ok")
if mode == "no-plan":
    print('{"authMethod": "claude.ai", "subscriptionType": null}')
    sys.exit(0)
if mode == "signed-out":
    sys.exit(1)
if mode == "unclear":
    sys.exit(5)
print("someone@example.org")
sys.exit(0)
'''


def _isolated_client_env(clients_dir: Path, home: Path, **extra) -> dict[str, str]:
    """Build an environment that exposes only the simulated clients (never real claude/agy/codex)."""
    system = [p for p in os.environ.get("PATH", "").split(os.pathsep) if "system32" in p.lower()] if os.name == "nt" else ["/usr/bin", "/bin"]
    user_dir = str(home.parent / "empty_user")
    Path(user_dir).mkdir(exist_ok=True)
    return {
        "PATH": os.pathsep.join([str(clients_dir), *system]),
        "USERPROFILE": user_dir,
        "HOME": user_dir,
        **extra,
    }


def _take_port_turn(case: unittest.TestCase) -> None:
    """Serialize tests that bind the usual local-model ports (11434/1234/8081)."""
    turn, until = socket.socket(), time.monotonic() + 100
    case.addCleanup(turn.close)
    while True:
        try:
            turn.bind(("127.0.0.1", 47_811))
            return
        except OSError:
            case.assertLess(time.monotonic(), until, "another test holds the port lock")
            time.sleep(0.2)


def _normalize_files(home: Path) -> dict[str, object]:
    """Read all non-database files under `home`, comparing backups as sorted raw byte payloads."""
    out: dict[str, object] = {}
    backups = sorted((home / "backups").glob("provider-setup-*.json")) if (home / "backups").is_dir() else []
    out["backups"] = sorted(path.read_bytes() for path in backups)
    for path in sorted(home.rglob("*")):
        if not path.is_file() or "chorastra.db" in path.name or path.parent == home / "backups" or "backups/copies" in path.as_posix():
            continue
        out[path.relative_to(home).as_posix()] = path.read_bytes()
    return out


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestProviderSetupRoutes(RustServerCase):
    """Compare GET and POST `/api/provider-setup` with Rust answering natively (`NO_ENGINE`)."""

    @classmethod
    def setUpClass(cls) -> None:
        cls._tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.addClassCleanup(cls._tmp.cleanup)
        cls.tmp = Path(cls._tmp.name).resolve()
        cls.clients = cls.tmp / "clients"
        cls.clients.mkdir()
        for name in ("codex", "claude", "agy"):
            if not install_program(cls.clients / name, STATUS_CLIENT):
                raise unittest.SkipTest("No launcher available for simulated clients")
        cls.local_srv = serve({"/api/tags": {"models": [{"name": "local-a:1b"}]}, "/v1/models": {"data": [{"id": "openai-a"}]}})
        cls.assertIsNotNone(cls, cls.local_srv)
        cls.addClassCleanup(cls.local_srv.server_close)
        cls.addClassCleanup(cls.local_srv.shutdown)

    def _run_sequence(self, *, config: dict, steps: list[tuple[str, dict | None]], engine_steps: list[tuple[str, dict | None]], env: dict[str, str], prepare=None):
        """Run identical GET/POST sequences against Python, Rust (`NO_ENGINE`), and (for rejections) Rust+worker."""
        traces, files = [], []
        for is_rust in (False, True):
            home = self.home(quota_auto_s=0, **config)
            Store(home / "chorastra.db")
            if prepare:
                prepare(home)
            isolated = _isolated_client_env(self.clients, home, **env)
            with patch.dict(os.environ, isolated):
                _, url, token = self.start(home, rust=is_rust, engine=NO_ENGINE if is_rust else sys.executable)
            seq = []
            for path, body in (*steps, *engine_steps):
                status, raw, headers = http_request(url, path, body=body, token=token, timeout=30)
                hdrs = {k: v for k, v in headers.items() if k not in IGNORED}
                seq.append((status, raw, hdrs))
            traces.append(seq)
            files.append(_normalize_files(home))

        for n, ((path, body), py_ans, rs_ans) in enumerate(zip((*steps, *engine_steps), *traces, strict=True)):
            with self.subTest(n=n, path=path, body=body):
                if n < len(steps):
                    self.assertLess(py_ans[0], 300, py_ans)
                    self.assertEqual(rs_ans, py_ans)
                else:
                    self.assertEqual(py_ans[0], 400, py_ans)
                    self.assertEqual(rs_ans[0], 503, rs_ans)
        self.assertEqual(files[1], files[0])

    def test_get_and_post_paid_language_orchestrator_and_rejections(self) -> None:
        _take_port_turn(self)
        port = self.local_srv.server_address[1]
        local = [
            {"name": "mine", "model": "local-a:1b", "style": "ollama", "vision": False, "url": f"http://127.0.0.1:{port}"},
            {"name": "down", "model": "missing", "style": "ollama", "vision": False, "url": "http://127.0.0.1:9"},
        ]
        base_cfg = {"language": "en", "allow_commercial": False, "auto_commercial": False, "local_models": local, "note": "año"}
        plans = readings(("claude", "Claude / Weekly Limit Remaining", 60, 3), ("agy", "Gemini Models / Weekly Limit Remaining", 15, 2))

        steps = [
            ("/api/provider-setup", None),
            ("/api/provider-setup", {"action": "language", "language": "es"}),
            ("/api/provider-setup", None),
            ("/api/provider-setup", {"action": "orchestrator", "project": "web", "name": "mine"}),
            ("/api/provider-setup", {"action": "paid", "enabled": True}),
            ("/api/provider-setup", None),
            ("/api/provider-setup", {"action": "orchestrator", "project": "web", "name": "claude"}),
            ("/api/provider-setup", {"action": "paid", "enabled": False}),
            ("/api/provider-setup", {"action": "language", "language": "en"}),
        ]
        rejections = [
            ("/api/provider-setup", {"action": "unknown"}),
            ("/api/provider-setup", {}),
            ("/api/provider-setup", {"action": "paid"}),
            ("/api/provider-setup", {"action": "paid", "enabled": 1}),
            ("/api/provider-setup", {"action": "paid", "enabled": "true"}),
            ("/api/provider-setup", {"action": "paid", "enabled": None}),
            ("/api/provider-setup", {"action": "language", "language": "fr"}),
            ("/api/provider-setup", {"action": "language"}),
            ("/api/provider-setup", {"action": "orchestrator", "project": "web", "name": "claude"}),  # paid disabled again
            ("/api/provider-setup", {"action": "orchestrator", "project": "web", "name": "down"}),
            ("/api/provider-setup", {"action": "orchestrator", "project": "../bad", "name": "mine"}),
            ("/api/provider-setup", {"action": "local", "model": ""}),
            ("/api/provider-setup", {"action": "local", "model": "not-served:1b"}),
        ]
        self._run_sequence(config=base_cfg, steps=steps, engine_steps=rejections, env={"STUB_MODE": "ok"}, prepare=plans)

        # Also check signed-out, no-plan, unclear, and missing client states on GET.
        for mode in ("signed-out", "no-plan", "unclear"):
            with self.subTest(mode=mode):
                self._run_sequence(
                    config={"language": "es", "allow_commercial": True, "local_models": []},
                    steps=[("/api/provider-setup", None)],
                    engine_steps=[],
                    env={"STUB_MODE": mode},
                )

    def test_post_local_adds_detected_ollama_model_and_is_idempotent(self) -> None:
        _take_port_turn(self)
        ollama = serve({"/api/tags": {"models": [{"name": "gemma:2b"}, {"name": "Hidden:1b"}]}}, 11434)
        if ollama is None:
            self.skipTest("Port 11434 is already in use")
        self.addCleanup(ollama.server_close)
        self.addCleanup(ollama.shutdown)

        steps = [
            ("/api/provider-setup", None),
            ("/api/provider-setup", {"action": "local", "model": "gemma:2b"}),
            ("/api/provider-setup", {"action": "local", "model": "gemma:2b"}),  # idempotent: no second backup
            ("/api/provider-setup", None),
        ]
        rejections = [
            ("/api/provider-setup", {"action": "local", "model": "Hidden:1b"}),
            ("/api/provider-setup", {"action": "local", "model": "invented:1b"}),
        ]
        self._run_sequence(
            config={"language": "en", "allow_commercial": False, "local_models": []},
            steps=steps,
            engine_steps=rejections,
            env={"STUB_MODE": "signed-out"},
            prepare=hide,
        )

    def test_get_refreshes_client_status_and_language_notifies_worker(self) -> None:
        _take_port_turn(self)
        home = self.home(language="en", quota_auto_s=0, local_models=[])
        Store(home / "chorastra.db")
        mode_file = home.parent / "stub_mode.txt"
        mode_file.write_text("signed-out", encoding="utf-8")

        isolated = _isolated_client_env(self.clients, home, STUB_MODE_FILE=str(mode_file))
        with patch.dict(os.environ, isolated):
            proc, url, token = self.start(home, rust=True, engine=NO_ENGINE)
        st1, body1, _ = http_request(url, "/api/provider-setup", token=token, timeout=30)
        self.assertEqual(st1, 200)
        self.assertTrue(all(c["status"] == "signed_out" for c in json.loads(body1)["clients"]))

        # Sign-in happens while server stays running: next GET must observe fresh "ready" status.
        mode_file.write_text("ok", encoding="utf-8")
        st2, body2, _ = http_request(url, "/api/provider-setup", token=token, timeout=30)
        self.assertEqual(st2, 200)
        self.assertTrue(all(c["status"] == "ready" for c in json.loads(body2)["clients"]))

        # With a real worker attached, language change saves config AND clears cached failed quota errors
        # in the worker so they refresh in the new language (Spanish) well before the 60 s interval.
        home2 = self.home(language="en", quota_auto_s=60, local_models=[])
        Store(home2 / "chorastra.db")
        isolated2 = _isolated_client_env(self.clients, home2, STUB_MODE="ok")
        with patch.dict(os.environ, isolated2):
            srv = self.start(home2, rust=True)
        self.wait_until_ready(srv)
        # Wait for the worker's quota reader to record a failed quota read in English.
        from chorastra import messages as _messages
        en_prefix = _messages.catalog("en")["err_claude_usage"].split("{")[0]
        es_prefix = _messages.catalog("es")["err_claude_usage"].split("{")[0]
        deadline = time.monotonic() + 15
        seen_en = False
        while time.monotonic() < deadline:
            st_s, raw_s, _ = http_request(srv[1], "/api/state", token=srv[2], timeout=15)
            self.assertEqual(st_s, 200)
            lecturas = (json.loads(raw_s).get("cuotas_auto") or {}).get("lecturas") or {}
            if any(en_prefix in str((row or {}).get("error") or "") for row in lecturas.values()):
                seen_en = True
                break
            time.sleep(0.25)
        self.assertTrue(seen_en, "worker did not record initial English quota failure")

        st3, body3, _ = http_request(srv[1], "/api/provider-setup", body={"action": "language", "language": "es"}, token=srv[2], timeout=30)
        self.assertEqual((st3, json.loads(body3)), (200, {"ok": True}))
        self.assertEqual(json.loads((home2 / "config.json").read_text(encoding="utf-8"))["language"], "es")

        # After /api/retry-quotas clears failed readings, the next pass re-populates them in Spanish within seconds.
        deadline = time.monotonic() + 15
        seen_es = False
        while time.monotonic() < deadline:
            st_s, raw_s, _ = http_request(srv[1], "/api/state", token=srv[2], timeout=15)
            self.assertEqual(st_s, 200)
            lecturas = (json.loads(raw_s).get("cuotas_auto") or {}).get("lecturas") or {}
            if any(es_prefix in str((row or {}).get("error") or "") for row in lecturas.values()):
                seen_es = True
                break
            time.sleep(0.25)
        self.assertTrue(seen_es, "worker did not refresh failed quota messages after language change")


if __name__ == "__main__":
    unittest.main()
