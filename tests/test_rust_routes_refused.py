"""Refusal parity, standalone no-Python app session, deterministic fuzzing, and concurrent lazy-worker tests."""
from __future__ import annotations

import http.client
import io
import json
import os
import random
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import zipfile
from http.server import ThreadingHTTPServer
from pathlib import Path
from unittest.mock import patch
from urllib.parse import urlencode, urlsplit

from chorastra import projects
from chorastra.store import Store
from tests.blackbox._harness import base_env, http_json, http_request
from tests.test_rust_ask import LocalServer, install_program
from tests.test_rust_parity import RUST
from tests.test_rust_routes import StepsCase
from tests.test_rust_server import NO_ENGINE, ROOT, RustServerCase


INTERNAL_LEAKS = (
    "panicked",
    "thread '",
    "rust\\src",
    "rust/src",
    "unwrap()",
    "stack backtrace",
    "rust_backtrace",
    "traceback (most recent call last)",
)


def _raw_http(url: str, method: str, path: str, headers: dict[str, str], body: bytes = b"") -> tuple[int, bytes]:
    conn = http.client.HTTPConnection("127.0.0.1", urlsplit(url).port, timeout=15)
    try:
        conn.putrequest(method, path, skip_host=True)
        merged = {"Host": urlsplit(url).netloc, **headers}
        for name, value in merged.items():
            conn.putheader(name, value)
        conn.endheaders(body)
        resp = conn.getresponse()
        return resp.status, resp.read()
    finally:
        conn.close()


