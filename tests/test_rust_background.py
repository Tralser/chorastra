"""Background work of the Rust server: unreviewed changes, local readiness, client access, automatic quota reading,
and scheduled messages. Verifies native NO_ENGINE operation, zero duplication when the Python worker is attached,
and unchanged standalone Python (`chorastra ui`) behavior. No real providers or Ollama servers are ever called.
"""
from __future__ import annotations

import json
import os
import shutil
import sqlite3
import sys
import tempfile
import threading
import time
import unittest
from contextlib import closing
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest.mock import patch

from chorastra import later, messages, workcopy
from chorastra.store import Store
from tests.blackbox._harness import http_json, http_request
from tests.test_rust_ask import LocalServer, install_program
from tests.test_rust_parity import ROOT, RUST
from tests import test_rust_routes
from tests.test_rust_server import NO_ENGINE, RustServerCase

EMAIL_CANARY = "secret-user@example.org"

STUB_CLIENT = r'''
import json, os, sys, time

name = os.path.basename(sys.argv[0]).split(".")[0]
args = sys.argv[1:]
notes_dir = os.environ["BG_NOTES"]
cfg_path = os.environ["BG_CFG"]
with open(cfg_path, encoding="utf-8") as fh:
    cfg = json.load(fh).get(name, {})

def record(kind, extra=None):
    data = {"name": name, "kind": kind, "args": args, "ts": time.time()}
    if extra:
        data.update(extra)
    fname = f"{time.time_ns()}-{os.getpid()}-{name}-{kind}.json"
    with open(os.path.join(notes_dir, fname), "w", encoding="utf-8") as out:
        json.dump(data, out)

if "app-server" in args:
    mode = cfg.get("usage", "ok")
    for line in sys.stdin:
        msg = json.loads(line)
        if "id" not in msg:
            continue
        if msg["id"] == 1:
            print(json.dumps({"id": 1, "result": {"userAgent": "stub"}}), flush=True)
            continue
        record("usage", {"method": msg.get("method")})
        if mode == "fail":
            print(json.dumps({"id": 2, "error": {"code": -32600, "message": "codex down"}}), flush=True)
        elif mode == "no_windows":
            print(json.dumps({"id": 2, "result": {"rateLimits": {}}}), flush=True)
        else:
            week = {"usedPercent": 25, "windowDurationMins": 10080, "resetsAt": 1893456000}
            short = {"usedPercent": 10, "windowDurationMins": 300}
            print(json.dumps({"id": 2, "result": {"rateLimits": {"primary": short, "secondary": week}}}), flush=True)
    sys.exit(0)

is_status = "status" in args or "--status" in args
is_usage = "usage" in args or "/usage" in args
if is_status:
    record("status")
    mode = cfg.get("status", "ready")
    if name == "claude":
        if mode == "no_plan":
            print(json.dumps({"authMethod": "claude.ai", "subscriptionType": None, "email": "secret-user@example.org"}))
            sys.exit(0)
        if mode == "signed_out":
            print(json.dumps({"authMethod": "none", "email": "secret-user@example.org"}))
            sys.exit(1)
        print(json.dumps({"authMethod": "claude.ai", "subscriptionType": "max", "email": "secret-user@example.org"}))
        sys.exit(0)
    print("Logged in as secret-user@example.org")
    sys.exit(1 if mode == "signed_out" else 0)

if is_usage:
    record("usage")
    mode = cfg.get("usage", "ok")
    if mode == "fail":
        sys.stderr.write("stub usage failure\n")
        sys.exit(1)
    if name == "agy":
        print("Gemini Models\tWeekly Limit Remaining\t65%\t2030-01-05T00:00:00Z")
        print("Gemini Models\tFive Hour Limit Remaining\t80%\t2030-01-01T00:00:00Z")
        sys.exit(0)
    if mode == "spent_turn":
        print(json.dumps({"num_turns": 1, "usage": {"output_tokens": 5}, "result": "Current session: 10% used"}))
        sys.exit(0)
    print(json.dumps({
        "num_turns": 0,
        "usage": {"output_tokens": 0},
        "result": "Current session: 20% used · resets 4pm (UTC)\nCurrent week (all models): 30% used",
    }))
    sys.exit(0)

record("other")
sys.exit(0)
'''


class FakeLocalEngine:
    """In-process loopback Ollama or OpenAI server that counts probes and supports configurable delay/models."""

    def __init__(self, style: str, models: list[str], delay: float = 0.0):
        self.style = style
        self.models = list(models)
        self.delay = delay
        self.hits = 0
        self.lock = threading.Lock()
        owner = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_args):
                pass

            def do_GET(self):
                with owner.lock:
                    owner.hits += 1
                    delay = owner.delay
                    models = list(owner.models)
                if delay > 0:
                    time.sleep(delay)
                if owner.style == "ollama" and self.path == "/api/tags":
                    body = json.dumps({"models": [{"name": m} for m in models]}).encode("utf-8")
                elif owner.style == "openai" and self.path == "/v1/models":
                    body = json.dumps({"data": [{"id": m} for m in models]}).encode("utf-8")
                else:
                    self.send_response(404)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    @property
    def url(self) -> str:
        suffix = "/api/chat" if self.style == "ollama" else "/v1/chat/completions"
        return f"http://127.0.0.1:{self.port}{suffix}"

    def count(self) -> int:
        with self.lock:
            return self.hits

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()