def _make_bad_zip(entries: dict[str, bytes]) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for name, content in entries.items():
            zf.writestr(name, content)
    return buf.getvalue()


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestRouteRefusalParity(StepsCase):
    """Every GET, POST, upload, and protocol refusal in EN and ES matches Python without the worker."""

    @staticmethod
    def _seed(home: Path) -> None:
        now = time.time()
        with Store(home / "chorastra.db").tx() as c:
            projects.migrate(c)
            c.execute(
                "INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,?,?,?,?,?)",
                (
                    "T-plan1",
                    "plan",
                    "a plan",
                    "completed",
                    now,
                    now,
                    json.dumps(
                        {
                            "project": "web",
                            "plan": {"pasos": [{"n": 1, "tarea": "step one", "tipo": "edit", "valido": True}]},
                        }
                    ),
                ),
            )
            c.execute(
                "INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,?,?,?,?,?)",
                (
                    "T-plan-run",
                    "plan",
                    "started",
                    "completed",
                    now,
                    now,
                    json.dumps(
                        {
                            "project": "web",
                            "step_results": [1],
                            "plan": {"pasos": [{"n": 1, "tarea": "step one", "tipo": "edit", "valido": True}]},
                        }
                    ),
                ),
            )
            c.execute(
                "INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,?,?,?,?,?)",
                ("T-ask1", "ask", "hello", "completed", now, now, json.dumps({"project": "web", "session": "s"})),
            )
            c.execute(
                "INSERT INTO attempts(id,task_id,provider,status,output,started_at,ended_at) VALUES(?,?,?,?,?,?,?)",
                ("A-ask1", "T-ask1", "claude", "succeeded", "answer", now - 1, now),
            )
            c.execute("INSERT INTO project_templates VALUES('web', 'review', 'Review', 'Check {{diff}}')")
        (home / "proyectos" / "web").mkdir(parents=True, exist_ok=True)
        (home / "proyectos" / "web" / "ficha.md").write_text("## Goal\nKeep things tidy\nLine two\nLine three\nLine four\n", encoding="utf-8")

    def test_protocol_and_method_refusals_match_in_both_languages(self) -> None:
        for language in ("en", "es"):
            home = self.home(quota_auto_s=0, language=language)
            self._seed(home)
            py_srv = self.start(home, rust=False)
            rs_srv = self.start(home, rust=True, engine=NO_ENGINE)
            json_ct = {"Content-Type": "application/json"}
            cases = [
                ("PUT", "/api/state", {}, b""),
                ("DELETE", "/api/state", {}, b""),
                ("PATCH", "/api/project", {**json_ct, "Content-Length": "2"}, b"{}"),
                ("GET", "/api/unknown-route", {}, b""),
                ("POST", "/api/unknown-route", {**json_ct, "Content-Length": "2"}, b"{}"),
                ("POST", "/api/project", {"Content-Type": "text/plain", "Content-Length": "2"}, b"{}"),
                ("POST", "/api/project", {"Content-Length": "2"}, b"{}"),
                ("POST", "/api/project", {**json_ct, "Content-Length": "4"}, b"{bad"),
                ("POST", "/api/project", {**json_ct, "Content-Length": "2"}, b"[]"),
                ("POST", "/api/project", {**json_ct, "Content-Length": "3"}, b"123"),
                ("POST", "/api/project", {**json_ct, "Content-Length": "4"}, b"null"),
                ("POST", "/api/project", {**json_ct, "Content-Length": "bad"}, b""),
                ("POST", "/api/project", {**json_ct, "Content-Length": "100001"}, b" " * 100_001),
                ("POST", "/api/attach", {"X-Nombre": "a.txt", "Content-Length": "200001"}, b"x" * 200_001),
            ]
            for method, path, headers, body in cases:
                with self.subTest(language=language, method=method, path=path, headers=headers):
                    py = _raw_http(py_srv[1], method, path, {"X-Chorastra-Token": py_srv[2], **headers}, body)
                    rs = _raw_http(rs_srv[1], method, path, {"X-Chorastra-Token": rs_srv[2], **headers}, body)
                    self.assertGreaterEqual(rs[0], 400)
                    if method not in ("GET", "POST"):
                        self.assertEqual((rs[0], py[0]), (501, 501))
                    else:
                        self.assertEqual(rs, py)

    def test_get_and_post_refusal_inventory_matches_in_both_languages(self) -> None:
        missing_dir = str(Path(tempfile.gettempdir()) / "chorastra_nonexistent_dir_xyz_12345")
        refusals = [
            # GET routes
            ("/api/events?since=notanumber", None),
            ("/api/compare?task=T-missing", None),
            ("/api/compare", None),
            ("/api/ficha?project=a%2Fb", None),
            ("/api/ficha", None),
            ("/api/search?q=a", None),
            ("/api/search?q=garden&project=a%2Fb", None),
            ("/api/search", None),
            ("/api/duel?id=missing", None),
            ("/api/duel", None),
            ("/api/task/T-missing", None),
            ("/api/project?project=a%2Fb", None),
            ("/api/project", None),
            ("/api/templates?project=a%2Fb", None),
            ("/api/templates", None),
            ("/api/settings?project=a%2Fb", None),
            ("/api/settings", None),
            ("/api/metrics?days=15", None),
            ("/api/metrics?days=bad", None),
            ("/api/changes?task=T-missing", None),
            ("/api/changes", None),
            ("/api/undo?task=T-missing", None),
            ("/api/undo", None),
            ("/api/ask/stream?task=T-missing", None),
            ("/api/ask/stream", None),
            ("/api/agent/stream?task=T-missing", None),
            ("/api/agent/stream?task=T-ask1", None),
            ("/api/agent/stream?task=T-ask1&offset=-1", None),
            ("/api/agent/stream?task=T-ask1&offset=abc", None),
            ("/api/dirs?" + urlencode({"path": missing_dir}), None),
            ("/api/export?project=a%2Fb&session=s", None),
            ("/api/project-bundle/preview?project=a%2Fb", None),
            ("/api/project-bundle?project=web", None),
            ("/api/project-bundle?project=a%2Fb&confirm=1", None),
            ("/api/project-init?" + urlencode({"path": missing_dir}), None),
            # POST JSON routes
            ("/api/ficha", {"project": "web", "texto": "x" * 20_000, "anterior": ""}),
            ("/api/ficha", {"project": "web", "texto": "ok", "anterior": 123}),
            ("/api/ficha", {"project": "web", "texto": "ok", "anterior": "stale content"}),
            ("/api/ficha", {"project": "web", "texto": "## Goal\nKeep things tidy\nLine two\nLine three\nLine four\nLine five\n", "anterior": "stale content"}),
            ("/api/ficha", {"project": "a/b", "texto": "ok", "anterior": ""}),
            ("/api/project", {"project": "web", "instrucciones": 123}),
            ("/api/project", {"project": "a/b", "instrucciones": "hi"}),
            ("/api/project", {"project": "web", "instrucciones": "x" * 20_001}),
            ("/api/chat", {"project": "web", "session": "s"}),
            ("/api/chat", {"project": "web", "session": "s", "title": "  "}),
            ("/api/chat", {"project": "web", "session": "s", "pinned": "yes"}),
            ("/api/chat", {"project": "web", "session": "s", "estado": "bad"}),
            ("/api/fork", {"project": "web", "session": "s", "task": "T-missing", "include": True}),
            ("/api/fork", {"project": "web", "session": "s", "task": "T-ask1", "include": "yes"}),
            ("/api/today", {"dismiss": []}),
            ("/api/today", {"dismiss": [1]}),
            ("/api/templates", {"action": "nope", "project": "web", "name": "x"}),
            ("/api/templates", {"action": "save", "project": "a/b", "name": "x", "body": "y"}),
            ("/api/templates", {"action": "save", "project": "web", "name": "bad\nname", "body": "y"}),
            ("/api/templates", {"action": "save", "project": "web", "name": "Review", "body": "y"}),
            ("/api/templates", {"action": "expand", "project": "web", "name": "Review", "values": {}}),
            ("/api/templates", {"action": "expand", "project": "web", "name": "Review", "values": {"diff": "a\x00"}}),
            ("/api/templates", {"action": "remove", "project": "web", "name": "nope"}),
            ("/api/plan/edit", {"task": "bad", "step": 1, "text": "x"}),
            ("/api/plan/edit", {"task": "T-plan1", "step": 0, "text": "x"}),
            ("/api/plan/edit", {"task": "T-plan1", "step": 1}),
            ("/api/plan/edit", {"task": "T-plan1", "step": 1, "text": "   "}),
            ("/api/plan/edit", {"task": "T-plan1", "step": 1, "type": "invalid"}),
            ("/api/plan/edit", {"task": "T-missing", "step": 1, "text": "x"}),
            ("/api/plan/edit", {"task": "T-plan-run", "step": 1, "text": "x"}),
            ("/api/plan/edit", {"task": "T-plan1", "step": 9, "text": "x"}),
            ("/api/backup", {"action": "invalid"}),
            ("/api/backup", {"action": "restore", "name": "x.zip", "confirm": False}),
            ("/api/backup", {"action": "restore", "name": "missing.zip", "confirm": True}),
            ("/api/settings", {}),
            ("/api/settings", {"project": "web"}),
            ("/api/settings", {"project": "web", "modo": "invalid"}),
            ("/api/settings", {"project": "web", "umbral_tokens": -5}),
            ("/api/settings", {"project": "web", "umbral_tokens": 1.5}),
            ("/api/settings", {"project": "web", "pruebas": []}),
            ("/api/settings", {"project": "web", "pruebas_timeout_s": 0}),
            ("/api/settings", {"project": "web", "cadena": "notalist"}),
            ("/api/settings", {"project": "web", "auxiliary_model": "claude"}),
            ("/api/settings", {"project": "web", "auxiliary_model": "ghost"}),
            ("/api/model-preference", {"project": "web", "mode": "chat"}),
            ("/api/model-preference", {"project": "web", "mode": "invalid", "selection": None}),
            ("/api/model-preference", {"project": "web", "mode": "chat", "selection": {"providers": []}}),
            ("/api/memory", {"action": "unknown"}),
            ("/api/memory", {"action": "close", "id": 0}),
            ("/api/memory", {"action": "add", "kind": "bad", "text": "hi"}),
            ("/api/memory", {"action": "add", "kind": "decision", "text": "  "}),
            ("/api/memory", {"action": "budget", "project": "web", "memory_budget": 100}),
            ("/api/later", {"action": "unknown"}),
            ("/api/later", {"action": "cancel", "id": 999}),
            ("/api/later", {"action": "now", "id": 999}),
            ("/api/later", {"action": "add", "project": "a/b", "session": "s", "kind": "ask", "body": {}, "when": {}}),
            ("/api/later", {"action": "add", "project": "web", "session": "s", "kind": "bad", "body": {}, "when": {}}),
            ("/api/context", {"project": "a/b", "mode": "chat"}),
            ("/api/context", {"project": "web", "mode": "bad"}),
            ("/api/context", {"project": "web", "session": "s", "mode": "chat", "budget": "bogus"}),
            ("/api/context", {"project": "web", "mode": "chat", "images": 9}),
            ("/api/context", {"project": "web", "mode": "chat", "exclude": ["bad"]}),
            ("/api/context", {"project": "web", "mode": "chat", "files": ["00000000000000aa"]}),
            ("/api/run", {"id": "nonexistent"}),
            ("/api/run", {"id": "today", "args": "not-an-object"}),
            ("/api/run", {"id": "list", "args": {"bogus": 1}}),
            ("/api/ask", {"prompt": "   ", "providers": ["claude"]}),
            ("/api/ask", {"prompt": "hi", "providers": []}),
            ("/api/ask", {"prompt": "hi", "providers": ["claude"], "data": "secret"}),
            ("/api/ask", {"prompt": "hi", "providers": ["claude"], "prefer": "local"}),
            ("/api/ask", {"prompt": "hi", "providers": ["claude"], "files": ["00000000000000aa"]}),
            ("/api/agent", {"folder": "", "task": "do", "provider": "claude"}),
            ("/api/agent", {"folder": missing_dir, "task": "do", "provider": "claude"}),
            ("/api/agent", {"folder": str(ROOT), "task": " ", "provider": "claude"}),
            ("/api/agent", {"folder": str(ROOT), "task": "do", "provider": "nobody"}),
            ("/api/approve-plan", {"task": "bad"}),
            ("/api/verdict", {"task": "bad", "value": "accepted"}),
            ("/api/verdict", {"task": "T-ask1", "value": "bad"}),
            ("/api/cancel", {"task": "bad"}),
            ("/api/apply", {"task": "T-missing", "selection": {}}),
            ("/api/undo", {"task": "T-ask1", "confirm": False}),
            ("/api/undo", {"task": "T-missing", "confirm": True}),
            ("/api/discard", {"task": "T-missing"}),
            ("/api/pruebas", {"task": "T-missing", "scope": "copia"}),
            ("/api/pruebas", {"task": "T-ask1", "scope": "bad"}),
            ("/api/checks", {"project": "bad project", "repo": str(ROOT)}),
            ("/api/checks", {"project": "web", "repo": missing_dir}),
            ("/api/app-restart", {"task": "T-ask1", "confirm": False}),
            ("/api/project-init", {"path": missing_dir, "approved": [1], "confirm": True}),
            ("/api/project-init", {"path": str(ROOT), "approved": [1], "confirm": False}),
            ("/api/provider-setup", {"action": "unknown"}),
            ("/api/provider-setup", {"action": "paid", "enabled": "yes"}),
            ("/api/provider-setup", {"action": "language", "language": "de"}),
            ("/api/compaction", {"project": "a/b", "session": "s", "action": "preview"}),
            ("/api/compaction", {"project": "web", "session": "s", "action": "apply", "confirm": False}),
            ("/api/compaction", {"project": "web", "session": "s", "action": "unknown", "confirm": True}),
        ]
        for language in ("en", "es"):
            with self.subTest(language=language):
                self.same(self._seed, [], refusals, language=language)

    def test_raw_upload_and_bundle_import_refusals_match(self) -> None:
        secret_body = ("token = " + "sk-" + "a" * 24).encode()
        missing_manifest_zip = _make_bad_zip({"other.txt": b"hi"})
        uploads = [
            ("/api/image", b"not-an-image", {}),
            ("/api/attach", b"", {"X-Nombre": "a.txt"}),
            ("/api/attach", b"abc\x00def", {"X-Nombre": "a.txt"}),
            ("/api/attach", b"\xff\xfe", {"X-Nombre": "a.txt"}),
            ("/api/attach", b"hello", {"X-Nombre": "a.exe"}),
            ("/api/attach", b"hello", {"X-Nombre": ".env"}),
            ("/api/attach", secret_body, {"X-Nombre": "note.txt"}),
            ("/api/project-bundle/import", b"", {}),
            ("/api/project-bundle/import", b"not-a-zip", {}),
            ("/api/project-bundle/import", missing_manifest_zip, {}),
        ]
        for language in ("en", "es"):
            home_py = self.home(quota_auto_s=0, language=language)
            home_rs = self.home(quota_auto_s=0, language=language)
            Store(home_py / "chorastra.db")
            Store(home_rs / "chorastra.db")
            py_srv = self.start(home_py, rust=False)
            rs_srv = self.start(home_rs, rust=True, engine=NO_ENGINE)
            for path, raw, headers in uploads:
                with self.subTest(language=language, path=path, headers=headers, size=len(raw)):
                    py = http_request(py_srv[1], path, method="POST", token=py_srv[2], body=raw, headers=headers)[:2]
                    rs = http_request(rs_srv[1], path, method="POST", token=rs_srv[2], body=raw, headers=headers)[:2]
                    self.assertEqual(py[0], 400)
                    self.assertEqual(rs, py)

    def test_corrupt_database_returns_400_without_crashing_server(self) -> None:
        for language in ("en", "es"):
            home = self.home(quota_auto_s=0, language=language)
            (home / "chorastra.db").write_bytes(b"corrupt sqlite header bytes")
            py_srv = self.start(home, rust=False)
            rs_srv = self.start(home, rust=True, engine=NO_ENGINE)
            py_code, py_body, _ = http_request(py_srv[1], "/api/state", token=py_srv[2])
            rs_code, rs_body, _ = http_request(rs_srv[1], "/api/state", token=rs_srv[2])
            self.assertEqual((rs_code, rs_body), (py_code, py_body))
            self.assertEqual(rs_code, 400)
            self.assertEqual(http_request(rs_srv[1], "/api/app-status", token=rs_srv[2])[0], 200)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestStandaloneSessionWithoutPython(RustServerCase):
    """Full UI session on a fresh empty home without Python ever being invoked."""

    def test_full_app_session_never_launches_python(self) -> None:
        mock_srv = ThreadingHTTPServer(("127.0.0.1", 0), LocalServer)
        threading.Thread(target=mock_srv.serve_forever, daemon=True).start()
        self.addCleanup(mock_srv.server_close)
        self.addCleanup(mock_srv.shutdown)

        tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(tmp.cleanup)
        tmp_path = Path(tmp.name)
        home = tmp_path / "fresh_home"
        home.mkdir()
        canary = tmp_path / "python_was_called.flag"
        fake_py = tmp_path / "canary_python"
        installed = install_program(
            fake_py,
            f"from pathlib import Path\nimport sys\nPath({str(canary)!r}).write_text('called', encoding='utf-8')\nsys.exit(99)\n",
        )
        engine_cmd = str(fake_py.with_suffix(".exe") if os.name == "nt" and installed else NO_ENGINE)

        # Start server on a brand-new empty home (no chorastra.db, no config.json).
        proc, url, token = self.start(home, rust=True, engine=engine_cmd)

        # 1. Open app assets and initial status/state.
        for route in ("/", "/messages.js", "/v2.js"):
            self.assertEqual(http_request(url, route)[0], 200)
        self.assertEqual(http_json(url, "/api/app-status", token=token), (200, {"ready": True, "error": ""}))
        code, state = http_json(url, "/api/state", token=token)
        self.assertEqual(code, 200)
        self.assertIn("tasks", state)
        self.assertTrue((home / "chorastra.db").is_file())
        self.assertTrue((home / "config.json").is_file())

        # Register the local mock server in config.json (no real model, no Python needed).
        cfg = json.loads((home / "config.json").read_text(encoding="utf-8"))
        cfg["quota_auto_s"] = 0
        cfg["local_models"] = [
            {
                "name": "localmock",
                "model": "mock-1b",
                "style": "ollama",
                "vision": False,
                "url": f"http://127.0.0.1:{mock_srv.server_port}",
            }
        ]
        (home / "config.json").write_text(json.dumps(cfg, indent=2), encoding="utf-8")

        # 2. Create project instructions.
        code, res = http_json(url, "/api/project", method="POST", token=token, body={"project": "alpha", "instrucciones": "Stay concise."})
        self.assertEqual((code, res), (200, {"ok": True, "chars": 13}))

        # 3. Configure chat title and pin.
        code, chat = http_json(
            url,
            "/api/chat",
            method="POST",
            token=token,
            body={"project": "alpha", "session": "s1", "title": "First chat", "pinned": True},
        )
        self.assertEqual(code, 200)
        self.assertEqual((chat["title"], chat["pinned"]), ("First chat", True))

        # 4. Ask the simulated local model via /api/ask.
        code, started = http_json(
            url,
            "/api/ask",
            method="POST",
            token=token,
            body={"prompt": "Hello standalone session", "providers": ["localmock"], "project": "alpha", "session": "s1"},
            timeout=30,
        )
        self.assertEqual((code, started), (202, {"started": True}))
        deadline = time.monotonic() + 20
        turns_out = []
        while time.monotonic() < deadline:
            sc, sess_data = http_json(url, "/api/session?project=alpha&session=s1", token=token)
            if sc == 200 and isinstance(sess_data, list) and sess_data and sess_data[0].get("status") == "completed":
                turns_out = sess_data
                break
            time.sleep(0.05)
        self.assertEqual(len(turns_out), 1, "simulated ask did not complete without Python")

        # 5. Read and update settings.
        code, stg = http_json(url, "/api/settings", method="POST", token=token, body={"project": "alpha", "modo": "lectura", "umbral_tokens": 10000})
        self.assertEqual(code, 200)
        self.assertEqual(stg["permisos"]["modo"], "lectura")

        # 6. Search recorded history.
        code, found = http_json(url, "/api/search?q=standalone&project=alpha", token=token)
        self.assertEqual(code, 200)
        self.assertIsInstance(found, list)
        self.assertGreaterEqual(len(found), 1)

        # 7. Create and list a backup.
        code, copy_info = http_json(url, "/api/backup", method="POST", token=token, body={"action": "now"})
        self.assertEqual(code, 200)
        self.assertTrue(copy_info["name"].endswith(".zip"))
        code, listed = http_json(url, "/api/backup", token=token)
        self.assertEqual(code, 200)
        self.assertIsInstance(listed, list)
        self.assertTrue(any(item["name"] == copy_info["name"] for item in listed))

        # 8. Close server cleanly and assert Python was NEVER attempted.
        self.stop(proc)
        self.assertFalse(canary.exists(), "Rust server attempted to invoke Python during standalone session")


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestMalformedFuzzing(RustServerCase):
    """1,000 deterministic malformed requests leave the server alive with zero internal error leaks."""

    GET_ROUTES = (
        "/api/state",
        "/api/events",
        "/api/sessions",
        "/api/project",
        "/api/templates",
        "/api/ficha",
        "/api/provider-setup",
        "/api/project-init",
        "/api/settings",
        "/api/search",
        "/api/similar",
        "/api/today",
        "/api/backup",
        "/api/project-bundle/preview",
        "/api/project-bundle",
        "/api/export",
        "/api/session",
        "/api/health",
        "/api/metrics",
        "/api/compare",
        "/api/duel",
        "/api/changes",
        "/api/undo",
        "/api/agent/stream",
        "/api/ask/stream",
        "/api/commands",
        "/api/dirs",
        "/api/mentions",
        "/api/task/",
        "/api/task/bad",
        "/api/unknown",
    )
    POST_ROUTES = (
        "/api/context",
        "/api/ficha",
        "/api/compaction",
        "/api/project",
        "/api/templates",
        "/api/chat",
        "/api/settings",
        "/api/model-preference",
        "/api/project-init",
        "/api/provider-setup",
        "/api/fork",
        "/api/ask",
        "/api/later",
        "/api/today",
        "/api/backup",
        "/api/agent",
        "/api/run",
        "/api/approve-plan",
        "/api/plan/edit",
        "/api/apply",
        "/api/undo",
        "/api/pruebas",
        "/api/checks",
        "/api/app-restart",
        "/api/discard",
        "/api/memory",
        "/api/cancel",
        "/api/verdict",
        "/api/unknown",
    )
    UPLOAD_ROUTES = ("/api/image", "/api/attach", "/api/project-bundle/import")

    @staticmethod
    def _rand_value(rng: random.Random, depth: int = 0):
        choices = [
            None,
            True,
            False,
            0,
            -1,
            9999999999999,
            1.5,
            "",
            " ",
            "a/b",
            "../etc",
            "x" * rng.choice((3, 90, 2500)),
            "ñ🎵\n\r\t",
            "null\x00byte",
            "T-" + "x" * 70,
            "0" * 16,
            [],
            {},
        ]
        if depth < 1:
            choices.append([rng.choice((None, True, 1, "x", {})) for _ in range(rng.randint(1, 5))])
            choices.append({"k": rng.choice((None, True, -1, "v"))})
        return rng.choice(choices)

    def test_1000_deterministic_malformed_requests_keep_server_alive(self) -> None:
        home = self.home(quota_auto_s=0, language="en")
        Store(home / "chorastra.db")
        _, url, token = self.start(home, rust=True, engine=NO_ENGINE)
        rng = random.Random(20261228)
        field_names = (
            "project", "session", "task", "prompt", "mode", "budget", "providers", "images", "exclude", "files",
            "repo", "action", "confirm", "name", "body", "values", "step", "text", "type", "id", "kind", "when",
            "folder", "provider", "data", "effort", "value", "attempt", "title", "pinned", "estado", "include",
            "dismiss", "modo", "umbral_tokens", "pruebas", "pruebas_timeout_s", "cadena", "ejecutores",
            "auxiliary_model", "selection", "approved", "path", "enabled", "language", "model", "scope",
            "selection", "ticket", "force", "args", "instrucciones", "texto", "anterior", "memory_budget",
        )
        bad_raw_bodies = (
            b"",
            b"{",
            b"}",
            b"[]",
            b"123",
            b'"hello"',
            b"null",
            b"true",
            b"\xff\xfe\x00\x01",
            b'{"a": ' + b"[" * 40 + b"]" * 40 + b"}",
            b'{"project": "\x00"}',
            b"not json at all",
        )

        for i in range(1000):
            bucket = i % 10
            if bucket in (0, 1, 2):
                route = rng.choice(self.GET_ROUTES)
                q = urlencode({rng.choice(field_names): rng.choice(("", " ", "-1", "abc", "a/b", "ñ🎵", "x" * 200))})
                path = f"{route}?{q}" if rng.random() < 0.8 else route
                status, body = _raw_http(url, "GET", path, {"X-Chorastra-Token": token})
            elif bucket in (3, 4, 5, 6, 7):
                route = rng.choice(self.POST_ROUTES)
                if rng.random() < 0.25:
                    raw = rng.choice(bad_raw_bodies)
                else:
                    obj = {rng.choice(field_names): self._rand_value(rng) for _ in range(rng.randint(0, 5))}
                    raw = json.dumps(obj, ensure_ascii=False).encode("utf-8")
                ct = rng.choice(("application/json", "application/json; charset=utf-8", "text/plain", ""))
                headers = {"X-Chorastra-Token": token, "Content-Length": str(len(raw))}
                if ct:
                    headers["Content-Type"] = ct
                status, body = _raw_http(url, "POST", route, headers, raw)
            elif bucket == 8:
                route = rng.choice(self.UPLOAD_ROUTES)
                raw = rng.randbytes(rng.randint(0, 64))
                headers = {"X-Chorastra-Token": token, "Content-Length": str(len(raw))}
                if route == "/api/attach":
                    headers["X-Nombre"] = rng.choice(("", "a.txt", "../.env", "bad%7F.md", "x" * 130 + ".txt"))
                status, body = _raw_http(url, "POST", route, headers, raw)
            else:
                method = rng.choice(("PUT", "DELETE", "PATCH", "OPTIONS"))
                status, body = _raw_http(url, method, rng.choice(self.GET_ROUTES), {"X-Chorastra-Token": token})

            self.assertIn(status, (200, 202, 400, 403, 404, 409, 413, 415, 421, 500, 501, 503, 504), f"req #{i}: {status}")
            lowered = body.decode("utf-8", "replace").lower()
            for marker in INTERNAL_LEAKS:
                self.assertNotIn(marker, lowered, f"req #{i} leaked internal text {marker!r}: {lowered[:200]}")

        self.assertEqual(http_json(url, "/api/app-status", token=token)[0], 200)
        self.assertEqual(http_json(url, "/api/state", token=token)[0], 200)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestConcurrentLazyWorker(RustServerCase):
    """Two simultaneous requests that need the Python worker spawn exactly one worker process."""

    @staticmethod
    def _watched(home: Path) -> str:
        (home / "pids").mkdir()
        (home / "sitecustomize.py").write_text(
            "import os, sys\n"
            f"if 'app_worker' in ' '.join(sys.orig_argv): open(os.path.join({str(home / 'pids')!r}, str(os.getpid())), 'w').close()\n",
            encoding="utf-8",
        )
        return str(home)

    @staticmethod
    def _workers(home: Path) -> set[int]:
        return {int(p.name) for p in (home / "pids").iterdir()}

    def test_two_concurrent_forwarded_requests_start_only_one_worker(self) -> None:
        home = self.home(quota_auto_s=0)
        Store(home / "chorastra.db")
        with patch.dict(os.environ, {"PYTHONPATH": self._watched(home)}):
            _, url, token = self.start(home, rust=True)

        # Native traffic keeps worker count at zero.
        self.assertEqual(http_json(url, "/api/app-status", token=token), (200, {"ready": True, "error": ""}))
        self.assertEqual(http_json(url, "/api/state", token=token)[0], 200)
        self.assertEqual(self._workers(home), set())

        barrier = threading.Barrier(2)
        results: list[tuple[int, dict]] = []
        lock = threading.Lock()

        def call_worker() -> None:
            barrier.wait(timeout=10)
            res = http_json(
                url,
                "/api/context",
                method="POST",
                token=token,
                body={"project": "web", "mode": "plan", "prompt": "@diff"},
                timeout=30,
            )
            with lock:
                results.append(res)

        threads = [threading.Thread(target=call_worker) for _ in range(2)]
        for t in threads:
            t.start()
        for t in threads:
            t.join(timeout=35)

        self.assertEqual(len(results), 2)
        self.assertEqual([code for code, _ in results], [200, 200], results)
        self.assertEqual(len(self._workers(home)), 1, f"expected 1 worker, saw {self._workers(home)}")


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestThreePortedSitesWithoutPython(unittest.TestCase):
    """finish_audit, finish_plan, and show render/finish natively without invoking Python."""

    def test_show_handles_float_falsy_and_orphan_cached_usage_without_python(self) -> None:
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            home = Path(tmp)
            (home / "config.json").write_text('{"language": "en"}', encoding="utf-8")
            store = Store(home / "chorastra.db")
            now = time.time()
            usages = (
                ("T-float", '{"input_total": 1234.5, "input_cached": 100.0, "output": 50.0, "models_used": 42}'),
                ("T-falsy", "null"),
                ("T-orphan", '{"input_cached": "ignored", "output": 12}'),
            )
            with store.tx() as c:
                for tid, usage in usages:
                    c.execute(
                        "INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,'ask','obj','completed',?,?,?)",
                        (tid, now, now, "{}"),
                    )
                    c.execute(
                        "INSERT INTO attempts(id,task_id,provider,status,output,usage) VALUES(?,?,'claude','succeeded','ok',?)",
                        (tid.replace("T-", "A-"), tid, usage),
                    )
            env = base_env(home) | {"CHORASTRA_PYTHON": NO_ENGINE}
            for tid, _ in usages:
                py = subprocess.run([sys.executable, "-B", "-m", "chorastra", "show", tid, "--plain"], cwd=ROOT, env=base_env(home), capture_output=True, text=True, encoding="utf-8", timeout=20)
                rs = subprocess.run([str(RUST), "show", tid, "--plain"], cwd=ROOT, env=env, capture_output=True, text=True, encoding="utf-8", timeout=20)
                with self.subTest(tid=tid):
                    self.assertEqual((rs.returncode, rs.stdout, rs.stderr), (py.returncode, py.stdout, py.stderr))


if __name__ == "__main__":
    unittest.main()