class StubClients:
    """Installs fake claude/codex/agy binaries into an isolated PATH directory and records every call."""

    def __init__(self, root: Path, cfg: dict):
        self.bin = root / "bin"
        self.notes = root / "notes"
        self.cfg_path = root / "stubs.json"
        self.bin.mkdir(parents=True, exist_ok=True)
        self.notes.mkdir(parents=True, exist_ok=True)
        self.set_config(cfg)
        for name in ("claude", "codex", "agy"):
            exe = self.bin / (f"{name}.exe" if os.name == "nt" else name)
            assert install_program(exe, STUB_CLIENT), f"could not install stub {name}"

    def set_config(self, cfg: dict) -> None:
        self.cfg_path.write_text(json.dumps(cfg), encoding="utf-8")

    def env(self, extra: dict | None = None) -> dict:
        # Keep system dirs so git/python work while shadowing any real claude/codex/agy on PATH.
        return {
            "PATH": f"{self.bin}{os.pathsep}{os.environ.get('PATH', '')}",
            "BG_NOTES": str(self.notes),
            "BG_CFG": str(self.cfg_path),
            **(extra or {}),
        }

    def calls(self, name: str | None = None, kind: str | None = None) -> list[dict]:
        out = []
        for path in sorted(self.notes.glob("*.json")):
            try:
                item = json.loads(path.read_text(encoding="utf-8"))
            except (OSError, ValueError):
                continue
            if (name is None or item["name"] == name) and (kind is None or item["kind"] == kind):
                out.append(item)
        return out


def _wait_until(predicate, timeout: float = 15.0, step: float = 0.05):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        val = predicate()
        if val:
            return val
        time.sleep(step)
    return predicate()


def _iso(ts: float) -> str:
    return datetime.fromtimestamp(ts, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


class TestChangedBackground(RustServerCase):
    """Piece A: unreviewed agent changes are computed in Rust and disabled on the attached Python worker."""

    def _make_agent_home(self) -> tuple[Path, dict]:
        home = self.home(quota_auto_s=0)
        outside = home.parent / "outside_repo"
        outside.mkdir()
        (outside / "a.txt").write_text("base\n", encoding="utf-8")

        copies = {}
        for name in ("edited", "clean", "unicode", "bad_base"):
            repo = home.parent / f"repo_{name}"
            repo.mkdir()
            (repo / "file.txt").write_text("one\n", encoding="utf-8")
            copies[name] = workcopy.prepare(repo, home, name)
        (Path(copies["edited"]["work"]) / "file.txt").write_text("two\n", encoding="utf-8")
        (Path(copies["unicode"]["work"]) / "año nuevo.txt").write_text("hola\n", encoding="utf-8")
        copies["bad_base"]["base"] = "0" * 40
        copies["outside"] = {"work": str(outside), "base": copies["clean"]["base"], "folder": str(outside), "mode": "copy"}
        copies["missing"] = {"work": str(home / "work" / "gone"), "base": copies["clean"]["base"], "folder": str(outside), "mode": "copy"}

        now = time.time()
        with Store(home / "chorastra.db").tx() as c:
            tasks = [
                ("T-edited", {"workcopy": copies["edited"], "mode": "edit"}),
                ("T-clean", {"workcopy": copies["clean"], "mode": "edit"}),
                ("T-unicode", {"workcopy": copies["unicode"], "mode": "edit"}),
                ("T-badbase", {"workcopy": copies["bad_base"], "mode": "edit"}),
                ("T-outside", {"workcopy": copies["outside"], "mode": "edit"}),
                ("T-missing", {"workcopy": copies["missing"], "mode": "edit"}),
                ("T-readonly", {"workcopy": copies["edited"], "modo": "lectura"}),
                ("T-applied", {"workcopy": copies["edited"], "mode": "edit", "applied": {"applied": ["file.txt"]}}),
            ]
            for idx, (tid, meta) in enumerate(tasks):
                full_meta = {"project": "web", "session": f"s{idx}", **meta}
                c.execute(
                    "INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,?,?,?,?,?)",
                    (tid, "agent", f"agent {tid}", "completed", now - 20 + idx, now - 10, json.dumps(full_meta)),
                )
        return home, copies

    def test_changed_works_without_engine_caches_by_updated_at_and_matches_standalone(self):
        home_py, _ = self._make_agent_home()
        home_rs, copies_rs = self._make_agent_home()
        home_att, _ = self._make_agent_home()

        _, url_py, tok_py = self.start(home_py, rust=False)
        _, url_rs, tok_rs = self.start(home_rs, engine=NO_ENGINE)
        srv_att = self.start(home_att)
        self.wait_until_ready(srv_att)

        expected = {"T-edited", "T-unicode"}
        for label, url, tok in (("python", url_py, tok_py), ("rust_no_engine", url_rs, tok_rs), ("rust_attached", srv_att[1], srv_att[2])):
            with self.subTest(server=label):
                code, today = http_json(url, "/api/today", token=tok)
                self.assertEqual(code, 200)
                found = {item["task"] for item in today["waiting"] if item["kind"] == "changes"}
                self.assertEqual(found, expected)
                code_s, state = http_json(url, "/api/state", token=tok)
                self.assertEqual(code_s, 200)
                self.assertEqual(state["waiting"], len(expected))

        # Editing T-clean WITHOUT bumping updated_at hits the (task, updated_at) cache -> still False.
        (Path(copies_rs["clean"]["work"]) / "file.txt").write_text("changed later\n", encoding="utf-8")
        _, today_cached = http_json(url_rs, "/api/today", token=tok_rs)
        self.assertEqual({item["task"] for item in today_cached["waiting"] if item["kind"] == "changes"}, expected)

        # Bumping updated_at invalidates the cache -> T-clean is now detected as changed.
        with Store(home_rs / "chorastra.db").tx() as c:
            c.execute("UPDATE tasks SET updated_at=updated_at+10 WHERE id='T-clean'")
        _, today_fresh = http_json(url_rs, "/api/today", token=tok_rs)
        self.assertEqual({item["task"] for item in today_fresh["waiting"] if item["kind"] == "changes"}, expected | {"T-clean"})

        # Attached Python worker no longer exposes /api/changed.
        code_gone, _ = http_json(srv_att[1], "/api/changed?task=T-edited", token=srv_att[2])
        self.assertEqual(code_gone, 404)


class TestLocalReadinessBackground(RustServerCase):
    """Piece B: local_ready runs in Rust with caching, zero duplication with attached worker, and bounded wait."""

    def test_local_ready_no_duplication_cache_ttl_and_standalone_parity(self):
        ollama = FakeLocalEngine("ollama", ["qwen3:latest", "secret-model:1b"])
        openai = FakeLocalEngine("openai", ["llama-3"])
        self.addCleanup(ollama.close)
        self.addCleanup(openai.close)

        local_models = [
            {"name": "qwen", "model": "qwen3", "style": "ollama", "vision": False, "url": ollama.url},
            {"name": "missing", "model": "absent", "style": "ollama", "vision": False, "url": ollama.url},
            {"name": "lms", "model": "llama-3", "style": "openai", "vision": False, "url": openai.url},
            {"name": "down", "model": "m", "style": "ollama", "vision": False, "url": "http://127.0.0.1:9/api/chat"},
            {"name": "secret", "model": "secret-model:1b", "style": "ollama", "vision": False, "url": ollama.url},
        ]

        # 1) Rust + attached Python worker: probes each server ONCE (zero duplication, shared across profiles).
        home_att = self.home(quota_auto_s=0, local_models=local_models)
        (home_att / "protected_paths.json").write_text('{"excluded_local_models": ["SECRET-MODEL:1b"]}', encoding="utf-8")
        Store(home_att / "chorastra.db")
        with patch.dict(os.environ, {"CHORASTRA_TEST_LOCAL_TTL_MS": "900"}):
            srv = self.start(home_att)
        self.wait_until_ready(srv)
        for _ in range(4):
            code, state = http_json(srv[1], "/api/state", token=srv[2])
            self.assertEqual(code, 200)
        ready_map = {p["name"]: p["local_ready"] for p in state["providers"] if not p["commercial"]}
        self.assertEqual(ready_map, {"qwen": True, "missing": False, "lms": True, "down": False})
        self.assertNotIn("secret", ready_map)
        self.assertEqual(ollama.count(), 1, "Ollama must be probed once (no Rust+Python duplication or duplicate per profile)")
        self.assertEqual(openai.count(), 1, "OpenAI must be probed once")

        # After TTL expires and model disappears, readiness updates on the next poll.
        ollama.models = []
        time.sleep(0.95)
        code, state2 = http_json(srv[1], "/api/state", token=srv[2])
        self.assertEqual(code, 200)
        ready2 = {p["name"]: p["local_ready"] for p in state2["providers"] if not p["commercial"]}
        self.assertEqual(ready2["qwen"], False)
        self.assertEqual(ollama.count(), 2)

        # 2) NO_ENGINE works identically.
        ollama.models = ["qwen3:latest"]
        before_ol, before_oa = ollama.count(), openai.count()
        home_no = self.home(quota_auto_s=0, local_models=local_models[:3])
        Store(home_no / "chorastra.db")
        _, url_no, tok_no = self.start(home_no, engine=NO_ENGINE)
        code, state_no = http_json(url_no, "/api/state", token=tok_no)
        self.assertEqual(code, 200)
        self.assertEqual(
            {p["name"]: p["local_ready"] for p in state_no["providers"] if not p["commercial"]},
            {"qwen": True, "missing": False, "lms": True},
        )
        self.assertEqual((ollama.count() - before_ol, openai.count() - before_oa), (1, 1))

        # 3) Standalone Python (`chorastra ui`) still works as before.
        home_py = self.home(quota_auto_s=0, local_models=local_models[:3])
        Store(home_py / "chorastra.db")
        _, url_py, tok_py = self.start(home_py, rust=False)
        code, state_py = http_json(url_py, "/api/state", token=tok_py)
        self.assertEqual(code, 200)
        self.assertEqual(
            {p["name"]: p["local_ready"] for p in state_py["providers"] if not p["commercial"]},
            {"qwen": True, "missing": False, "lms": True},
        )

    def test_slow_local_server_does_not_stall_state_when_cached(self):
        ollama = FakeLocalEngine("ollama", ["qwen3:latest"], delay=0.0)
        self.addCleanup(ollama.close)
        local_models = [{"name": "qwen", "model": "qwen3", "style": "ollama", "vision": False, "url": ollama.url}]
        home = self.home(quota_auto_s=0, local_models=local_models)
        Store(home / "chorastra.db")
        with patch.dict(os.environ, {"CHORASTRA_TEST_LOCAL_TTL_MS": "120"}):
            _, url, tok = self.start(home, engine=NO_ENGINE)
        code, st1 = http_json(url, "/api/state", token=tok)
        self.assertEqual(code, 200)
        self.assertTrue(next(p for p in st1["providers"] if p["name"] == "qwen")["local_ready"])

        # Make server slow (0.55s) and drop model; after TTL expires, /api/state must still answer promptly (~150ms).
        with ollama.lock:
            ollama.delay = 0.55
            ollama.models = []
        time.sleep(0.18)
        started = time.monotonic()
        code, st2 = http_json(url, "/api/state", token=tok)
        elapsed = time.monotonic() - started
        self.assertEqual(code, 200)
        self.assertLess(elapsed, 0.42, f"/api/state stalled for {elapsed:.3f}s on a slow local server")
        self.assertTrue(next(p for p in st2["providers"] if p["name"] == "qwen")["local_ready"])

        # Once the background refresh completes, the updated False value is returned immediately.
        ok = _wait_until(
            lambda: next(p for p in http_json(url, "/api/state", token=tok)[1]["providers"] if p["name"] == "qwen")["local_ready"] is False,
            timeout=3.0,
        )
        self.assertTrue(ok)


class TestAccessAndQuotasBackground(RustServerCase):
    """Pieces C & D: client sign-in status and automatic quota reading in Rust, with zero duplication."""

    def _stubs(self, cfg: dict) -> StubClients:
        tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(tmp.cleanup)
        return StubClients(Path(tmp.name), cfg)

    def test_access_no_email_leak_no_duplication_and_codex_no_plan(self):
        stubs = self._stubs({
            "claude": {"status": "no_plan", "usage": "ok"},
            "codex": {"status": "ready", "usage": "no_windows"},
            "agy": {"status": "signed_out", "usage": "ok"},
        })
        home = self.home(quota_auto_s=0.15)
        Store(home / "chorastra.db")
        with patch.dict(os.environ, stubs.env({"CHORASTRA_TEST_ACCESS_TTL_MS": "30000"})):
            srv = self.start(home)
        self.wait_until_ready(srv)

        # Trigger heartbeat and wait for first quota/access pass to finish.
        def settled():
            code, st = http_json(srv[1], "/api/state", token=srv[2])
            if code != 200:
                return None
            auto = st.get("cuotas_auto") or {}
            return st if auto.get("pendiente") is False else None

        state = _wait_until(settled, timeout=10.0)
        self.assertIsNotNone(state, "background quota/access pass did not settle")

        by_name = {p["name"]: p for p in state["providers"]}
        self.assertEqual(by_name["claude"]["access"], "no_plan")
        self.assertEqual(by_name["agy"]["access"], "signed_out")
        self.assertEqual(by_name["agy-claude"]["access"], "signed_out")
        self.assertEqual(by_name["codex"]["access"], "no_plan")

        # Email canary must NEVER appear in API responses or saved files.
        _, raw_state, _ = http_request(srv[1], "/api/state", token=srv[2])
        _, raw_setup, _ = http_request(srv[1], "/api/provider-setup", token=srv[2])
        self.assertNotIn(EMAIL_CANARY.encode(), raw_state)
        self.assertNotIn(EMAIL_CANARY.encode(), raw_setup)
        for path in home.rglob("*"):
            if path.is_file():
                self.assertNotIn(EMAIL_CANARY.encode(), path.read_bytes(), f"email leaked into {path}")

        # Signed-out agy must NEVER invoke `agy usage`.
        self.assertEqual(len(stubs.calls("agy", "usage")), 0)
        self.assertEqual(state["cuotas_auto"]["lecturas"]["agy"]["ts"], 0)
        self.assertFalse(state["cuotas_auto"]["lecturas"]["agy"]["ok"])

        # Let a couple of intervals pass within access TTL: access status was probed once for background + once by setup.
        time.sleep(0.45)
        for client in ("claude", "codex", "agy"):
            # 1 from background QuotaReader + 1 from explicit /api/provider-setup above = 2 (NEVER 3+ from Python worker!).
            self.assertEqual(len(stubs.calls(client, "status")), 2, f"unexpected status probe count for {client}")

    def test_provider_setup_updates_access_cache_without_engine(self):
        stubs = self._stubs({"claude": {"status": "signed_out"}, "codex": {"status": "ready"}, "agy": {"status": "ready"}})
        home = self.home(quota_auto_s=0)
        Store(home / "chorastra.db")
        with patch.dict(os.environ, stubs.env()):
            _, url, tok = self.start(home, engine=NO_ENGINE)
        _, st_before = http_json(url, "/api/state", token=tok)
        self.assertIsNone(next(p for p in st_before["providers"] if p["name"] == "claude")["access"])
        self.assertEqual(len(stubs.calls(kind="status")), 0)

        code, _ = http_json(url, "/api/provider-setup", token=tok)
        self.assertEqual(code, 200)
        _, st_after = http_json(url, "/api/state", token=tok)
        self.assertEqual(next(p for p in st_after["providers"] if p["name"] == "claude")["access"], "signed_out")

    def test_quota_heartbeat_gating_no_duplication_and_language_retry(self):
        stubs = self._stubs({
            "claude": {"status": "ready", "usage": "ok"},
            "codex": {"status": "ready", "usage": "ok"},
            "agy": {"status": "ready", "usage": "fail"},
        })
        # Interval 15s (first pass waits min(15, 2) = 2s): long enough to verify interval throttling on retry.
        home = self.home(quota_auto_s=15.0, language="en")
        Store(home / "chorastra.db")
        with patch.dict(os.environ, stubs.env({"CHORASTRA_TEST_QUOTA_HEARTBEAT_S": "1.2", "CHORASTRA_TEST_ACCESS_TTL_MS": "30000"})):
            srv = self.start(home)
        self.wait_until_ready(srv)

        # Unauthenticated request must NOT count as a heartbeat; waiting > initial 2s yields ZERO usage calls.
        code_unauth, _, _ = http_request(srv[1], "/api/events?since=0")
        self.assertEqual(code_unauth, 403)
        time.sleep(2.3)
        self.assertEqual(stubs.calls(kind="usage"), [], "reader must not poll before a valid heartbeat")
        self.assertEqual(stubs.calls(kind="status"), [], "access must not poll before a valid heartbeat")

        # Authenticated GET wakes the reader (keep heartbeating until the first pass finishes).
        def done():
            _, st = http_json(srv[1], "/api/state", token=srv[2])
            auto = st.get("cuotas_auto") or {}
            return st if auto.get("pendiente") is False else None

        state = _wait_until(done, timeout=10.0, step=0.2)
        self.assertIsNotNone(state)
        lecturas = state["cuotas_auto"]["lecturas"]
        self.assertTrue(lecturas["claude"]["ok"])
        self.assertTrue(lecturas["codex"]["ok"])
        self.assertFalse(lecturas["agy"]["ok"])
        en_err = lecturas["agy"]["error"]
        self.assertIn("agy usage", en_err)

        # Exact call counts right after first pass: 1 per provider (NO Python worker duplication!).
        self.assertEqual(len(stubs.calls("claude", "usage")), 1)
        self.assertEqual(len(stubs.calls("codex", "usage")), 1)
        self.assertEqual(len(stubs.calls("agy", "usage")), 1)
        rows = Store(home / "chorastra.db").query("SELECT DISTINCT provider FROM quota_obs ORDER BY provider")
        self.assertEqual([r["provider"] for r in rows], ["claude", "codex"])

        # Switching language drops failed readings (agy) and wakes reader immediately without re-reading claude/codex.
        code_lang, body_lang = http_json(srv[1], "/api/provider-setup", method="POST", token=srv[2], body={"action": "language", "language": "es"})
        self.assertEqual((code_lang, body_lang), (200, {"ok": True}))

        def agy_spanish():
            _, st = http_json(srv[1], "/api/state", token=srv[2])
            err = ((st.get("cuotas_auto") or {}).get("lecturas") or {}).get("agy", {}).get("error") or ""
            return err if err and err != en_err else None

        es_err = _wait_until(agy_spanish, timeout=2.5)
        self.assertIsNotNone(es_err, "failed quota error was not refreshed in Spanish after language change")
        self.assertEqual(len(stubs.calls("claude", "usage")), 1, "succeeded claude must not re-read before interval")
        self.assertEqual(len(stubs.calls("codex", "usage")), 1, "succeeded codex must not re-read before interval")
        self.assertEqual(len(stubs.calls("agy", "usage")), 2)

        # Stop polling so heartbeat expires (>1.2s); trigger retry_failures via language switch -> ZERO new calls while closed.
        time.sleep(1.35)
        before_closed = len(stubs.calls(kind="usage"))
        http_json(srv[1], "/api/provider-setup", method="POST", token=srv[2], body={"action": "language", "language": "en"})
        time.sleep(0.4)
        self.assertEqual(len(stubs.calls(kind="usage")), before_closed, "reader kept polling after heartbeat expired")

    def test_claude_turn_guard_and_no_engine_and_zero_interval_and_standalone(self):
        stubs = self._stubs({
            "claude": {"status": "ready", "usage": "spent_turn"},
            "codex": {"status": "ready", "usage": "ok"},
            "agy": {"status": "signed_out", "usage": "ok"},
        })
        # 1) NO_ENGINE: Claude spending a turn permanently stops further Claude /usage calls.
        home_no = self.home(quota_auto_s=0.12)
        Store(home_no / "chorastra.db")
        with patch.dict(os.environ, stubs.env({"CHORASTRA_TEST_ACCESS_TTL_MS": "30000"})):
            _, url, tok = self.start(home_no, engine=NO_ENGINE)
        http_request(url, "/api/events?since=0", token=tok)
        settled = _wait_until(lambda: (http_json(url, "/api/state", token=tok)[1].get("cuotas_auto") or {}).get("pendiente") is False, timeout=10.0)
        self.assertTrue(settled)
        # Keep heartbeating across several intervals: codex re-reads, claude stays at 1 call forever.
        for _ in range(4):
            time.sleep(0.16)
            http_request(url, "/api/events?since=0", token=tok)
        self.assertEqual(len(stubs.calls("claude", "usage")), 1, "Claude /usage must never run again after spending a turn")
        self.assertGreaterEqual(len(stubs.calls("codex", "usage")), 2)
        self.assertEqual(len(stubs.calls("agy", "usage")), 0)

        # 2) quota_auto_s=0 turns the automatic reader completely off.
        stubs_zero = self._stubs({"claude": {"status": "ready", "usage": "ok"}, "codex": {"status": "ready", "usage": "ok"}, "agy": {"status": "ready", "usage": "ok"}})
        home_zero = self.home(quota_auto_s=0)
        Store(home_zero / "chorastra.db")
        with patch.dict(os.environ, stubs_zero.env()):
            _, url_z, tok_z = self.start(home_zero, engine=NO_ENGINE)
        _, st_z = http_json(url_z, "/api/state", token=tok_z)
        self.assertNotIn("cuotas_auto", st_z)
        time.sleep(0.25)
        self.assertEqual(stubs_zero.calls(kind="usage"), [])

        # 3) Standalone Python (`chorastra ui` without Rust) still reads quotas automatically.
        stubs_py = self._stubs({"claude": {"status": "ready", "usage": "ok"}, "codex": {"status": "ready", "usage": "ok"}, "agy": {"status": "ready", "usage": "ok"}})
        home_py = self.home(quota_auto_s=0.2)
        Store(home_py / "chorastra.db")
        with patch.dict(os.environ, stubs_py.env()):
            _, url_py, tok_py = self.start(home_py, rust=False)
        http_request(url_py, "/api/events?since=0", token=tok_py)
        ok_py = _wait_until(lambda: (http_json(url_py, "/api/state", token=tok_py)[1].get("cuotas_auto") or {}).get("pendiente") is False, timeout=10.0)
        self.assertTrue(ok_py)
        self.assertGreaterEqual(len(stubs_py.calls("codex", "usage")), 1)


class TestLaterBackground(RustServerCase):
    """Piece E: scheduled messages sender + /api/later `now`, atomic claim across servers, zero duplication."""

    def _start_recorded(self, home: Path, out: Path, *, rust: bool = True, engine: str = NO_ENGINE, extra_env: dict | None = None):
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        env = {"SAID": str(out), "CHORASTRA_TEST_LATER_POLL_MS": "60", **(extra_env or {})}
        if not rust:
            (Path(folder.name) / "sitecustomize.py").write_text(test_rust_routes.TestCommands.RECORDER, encoding="utf-8")
            env["PYTHONPATH"] = f"{folder.name}{os.pathsep}{ROOT}"
            with patch.dict(os.environ, env):
                return self.start(home, rust=False)
        program = Path(folder.name) / ("chorastra.exe" if os.name == "nt" else "chorastra")
        shutil.copy(RUST, program)
        with patch.dict(os.environ, env):
            srv = self.start(home, rust=True, engine=engine, program=program)
        if os.name == "nt":
            program.rename(program.with_name("server.exe"))
            self.assertTrue(install_program(program, test_rust_routes.TestCommands.PROGRAM))
        return srv

    @staticmethod
    def _recorded(out: Path) -> list[list[str]]:
        if not out.is_file():
            return []
        return [json.loads(line) for line in out.read_text(encoding="utf-8").splitlines() if line.strip()]

    @unittest.skipUnless(os.name == "nt", "Uses Windows rename-to-recorder pattern from TestCommands")
    def test_later_time_renewal_postponed_cancelled_overdue_and_now_without_engine(self):
        stubs = StubClients(
            Path(self._make_tmp()),
            {"claude": {"status": "ready"}, "codex": {"status": "ready"}, "agy": {"status": "signed_out"}},
        )
        home = self.home(quota_auto_s=0, allow_commercial=True)
        store = Store(home / "chorastra.db")
        out = home / "said.jsonl"
        out.touch()
        _, url, tok = self._start_recorded(home, out, engine=NO_ENGINE, extra_env=stubs.env({"CHORASTRA_TEST_ACCESS_TTL_MS": "500"}))

        def add_later(when: dict, **body_extra):
            body = {"prompt": "Hello", "providers": ["claude"], "data": "personal", "project": "web", "session": "s", **body_extra}
            return http_json(url, "/api/later", method="POST", token=tok, body={"action": "add", "project": "web", "session": "s", "kind": "ask", "body": body, "when": when})

        # 1) Scheduled by time -> sent once when due.
        now = time.time()
        code, res = add_later({"at": now + 0.25}, prompt="due-by-time")
        self.assertEqual(code, 200)
        self.assertTrue(_wait_until(lambda: any("due-by-time" in cmd for cmd in self._recorded(out)), timeout=5.0))
        time.sleep(0.2)
        self.assertEqual(sum(1 for cmd in self._recorded(out) if "due-by-time" in cmd), 1)
        self.assertEqual(store.query("SELECT state FROM scheduled WHERE id=?", (res["id"],))[0]["state"], "sent")

        # 2) Cancelled before due -> never sent.
        code, res_c = add_later({"at": time.time() + 10}, prompt="never-send")
        self.assertEqual(code, 200)
        self.assertEqual(http_json(url, "/api/later", method="POST", token=tok, body={"action": "cancel", "id": res_c["id"]}), (200, {"ok": True}))

        # 3) Quota in reserve -> renewal scheduling AND postponement of normal due message.
        reset_at = time.time() + 3600
        store.observe_quota("claude", "limited", "test", window="Claude / Five Hour Limit Remaining", unit="%", remaining=2.0, resets_at=_iso(reset_at))
        code, res_ren = add_later({"provider": "claude"}, prompt="after-renewal")
        self.assertEqual(code, 200)
        self.assertAlmostEqual(res_ren["due_at"], reset_at + 60, delta=5)

        code, res_post = add_later({"at": time.time() - 1}, prompt="postponed-reserve")
        self.assertEqual(code, 200)
        postponed_ok = _wait_until(lambda: store.query("SELECT due_at FROM scheduled WHERE id=?", (res_post["id"],))[0]["due_at"] > time.time() + 100, timeout=3.0)
        self.assertTrue(postponed_ok, "message for provider in reserve was not postponed")
        self.assertEqual(sum(1 for cmd in self._recorded(out) if "postponed-reserve" in cmd), 0)

        # 4) Signed-out client -> postponed (not sent).
        code, res_so = add_later({"at": time.time() - 1}, providers=["agy"], prompt="postponed-signed-out")
        self.assertEqual(code, 200)
        so_ok = _wait_until(lambda: store.query("SELECT due_at FROM scheduled WHERE id=?", (res_so["id"],))[0]["due_at"] > time.time() + 100, timeout=3.0)
        self.assertTrue(so_ok, "message for signed-out client was not postponed")
        self.assertEqual(sum(1 for cmd in self._recorded(out) if "postponed-signed-out" in cmd), 0)

        # 5) use_reserve: true bypasses reserve postponement and sends immediately.
        code, _ = add_later({"at": time.time() - 1}, prompt="uses-reserve", use_reserve=True)
        self.assertEqual(code, 200)
        self.assertTrue(_wait_until(lambda: any("uses-reserve" in cmd for cmd in self._recorded(out)), timeout=5.0))

        # 6) Clock jump / suspend past GIVE_UP_S (24h): stops postponing and launches once.
        code, res_old = add_later({"at": time.time() + 600}, prompt="overdue-giveup")
        self.assertEqual(code, 200)
        with store.tx() as c:
            c.execute("UPDATE scheduled SET first_due_at=?, due_at=? WHERE id=?", (time.time() - 90_000, time.time() - 5, res_old["id"]))
        self.assertTrue(_wait_until(lambda: any("overdue-giveup" in cmd for cmd in self._recorded(out)), timeout=5.0))

        # 7) Failed launch -> stays visible as failed; `action == "now"` retries immediately and succeeds once fixed.
        code, res_fail = add_later({"at": time.time() + 600}, providers=["codex"], prompt="FAIL")
        self.assertEqual(code, 200)
        self.assertEqual(http_json(url, "/api/later", method="POST", token=tok, body={"action": "now", "id": res_fail["id"]}), (200, {"ok": True}))
        failed_row = _wait_until(
            lambda: next((r for r in store.query("SELECT state, error FROM scheduled WHERE id=?", (res_fail["id"],)) if r["state"] == "failed"), None),
            timeout=3.0,
        )
        self.assertIsNotNone(failed_row, "failed scheduled launch did not record state='failed'")
        self.assertTrue(failed_row["error"])

        with store.tx() as c:
            body_ok = json.dumps({"prompt": "fixed-now", "providers": ["codex"], "data": "personal", "project": "web", "session": "s"})
            c.execute("UPDATE scheduled SET body=? WHERE id=?", (body_ok, res_fail["id"]))
        self.assertEqual(http_json(url, "/api/later", method="POST", token=tok, body={"action": "now", "id": res_fail["id"]}), (200, {"ok": True}))
        self.assertEqual(store.query("SELECT state FROM scheduled WHERE id=?", (res_fail["id"],))[0]["state"], "sent")
        self.assertEqual(sum(1 for cmd in self._recorded(out) if "fixed-now" in cmd), 1)

        # Calling `now` on an already-sent row returns 404 natively with NO_ENGINE.
        code_gone, _ = http_json(url, "/api/later", method="POST", token=tok, body={"action": "now", "id": res_fail["id"]})
        self.assertEqual(code_gone, 404)
        self.assertEqual(sum(1 for cmd in self._recorded(out) if "never-send" in cmd), 0)

    @unittest.skipUnless(os.name == "nt", "Uses Windows rename-to-recorder pattern from TestCommands")
    def test_no_duplication_with_attached_worker_and_two_servers_on_same_db(self):
        stubs = StubClients(Path(self._make_tmp()), {"claude": {"status": "ready"}, "codex": {"status": "ready"}, "agy": {"status": "ready"}})
        # 1) Rust server WITH attached Python worker: each message goes out ONCE and Python never starts later.Sender.
        home_att = self.home(quota_auto_s=0, allow_commercial=True)
        store_att = Store(home_att / "chorastra.db")
        out_att = home_att / "said_att.jsonl"
        out_att.touch()
        spy_dir = Path(self._make_tmp())
        py_later_log = spy_dir / "py_later.log"
        (spy_dir / "sitecustomize.py").write_text(
            "import os\n"
            "try:\n"
            "    from chorastra import later as _l\n"
            "    _orig = _l.Sender.start\n"
            "    def _spy(self):\n"
            "        with open(os.environ['PY_LATER_LOG'], 'a', encoding='utf-8') as f: f.write('started\\n')\n"
            "        return _orig(self)\n"
            "    _l.Sender.start = _spy\n"
            "except Exception:\n"
            "    pass\n",
            encoding="utf-8",
        )
        att_env = stubs.env({"PYTHONPATH": f"{spy_dir}{os.pathsep}{ROOT}", "PY_LATER_LOG": str(py_later_log)})
        srv = self._start_recorded(home_att, out_att, engine=sys.executable, extra_env=att_env)
        self.wait_until_ready(srv)
        self.assertFalse(py_later_log.exists(), "attached Python worker must not start later.Sender")
        for n in range(3):
            code, _ = http_json(
                srv[1], "/api/later", method="POST", token=srv[2],
                body={"action": "add", "project": "web", "session": "s", "kind": "ask",
                      "body": {"prompt": f"attached-{n}", "providers": ["codex"], "data": "personal", "project": "web", "session": "s"},
                      "when": {"at": time.time() + 0.1}},
            )
            self.assertEqual(code, 200)
        self.assertTrue(_wait_until(lambda: len(store_att.query("SELECT id FROM scheduled WHERE state='sent'")) == 3, timeout=6.0))
        _wait_until(lambda: len(self._recorded(out_att)) >= 3)      # a program that starts takes a while to write
        time.sleep(0.3)
        recorded = self._recorded(out_att)
        self.assertEqual(len(recorded), 3, f"expected 3 launches, got {len(recorded)}: {recorded}")

        # 2) TWO Rust servers open on the SAME database: atomic DB claim guarantees each message goes out ONCE.
        home_two = self.home(quota_auto_s=0, allow_commercial=True)
        store_two = Store(home_two / "chorastra.db")
        out_two = home_two / "said_two.jsonl"
        out_two.touch()
        s1 = self._start_recorded(home_two, out_two, engine=NO_ENGINE, extra_env=stubs.env({"CHORASTRA_TEST_LATER_POLL_MS": "40"}))
        s2 = self._start_recorded(home_two, out_two, engine=NO_ENGINE, extra_env=stubs.env({"CHORASTRA_TEST_LATER_POLL_MS": "40"}))
        due = time.time() + 0.25
        for n in range(6):
            code, _ = http_json(
                s1[1] if n % 2 == 0 else s2[1], "/api/later", method="POST", token=s1[2] if n % 2 == 0 else s2[2],
                body={"action": "add", "project": "web", "session": "s", "kind": "ask",
                      "body": {"prompt": f"dual-{n}", "providers": ["codex"], "data": "personal", "project": "web", "session": "s"},
                      "when": {"at": due}},
            )
            self.assertEqual(code, 200)
        self.assertTrue(_wait_until(lambda: len(store_two.query("SELECT id FROM scheduled WHERE state='sent'")) == 6, timeout=8.0))
        _wait_until(lambda: len(self._recorded(out_two)) >= 6)
        time.sleep(0.3)
        cmds = self._recorded(out_two)
        self.assertEqual(len(cmds), 6, f"duplicate send detected across two servers: {cmds}")
        for n in range(6):
            self.assertEqual(sum(1 for cmd in cmds if f"dual-{n}" in cmd), 1)

    def test_standalone_python_still_sends_scheduled_messages(self):
        stubs = StubClients(Path(self._make_tmp()), {"claude": {"status": "ready"}, "codex": {"status": "ready"}, "agy": {"status": "ready"}})
        home = self.home(quota_auto_s=0, allow_commercial=True)
        store = Store(home / "chorastra.db")
        out = home / "said_py.jsonl"
        out.touch()
        _, url, tok = self._start_recorded(home, out, rust=False, extra_env=stubs.env())
        code, res = http_json(
            url, "/api/later", method="POST", token=tok,
            body={"action": "add", "project": "web", "session": "s", "kind": "ask",
                  "body": {"prompt": "standalone-ok", "providers": ["codex"], "data": "personal", "project": "web", "session": "s"},
                  "when": {"at": time.time() + 600}},
        )
        self.assertEqual(code, 200)
        self.assertEqual(http_json(url, "/api/later", method="POST", token=tok, body={"action": "now", "id": res["id"]}), (200, {"ok": True}))
        self.assertEqual(store.query("SELECT state FROM scheduled WHERE id=?", (res["id"],))[0]["state"], "sent")
        self.assertEqual(sum(1 for cmd in self._recorded(out) if "standalone-ok" in cmd), 1)

    def test_later_executes_local_ask_without_engine_on_all_platforms(self):
        """Cross-platform (Linux + Windows) end-to-end check that Rust later sender launches a real local ask under NO_ENGINE."""
        LocalServer.asked = []
        srv_local = ThreadingHTTPServer(("127.0.0.1", 0), LocalServer)
        self.addCleanup(srv_local.server_close)
        self.addCleanup(srv_local.shutdown)
        threading.Thread(target=srv_local.serve_forever, daemon=True).start()
        model = {"name": "mine", "model": "m", "style": "ollama", "vision": False, "url": f"http://127.0.0.1:{srv_local.server_address[1]}/api/chat"}
        home = self.home(quota_auto_s=0, local_models=[model])
        store = Store(home / "chorastra.db")
        with patch.dict(os.environ, {"CHORASTRA_TEST_LATER_POLL_MS": "60"}):
            _, url, tok = self.start(home, engine=NO_ENGINE)
        code, res = http_json(
            url, "/api/later", method="POST", token=tok,
            body={"action": "add", "project": "web", "session": "s", "kind": "ask",
                  "body": {"prompt": "cross-platform-later", "providers": ["mine"], "data": "personal", "project": "web", "session": "s"},
                  "when": {"at": time.time() + 0.15}},
        )
        self.assertEqual(code, 200)
        done = _wait_until(lambda: len(store.query("SELECT id FROM attempts WHERE status='succeeded'")) == 1, timeout=10.0)
        self.assertTrue(done, "scheduled local ask did not complete under NO_ENGINE")
        self.assertEqual(store.query("SELECT state FROM scheduled WHERE id=?", (res["id"],))[0]["state"], "sent")
        self.assertEqual(len(LocalServer.asked), 1)

    def _scheduled(self, home: Path, kind: str, body: dict, age: float = 0) -> tuple[Store, int]:
        store, now = Store(home / "chorastra.db"), time.time()
        with store.tx() as c:
            c.execute("INSERT INTO scheduled(project,session,kind,body,objective,due_at,first_due_at,created_at) VALUES('web','s',?,?,'x',?,?,?)",
                      (kind, json.dumps(body), now - 1, now - 1 - age, now - 1 - age))
        return store, store.query("SELECT max(id) AS id FROM scheduled")[0]["id"]

    @staticmethod
    def _row(store: Store, number: int) -> dict:
        return dict(store.query("SELECT state, error, due_at FROM scheduled WHERE id=?", (number,))[0])

    def test_a_message_that_cannot_go_out_says_the_same_reason_as_python(self):
        gone = {"prompt": "hello", "providers": ["fake"], "repo": "no/such/folder"}
        cases = [("ask", gone), ("ask", {"prompt": "hello", "providers": ["fake"], "model": "-bad"}), ("song", {"provider": "fake"}),
                 ("agent", {"provider": "fake"})]
        for language in ("en", "es"):
            for kind, body in cases:
                reasons = []
                for is_rust in (False, True):
                    home = self.home(quota_auto_s=0, language=language)
                    store, number = self._scheduled(home, kind, body)
                    with patch.dict(os.environ, {"CHORASTRA_TEST_LATER_POLL_MS": "60"}):
                        if is_rust:
                            self.start(home)
                            _wait_until(lambda: self._row(store, number)["state"] == "failed", timeout=20)
                        else:
                            with patch.dict(os.environ, {"CHORASTRA_HOME": str(home)}):
                                later.tick(store, home, lambda _argv: self.fail("it was sent"))
                    row = self._row(store, number)
                    reasons.append((row["state"], row["error"]))
                with self.subTest(language=language, kind=kind, body=body):
                    self.assertEqual(reasons[0][0], "failed")
                    self.assertTrue(reasons[0][1])
                    self.assertEqual(reasons[1], reasons[0])

    def test_a_message_waits_while_the_engine_cannot_answer_and_not_forever(self):
        # Only the engine knows how to write this odd prompt, and it is not there.
        body = {"prompt": {"a": "\x00"}, "providers": ["fake"]}
        home = self.home(quota_auto_s=0)
        store, recent = self._scheduled(home, "ask", body)
        _, old = self._scheduled(home, "ask", body, age=90_000)
        with patch.dict(os.environ, {"CHORASTRA_TEST_LATER_POLL_MS": "60"}):
            self.start(home, engine=NO_ENGINE)
        self.assertTrue(_wait_until(lambda: self._row(store, old)["state"] == "failed"))
        self.assertEqual(self._row(store, old)["error"], messages.catalog("en")["err_server_down"])
        row = self._row(store, recent)
        self.assertEqual((row["state"], row["error"]), ("waiting", None))
        self.assertGreater(row["due_at"], time.time() + 200)

    def _make_tmp(self) -> str:
        tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(tmp.cleanup)
        return tmp.name


if __name__ == "__main__":
    unittest.main()
