"""Parity and safety tests for `POST /api/compaction` (`apply`, `restore`, `preview`, `generate`).

All official clients and local model servers are simulated using stub executables and a local test HTTP server.
"""
from __future__ import annotations

import json
import os
import random
import re
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest.mock import patch

from chorastra import chat_compaction, messages, sessions
from chorastra.store import Store
from tests.blackbox._harness import http_request, start_ui_server
from tests.test_rust_ask import CLIENT, install_clients
from tests.test_rust_parity import PYTHON, ROOT, RUST
from tests.test_rust_server import NO_ENGINE, RustServerCase


class CompactionLocalServer(BaseHTTPRequestHandler):
    """Fake loopback Ollama + OpenAI server with /api/tags, /v1/models, call counting, and configurable reply."""

    protocol_version = "HTTP/1.1"
    lock = threading.Lock()
    calls: list[tuple[str, dict]] = []
    reply_text = "Short verified summary of the chat objective, decisions, and next steps."
    reply_delay_s = 0.0
    fail_model = "missing"
    ollama_models = ["m:latest", "m-exact"]
    openai_models = ["m2"]

    def log_message(self, *_args):
        pass

    def _send_json(self, status: int, payload: dict) -> None:
        raw = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self):
        if self.path == "/api/tags":
            self._send_json(200, {"models": [{"name": name} for name in type(self).ollama_models]})
            return
        if self.path == "/v1/models":
            self._send_json(200, {"data": [{"id": name} for name in type(self).openai_models]})
            return
        self._send_json(404, {"error": "not found"})

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        body = json.loads(self.rfile.read(length))
        with type(self).lock:
            type(self).calls.append((self.path, body))
            delay = type(self).reply_delay_s
            reply = type(self).reply_text
            fail_model = type(self).fail_model
        if delay > 0:
            time.sleep(delay)
        if body.get("model") == fail_model:
            self.send_response(500)
            self.send_header("Content-Length", "9")
            self.end_headers()
            self.wfile.write(b"not found")
            return
        self.send_response(200)
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        if self.path == "/api/chat":
            lines = [
                {"message": {"content": reply}},
                {"message": {"content": ""}, "done": True, "prompt_eval_count": 42, "eval_count": 12},
            ]
            chunks = [json.dumps(item, ensure_ascii=False) + "\n" for item in lines]
        else:
            lines = [
                {"choices": [{"delta": {"content": reply}}]},
                {"choices": [], "usage": {"prompt_tokens": 42, "completion_tokens": 12}},
            ]
            chunks = [f"data: {json.dumps(item, ensure_ascii=False)}\n\n" for item in lines] + ["data: [DONE]\n\n"]
        for chunk in chunks:
            raw = chunk.encode("utf-8")
            self.wfile.write(f"{len(raw):x}\r\n".encode("ascii") + raw + b"\r\n")
        self.wfile.write(b"0\r\n\r\n")


class CompactionServerBase(RustServerCase):
    """Isolated server test base with stub official CLIs and fake local HTTP server (zero real calls)."""

    @classmethod
    def setUpClass(cls) -> None:
        super().setUpClass()
        tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.addClassCleanup(tmp.cleanup)
        cls.tmp = Path(tmp.name).resolve()
        cls.clients = cls.tmp / "clients"
        cls.fake_profile = cls.tmp / "profile"
        cls.fake_profile.mkdir()
        if not install_clients(cls.clients, ("claude", "agy")):
            raise unittest.SkipTest("There is no launcher for the simulated clients")
        cls.reset = (datetime.now(timezone.utc) + timedelta(hours=3)).strftime("%I%p").lstrip("0").lower()
        cls.local_server = ThreadingHTTPServer(("127.0.0.1", 0), CompactionLocalServer)
        threading.Thread(target=cls.local_server.serve_forever, daemon=True).start()
        cls.addClassCleanup(cls.local_server.server_close)
        cls.addClassCleanup(cls.local_server.shutdown)

    def local_models_config(self) -> list[dict]:
        port = self.local_server.server_address[1]
        return [
            {"name": "mine", "model": "m", "style": "ollama", "vision": False, "url": f"http://127.0.0.1:{port}"},
            {"name": "other", "model": "m2", "style": "openai", "vision": False, "url": f"http://127.0.0.1:{port}/v1"},
            {"name": "gone", "model": "not-served", "style": "ollama", "vision": False, "url": f"http://127.0.0.1:{port}"},
            {"name": "down", "model": "m", "style": "ollama", "vision": False, "url": "http://127.0.0.1:9"},
        ]

    def isolated_home(self, *, language: str = "en", allow_commercial: bool = True, **extra) -> Path:
        home = Path(tempfile.mkdtemp(dir=self.tmp))
        (home / "notes").mkdir()
        cfg = {
            "language": language,
            "quota_auto_s": 0,
            "allow_commercial": allow_commercial,
            "auto_commercial": False,
            "local_models": self.local_models_config(),
            "providers": {
                "claude": {"enabled": True, "data": ["public", "synthetic", "personal"]},
                "agy": {"enabled": True, "data": ["public", "synthetic", "personal"]},
                "agy-claude": {"enabled": True, "data": ["public", "synthetic", "personal"], "auto": False},
                "codex": {"enabled": False, "data": ["public", "synthetic", "personal"]},
                "mine": {"enabled": True, "data": ["public", "synthetic", "personal", "work"]},
                "other": {"enabled": True, "data": ["public", "synthetic", "personal", "work"]},
                "gone": {"enabled": True, "data": ["public", "synthetic", "personal", "work"]},
                "down": {"enabled": True, "data": ["public", "synthetic", "personal", "work"]},
            },
            **extra,
        }
        (home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")
        return home

    def start_isolated(self, home: Path, *, rust: bool = True, engine: str = sys.executable, **extra_env):
        system = [p for p in os.environ["PATH"].split(os.pathsep) if "system32" in p.lower()] if os.name == "nt" else ["/usr/bin", "/bin"]
        env = {
            "PATH": os.pathsep.join([str(self.clients), *system]),
            "USERPROFILE": str(self.fake_profile),
            "HOME": str(self.fake_profile),
            "CHORASTRA_BIN": str(RUST) if rust else "",
            "CHORASTRA_PYTHON": engine,
            "CHORASTRA_ENGINE": str(ROOT),
            "STUB_NOTES": str(home / "notes"),
            "STUB_RESET": self.reset,
            "STUB_REVIEW": "**VERDICT: PASS**",
            **extra_env,
        }
        # The clients are simulated: what tells that these tests run inside a real one stays out.
        markers = [name for name in os.environ if name.upper().startswith(("CLAUDE", "ANTIGRAVITY", "AGY", "CODEX")) and name not in extra_env]
        with patch.dict(os.environ, env):
            for name in markers:
                del os.environ[name]
            proc, url, _, token = start_ui_server(home)
        self.addCleanup(self.stop, proc)
        return proc, url, token


def _seed_turns(home: Path, project: str, session: str, n: int = 3, *, data: str = "synthetic", label: str = "DETAIL") -> list[str]:
    """Insert `n` completed turns with substantial text so compaction yields real token savings."""
    store = Store(home / "chorastra.db")
    ids = []
    for i in range(n):
        tid, (aid,) = store.create_task(
            "ask",
            f"{label} question {i} áéíóúñ 🎵 " + "word " * 110,
            [{"provider": "fake", "simulated": True}],
            meta={"project": project, "session": session, "data": data},
        )
        store.claim(aid)
        store.attempt_finish(aid, "succeeded", output=f"{label} answer {i} " + "examples " * 85)
        ids.append(tid)
    return ids


def _seed_draft(
    home: Path,
    project: str,
    session: str,
    *,
    covered: int = 3,
    budget: str = "normal",
    base: str | None = None,
    output: str = "<think>scratch</think>\nCompact summary of key decisions and identifiers.",
    target: int = 800,
    status: str = "completed",
    provider: str = "mine",
) -> str:
    """Create a stored compaction draft task directly in SQLite."""
    store = Store(home / "chorastra.db")
    turns = sessions.turnos_capas(store, project, session)
    fp = chat_compaction._fingerprint(turns[:covered])
    snap = {
        "project": project,
        "session": session,
        "base": base,
        "upto": turns[covered - 1]["id"],
        "covered": covered,
        "fingerprint": fp,
        "budget": budget,
        "target": target,
    }
    tid, (aid,) = store.create_task(
        "compaction",
        "Compact chat",
        [{"provider": provider, "model": "m", "simulated": True, "prompt_sha": "abc", "prompt_chars": 100}],
        meta={"compaction": snap},
    )
    store.claim(aid)
    store.attempt_finish(aid, "succeeded" if status == "completed" else "failed", output=output)
    return tid


def _compaction_tables(home: Path) -> dict[str, list[tuple]]:
    """Read compaction rows and compaction events from SQLite with normalized task IDs."""
    seen: dict[str, str] = {}

    def norm(value):
        if not isinstance(value, str):
            return value
        return re.sub(r"T-\d{8}-\d{6}-[0-9a-f]{6}", lambda m: seen.setdefault(m[0], f"<T{len(seen)}>"), value)

    with closing(sqlite3.connect(home / "chorastra.db")) as conn:
        comp = [
            tuple(norm(x) for x in row)
            for row in conn.execute("SELECT project, session, task_id FROM chat_compaction ORDER BY project, session").fetchall()
        ]
        events = [
            tuple(norm(x) for x in row)
            for row in conn.execute(
                "SELECT task_id, attempt_id, type, data FROM events "
                "WHERE type IN ('session.compacted', 'session.compaction_restored') ORDER BY seq"
            ).fetchall()
        ]
    return {"chat_compaction": comp, "events": events}


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestCompactionApplyRestore(RustServerCase):
    """Piece 1: `apply` and `restore` answered natively by Rust without the Python worker."""

    def _run_sequence(self, language: str, setup_fn, requests_fn) -> None:
        results = []
        db_states = []
        for is_rust in (False, True):
            home = self.home(language=language, quota_auto_s=0)
            ctx = setup_fn(home)
            _, url, token = self.start(home, rust=is_rust, engine=NO_ENGINE if is_rust else sys.executable)
            step_out = []
            for body in requests_fn(ctx):
                status, raw, _ = http_request(url, "/api/compaction", body=body, token=token, timeout=30)
                step_out.append((status, json.loads(raw)))
            results.append(step_out)
            db_states.append(_compaction_tables(home))
        self.assertEqual(results[1], results[0], f"Response mismatch ({language})")
        self.assertEqual(db_states[1], db_states[0], f"DB mismatch ({language})")

    def test_apply_chain_restore_and_rejections_en_es(self) -> None:
        for language in ("en", "es"):
            with self.subTest(language=language):
                def setup(home: Path) -> dict[str, str]:
                    _seed_turns(home, "demo", "Chat ñ", n=3)
                    d1 = _seed_draft(home, "demo", "Chat ñ", covered=3)
                    # Short chat where a 500-char draft is larger than the original turns -> compact_no_saving
                    store = Store(home / "chorastra.db")
                    for i in range(2):
                        tid, (aid,) = store.create_task(
                            "ask", f"short q {i}", [{"provider": "fake", "simulated": True}],
                            meta={"project": "demo", "session": "ShortNoSave", "data": "synthetic"},
                        )
                        store.claim(aid)
                        store.attempt_finish(aid, "succeeded", output=f"short a {i}")
                    d_huge = _seed_draft(home, "demo", "ShortNoSave", covered=2, output="x" * 500, target=600)
                    # Draft exceeding target -> _read returns None -> compact_stale
                    d_over = _seed_draft(home, "demo", "Chat ñ", covered=3, output="y" * 250, target=200)
                    # Draft with mismatched base
                    d_bad_base = _seed_draft(home, "demo", "Chat ñ", covered=3, base="T-other-base")
                    # Draft for another session
                    _seed_turns(home, "demo", "Other", n=3)
                    d_other = _seed_draft(home, "demo", "Other", covered=3)
                    # Chained draft on top of d1 after adding 2 more turns
                    _seed_turns(home, "demo", "Chat ñ", n=2, label="EXTRA")
                    d2 = _seed_draft(home, "demo", "Chat ñ", covered=5, base=d1, output="Updated summary covering all 5 turns.")
                    return {
                        "d1": d1,
                        "d2": d2,
                        "d_huge": d_huge,
                        "d_over": d_over,
                        "d_bad_base": d_bad_base,
                        "d_other": d_other,
                    }

                def reqs(ctx: dict[str, str]) -> list[dict]:
                    base = {"project": "demo", "session": "Chat ñ"}
                    return [
                        # Unconfirmed apply & restore (missing, false, string "true") -> 400 compact_confirm
                        {**base, "action": "apply", "task": ctx["d1"]},
                        {**base, "action": "apply", "task": ctx["d1"], "confirm": False},
                        {**base, "action": "apply", "task": ctx["d1"], "confirm": "true"},
                        {**base, "action": "restore", "confirm": False},
                        # Invalid / stale drafts -> 400 compact_stale
                        {**base, "action": "apply", "task": "T-missing", "confirm": True},
                        {**base, "action": "apply", "task": 123, "confirm": True},
                        {**base, "action": "apply", "task": ctx["d_over"], "confirm": True},
                        {**base, "action": "apply", "task": ctx["d_other"], "confirm": True},
                        {**base, "action": "apply", "task": ctx["d_bad_base"], "confirm": True},
                        # No token savings -> 400 compact_no_saving
                        {"project": "demo", "session": "ShortNoSave", "action": "apply", "task": ctx["d_huge"], "confirm": True},
                        # Cannot apply d2 before d1 is active (base mismatch) -> 400 compact_stale
                        {**base, "action": "apply", "task": ctx["d2"], "confirm": True},
                        # Apply d1 -> 200
                        {**base, "action": "apply", "task": ctx["d1"], "confirm": True},
                        # Re-applying d1 now fails base mismatch (active is d1, d1.base is None) -> 400 compact_stale
                        {**base, "action": "apply", "task": ctx["d1"], "confirm": True},
                        # Apply chained d2 (base == d1) -> 200
                        {**base, "action": "apply", "task": ctx["d2"], "confirm": True},
                        # Restore -> 200 (and restoring an already-restored chat still succeeds & logs event)
                        {**base, "action": "restore", "confirm": True},
                        {**base, "action": "restore", "confirm": True},
                    ]

                self._run_sequence(language, setup, reqs)


def _normalize_preview(payload: dict) -> dict:
    """Replace random ticket codes with a placeholder after checking their shape."""
    out = json.loads(json.dumps(payload))
    if "options" in out and isinstance(out["options"], list):
        for opt in out["options"]:
            opt["ticket"] = "<ticket>"
    if isinstance(out.get("draft"), dict) and isinstance(out["draft"].get("task"), str):
        out["draft"]["task"] = "<task>"
    return out


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestCompactionPreview(CompactionServerBase):
    """Piece 2: `preview` parity across budgets, provider states, edge cases, and 44 seeded random chats."""

    def _compare_preview_cases(self, cases: list[dict]) -> None:
        for idx, case in enumerate(cases):
            with self.subTest(case=idx, desc=case.get("desc", "")):
                responses = []
                rust_tickets: list[str] = []
                for is_rust in (False, True):
                    home = self.isolated_home(**case.get("config", {}))
                    if case.get("setup"):
                        case["setup"](home)
                    _, url, token = self.start_isolated(home, rust=is_rust, engine=NO_ENGINE if is_rust else sys.executable)
                    case_res = []
                    for req in case["requests"]:
                        status, raw, _ = http_request(url, "/api/compaction", body=req, token=token, timeout=30)
                        parsed = json.loads(raw)
                        if is_rust and status == 200 and isinstance(parsed.get("options"), list):
                            for opt in parsed["options"]:
                                ticket = opt["ticket"]
                                self.assertRegex(ticket, r"^[A-Za-z0-9_-]{32}$", f"Unexpected ticket format: {ticket}")
                                rust_tickets.append(ticket)
                        case_res.append((status, _normalize_preview(parsed)))
                    responses.append(case_res)
                self.assertEqual(responses[1], responses[0], f"Preview mismatch on case {idx}: {case.get('desc')}")
                self.assertEqual(len(rust_tickets), len(set(rust_tickets)), "Duplicate ticket issued by Rust")

    def test_preview_edge_cases_budgets_and_provider_eligibility(self) -> None:
        now = time.time()
        future = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now + 7200))

        def seed_rich(home: Path) -> None:
            _seed_turns(home, "demo", "Chat ñ", n=4, data="synthetic")
            # Add a failed turn and a rejected turn: both must be ignored by turnos_capas.
            store = Store(home / "chorastra.db")
            tid_f, (aid_f,) = store.create_task(
                "ask", "failed turn", [{"provider": "fake", "simulated": True}],
                meta={"project": "demo", "session": "Chat ñ", "data": "work"},
            )
            store.claim(aid_f)
            store.attempt_finish(aid_f, "failed", error="boom")
            tid_r, (aid_r,) = store.create_task(
                "ask", "rejected turn", [{"provider": "fake", "simulated": True}],
                meta={"project": "demo", "session": "Chat ñ", "data": "work", "verdict": "rechazada"},
            )
            store.claim(aid_r)
            store.attempt_finish(aid_r, "succeeded", output="ignored")
            # Seed fresh Claude quota, Agy confirmed account + quota + historical fixed cost.
            with store.tx() as c:
                c.execute(
                    "INSERT INTO quota_obs(provider,window,unit,remaining,resets_at,state,source,observed_at) VALUES(?,?,?,?,?,?,?,?)",
                    ("claude", "Claude / Five Hour Limit Remaining", "%", 80.0, future, "available", "claude /usage", now - 30),
                )
                c.execute(
                    "INSERT INTO accounts(provider,label,fingerprint,confirmed,source,observed_at) VALUES('agy','main','fp',1,'test',?)",
                    (now - 600,),
                )
                c.execute(
                    "INSERT INTO quota_obs(provider,window,unit,remaining,resets_at,state,source,observed_at) VALUES(?,?,?,?,?,?,?,?)",
                    ("agy", "Gemini Models / Weekly Limit Remaining", "%", 65.0, future, "available", "agy usage", now - 30),
                )
                c.execute(
                    "INSERT INTO quota_obs(provider,window,unit,remaining,resets_at,state,source,observed_at) VALUES(?,?,?,?,?,?,?,?)",
                    ("agy", "Claude and GPT models / Weekly Limit Remaining", "%", 3.0, future, "available", "agy usage", now - 30),
                )
                for k in range(3):
                    c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,'ask','x','completed',1,1,'{}')", (f"T-fc{k}",))
                    c.execute(
                        "INSERT INTO attempts(id,task_id,provider,status,simulated,prompt_chars,started_at,ended_at,usage) VALUES(?,?,'claude','succeeded',0,40,?,?,'{\"input_total\": 2600}')",
                        (f"A-fc{k}", f"T-fc{k}", 1_798_000_000.0 + k, 1_798_000_005.0 + k),
                    )

        def seed_long_and_active(home: Path) -> None:
            # > 18,000 chars so agy caps at 18,000 while claude/mine cover more turns.
            store = Store(home / "chorastra.db")
            for i in range(6):
                tid, (aid,) = store.create_task(
                    "ask",
                    f"Long turn {i} áéíóúñ 🎵 " + "alpha " * 450,
                    [{"provider": "fake", "simulated": True}],
                    meta={"project": "demo", "session": "Long", "data": "personal"},
                )
                store.claim(aid)
                store.attempt_finish(aid, "succeeded", output=f"Long reply {i} " + "beta " * 450)
            d1 = _seed_draft(home, "demo", "Long", covered=2, output="Initial active compaction of first two long turns.")
            with store.tx() as c:
                c.execute("INSERT INTO chat_compaction VALUES('demo', 'Long', ?)", (d1,))
            _seed_draft(home, "demo", "Long", covered=4, base=d1, output="Recent draft covering four long turns.")

        def seed_work_and_stale(home: Path) -> None:
            _seed_turns(home, "demo", "WorkChat", n=3, data="work")
            with Store(home / "chorastra.db").tx() as c:
                # Stale Claude reading (>15 min) + unconfirmed Agy account
                c.execute(
                    "INSERT INTO quota_obs(provider,window,unit,remaining,resets_at,state,source,observed_at) VALUES(?,?,?,?,?,?,?,?)",
                    ("claude", "Claude / Five Hour Limit Remaining", "%", 90.0, future, "available", "claude /usage", now - 1200),
                )
                c.execute(
                    "INSERT INTO accounts(provider,label,fingerprint,confirmed,source,observed_at) VALUES('agy','main','fp',0,'test',?)",
                    (now - 600,),
                )

        self._compare_preview_cases([
            {
                "desc": "empty chat and 1-turn chat plus invalid budgets",
                "setup": lambda h: _seed_turns(h, "demo", "One", n=1),
                "requests": [
                    {"project": "demo", "session": "Empty", "action": "preview"},
                    {"project": "demo", "session": "One", "action": "preview"},
                    {"project": "demo", "session": "One", "action": "preview", "budget": "economic"},
                    {"project": "demo", "session": "One", "action": "preview", "budget": "invalid"},
                    {"project": "demo", "session": "One", "action": "preview", "budget": 42},
                ],
            },
            {
                "desc": "all three budgets, preferred summarizer, fresh claude, agy in reserve on agy-claude",
                "config": {"language": "es", "session_summarizer": "other"},
                "setup": seed_rich,
                "requests": [
                    {"project": "demo", "session": "Chat ñ", "action": "preview", "budget": "economico"},
                    {"project": "demo", "session": "Chat ñ", "action": "preview", "budget": "normal"},
                    {"project": "demo", "session": "Chat ñ", "action": "preview", "budget": "profundo"},
                ],
            },
            {
                "desc": "long chat >18k with active compaction + recent draft",
                "config": {"allow_commercial": True},
                "setup": seed_long_and_active,
                "requests": [{"project": "demo", "session": "Long", "action": "preview"}],
            },
            {
                "desc": "work data blocks paid providers; stale claude & unconfirmed agy blocked",
                "config": {"allow_commercial": True},
                "setup": seed_work_and_stale,
                "requests": [{"project": "demo", "session": "WorkChat", "action": "preview"}],
            },
            {
                "desc": "allow_commercial=False leaves only ready local models",
                "config": {"allow_commercial": False},
                "setup": seed_rich,
                "requests": [{"project": "demo", "session": "Chat ñ", "action": "preview"}],
            },
        ])

    def test_preview_44_seeded_random_chats_match_python(self) -> None:
        rng = random.Random(20261229)
        now = time.time()
        future = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now + 7200))
        words = ("quota", "billing", "margin", "año", "piñata", "🎵", "cache", "window", "token", "summary", "branch")

        # Share two servers (one Python, one Rust NO_ENGINE) across 44 distinct random chats per config bucket -> fast!
        buckets = [
            {"language": "en", "allow_commercial": True, "session_summarizer": "other"},
            {"language": "es", "allow_commercial": False},
        ]
        total_chats = 0
        for b_idx, cfg in enumerate(buckets):
            chat_specs = []
            for c_idx in range(22):
                total_chats += 1
                proj = rng.choice(("demo", "web", "jardín"))
                sess = f"rand-{b_idx}-{c_idx}"
                n_turns = rng.choice((0, 1, 2, 3, 4, 5, 7, 9))
                turn_rows = []
                for t in range(n_turns):
                    size = rng.choice((10, 80, 180, 320))
                    q = f"Q{t} " + " ".join(rng.choices(words, k=size))
                    a = f"A{t} " + " ".join(rng.choices(words, k=size))
                    data = rng.choice(("public", "synthetic", "personal", "work"))
                    status = rng.choice(("succeeded",) * 7 + ("failed",))
                    verdict = "rechazada" if rng.random() < 0.12 else None
                    turn_rows.append((q, a, data, status, verdict))
                budget = rng.choice(("economico", "normal", "profundo"))
                with_active = rng.random() < 0.3
                with_draft = rng.random() < 0.3
                chat_specs.append((proj, sess, turn_rows, budget, with_active, with_draft))

            def populate(home: Path, specs=chat_specs, b_idx=b_idx) -> None:
                store = Store(home / "chorastra.db")
                with store.tx() as c:
                    # Vary quota states per bucket
                    c.execute(
                        "INSERT INTO quota_obs(provider,window,unit,remaining,resets_at,state,source,observed_at) VALUES(?,?,?,?,?,?,?,?)",
                        ("claude", "Claude / Five Hour Limit Remaining", "%", 50.0 if b_idx == 0 else 4.0, future, "available", "claude /usage", now - 20),
                    )
                    c.execute(
                        "INSERT INTO accounts(provider,label,fingerprint,confirmed,source,observed_at) VALUES('agy','main','fp',1,'test',?)",
                        (now - 500,),
                    )
                    c.execute(
                        "INSERT INTO quota_obs(provider,window,unit,remaining,resets_at,state,source,observed_at) VALUES(?,?,?,?,?,?,?,?)",
                        ("agy", "Gemini Models / Weekly Limit Remaining", "%", 70.0, future, "available", "agy usage", now - 20),
                    )
                for proj, sess, turn_rows, budget, with_active, with_draft in specs:
                    for q, a, data, status, verdict in turn_rows:
                        meta = {"project": proj, "session": sess, "data": data}
                        if verdict:
                            meta["verdict"] = verdict
                        tid, (aid,) = store.create_task("ask", q, [{"provider": "fake", "simulated": True}], meta=meta)
                        store.claim(aid)
                        store.attempt_finish(aid, status, output=a if status == "succeeded" else "", error="" if status == "succeeded" else "err")
                    good = sessions.turnos_capas(store, proj, sess)
                    base_id = None
                    if with_active and len(good) >= 2:
                        base_id = _seed_draft(home, proj, sess, covered=2, budget=budget, output="Seeded active summary.")
                        with store.tx() as c:
                            c.execute("INSERT INTO chat_compaction VALUES(?, ?, ?)", (proj, sess, base_id))
                    if with_draft and len(good) >= (3 if base_id else 2):
                        cov = min(len(good), 4 if base_id else 2)
                        _seed_draft(home, proj, sess, covered=cov, budget=budget, base=base_id, output="Seeded recent draft.")

            results = []
            for is_rust in (False, True):
                home = self.isolated_home(**cfg)
                populate(home)
                _, url, token = self.start_isolated(home, rust=is_rust, engine=NO_ENGINE if is_rust else sys.executable)
                out = []
                for proj, sess, _, budget, _, _ in chat_specs:
                    status, raw, _ = http_request(
                        url, "/api/compaction",
                        body={"project": proj, "session": sess, "action": "preview", "budget": budget},
                        token=token, timeout=30,
                    )
                    out.append((status, _normalize_preview(json.loads(raw))))
                results.append(out)
            for idx, (py_res, rs_res) in enumerate(zip(results[0], results[1], strict=True)):
                with self.subTest(bucket=b_idx, chat=idx):
                    self.assertEqual(rs_res, py_res)

        self.assertGreaterEqual(total_chats, 40)


def _fresh_claude_quota(home: Path) -> None:
    now = time.time()
    future = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now + 7200))
    with Store(home / "chorastra.db").tx() as c:
        c.execute(
            "INSERT INTO quota_obs(provider,window,unit,remaining,resets_at,state,source,observed_at) VALUES(?,?,?,?,?,?,?,?)",
            ("claude", "Claude / Five Hour Limit Remaining", "%", 80.0, future, "available", "claude /usage", now - 20),
        )
        for k in range(3):
            c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,'ask','x','completed',1,1,'{}')", (f"T-fc{k}",))
            c.execute(
                "INSERT INTO attempts(id,task_id,provider,status,simulated,prompt_chars,started_at,ended_at,usage) VALUES(?,?,'claude','succeeded',0,40,?,?,'{\"input_total\": 2600}')",
                (f"A-fc{k}", f"T-fc{k}", 1_798_000_000.0 + k, 1_798_000_005.0 + k),
            )


def _ask_notes(home: Path) -> list[dict]:
    notes = [json.loads(p.read_text(encoding="utf-8")) for p in sorted((home / "notes").iterdir())]
    return [n for n in notes if n.get("kind") == "ask"]


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestCompactionGenerate(CompactionServerBase):
    """Piece 3: `generate` end-to-end journey, rejections, concurrency, and ticket ownership."""

    def setUp(self) -> None:
        super().setUp()
        with CompactionLocalServer.lock:
            CompactionLocalServer.calls.clear()
            CompactionLocalServer.reply_text = "Short verified summary of the chat objective, decisions, and next steps."
            CompactionLocalServer.reply_delay_s = 0.0

    def _ask_cli(self, home: Path, is_rust: bool, project: str, session: str, prompt: str, provider: str = "mine") -> dict:
        system = [p for p in os.environ["PATH"].split(os.pathsep) if "system32" in p.lower()] if os.name == "nt" else ["/usr/bin", "/bin"]
        env = {
            **{k: v for k, v in os.environ.items() if not k.upper().startswith(("CLAUDE", "ANTIGRAVITY", "AGY", "CHORASTRA", "ORQ"))},
            "PATH": os.pathsep.join([str(self.clients), *system]),
            "USERPROFILE": str(self.fake_profile),
            "HOME": str(self.fake_profile),
            "CHORASTRA_HOME": str(home),
            "PYTHONPATH": str(ROOT),
            "CHORASTRA_PYTHON": NO_ENGINE if is_rust else sys.executable,
            "STUB_NOTES": str(home / "notes"),
            "STUB_RESET": self.reset,
            "STUB_REVIEW": "**VERDICT: PASS**",
        }
        cmd = [str(RUST)] if is_rust else list(PYTHON)
        proc = subprocess.run(
            [*cmd, "ask", prompt, "-p", provider, "--project", project, "--session", session],
            cwd=ROOT, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=60,
        )
        self.assertEqual(proc.returncode, 0, f"ask failed (rust={is_rust}):\n{proc.stderr}")
        row = Store(home / "chorastra.db").query(
            "SELECT meta FROM tasks WHERE objective=? ORDER BY created_at DESC LIMIT 1", (prompt,)
        )[0]
        return json.loads(row["meta"])

    def test_full_journey_preview_generate_apply_ask_restore_parity(self) -> None:
        for language, provider in (("en", "mine"), ("es", "claude")):
            with self.subTest(language=language, provider=provider):
                journeys = []
                dbs = []
                for is_rust in (False, True):
                    home = self.isolated_home(language=language, allow_commercial=True)
                    _seed_turns(home, "demo", "Journey ñ", n=3, data="synthetic", label="ARCHIVED DETAIL")
                    if provider == "claude":
                        _fresh_claude_quota(home)
                    _, url, token = self.start_isolated(home, rust=is_rust, engine=NO_ENGINE if is_rust else sys.executable)

                    # 1. Preview
                    st, raw, _ = http_request(
                        url, "/api/compaction",
                        body={"project": "demo", "session": "Journey ñ", "action": "preview"},
                        token=token, timeout=30,
                    )
                    self.assertEqual(st, 200, raw)
                    prev = json.loads(raw)
                    opt = next(o for o in prev["options"] if o["provider"] == provider)

                    # 2. Generate
                    with CompactionLocalServer.lock:
                        before_local = len(CompactionLocalServer.calls)
                    st, raw, _ = http_request(
                        url, "/api/compaction",
                        body={"project": "demo", "session": "Journey ñ", "action": "generate", "ticket": opt["ticket"], "confirm": True},
                        token=token, timeout=30,
                    )
                    self.assertEqual(st, 200, raw)
                    draft = json.loads(raw)
                    self.assertGreater(draft["savings"]["saved"], 0)
                    if provider == "mine":
                        with CompactionLocalServer.lock:
                            self.assertEqual(len(CompactionLocalServer.calls) - before_local, 1)
                    else:
                        self.assertEqual(len(_ask_notes(home)), 1)

                    # 3. Preview shows recent draft; then apply
                    st, raw, _ = http_request(
                        url, "/api/compaction",
                        body={"project": "demo", "session": "Journey ñ", "action": "preview"},
                        token=token, timeout=30,
                    )
                    self.assertEqual(st, 200)
                    self.assertEqual(json.loads(raw)["draft"]["text"], draft["text"])

                    st, raw, _ = http_request(
                        url, "/api/compaction",
                        body={"project": "demo", "session": "Journey ñ", "action": "apply", "task": draft["task"], "confirm": True},
                        token=token, timeout=30,
                    )
                    self.assertEqual((st, json.loads(raw)), (200, {"applied": True}))

                    # 4. Ask a new question -> sent prompt carries summary & fresh turn, omits archived turns!
                    _seed_turns(home, "demo", "Journey ñ", n=1, data="synthetic", label="FRESH TURN")
                    with CompactionLocalServer.lock:
                        CompactionLocalServer.reply_text = "Regular follow-up answer."
                    meta_compacted = self._ask_cli(home, is_rust, "demo", "Journey ñ", "Next follow-up", provider="mine")
                    self.assertIn("## Session summary", meta_compacted["prompt"])
                    self.assertIn(draft["text"], meta_compacted["prompt"])
                    self.assertIn("FRESH TURN", meta_compacted["prompt"])
                    self.assertNotIn("ARCHIVED DETAIL", meta_compacted["prompt"])
                    self.assertGreater(meta_compacted["session_history"]["compaction"]["saved"], 0)

                    # 5. Restore -> ask again -> archived turns are back and summary is gone!
                    st, raw, _ = http_request(
                        url, "/api/compaction",
                        body={"project": "demo", "session": "Journey ñ", "action": "restore", "confirm": True},
                        token=token, timeout=30,
                    )
                    self.assertEqual((st, json.loads(raw)), (200, {"restored": True}))

                    meta_restored = self._ask_cli(home, is_rust, "demo", "Journey ñ", "After restore", provider="mine")
                    self.assertIn("ARCHIVED DETAIL", meta_restored["prompt"])
                    self.assertNotIn("## Session summary", meta_restored["prompt"])
                    self.assertNotIn(draft["text"], meta_restored["prompt"])
                    with CompactionLocalServer.lock:
                        CompactionLocalServer.reply_text = "Short verified summary of the chat objective, decisions, and next steps."

                    journeys.append((
                        _normalize_preview(prev),
                        {**draft, "task": "<task>"},
                        meta_compacted["prompt"],
                        meta_compacted["session_history"]["compaction"],
                        meta_restored["prompt"],
                    ))
                    dbs.append(_compaction_tables(home))

                self.assertEqual(journeys[1], journeys[0])
                self.assertEqual(dbs[1], dbs[0])

    def test_paid_failure_and_oversized_summary_no_retry_no_fallback(self) -> None:
        # 1. Paid refusal on claude: 400 compact_failed, exactly 1 claude call, 0 local calls, ticket spent.
        for language in ("en", "es"):
            with self.subTest(language=language):
                home = self.isolated_home(language=language, allow_commercial=True)
                _seed_turns(home, "demo", "FailPaid", n=3, data="synthetic")
                _fresh_claude_quota(home)
                _, url, token = self.start_isolated(home, rust=True, engine=NO_ENGINE, STUB_MODE="denied")
                _, raw, _ = http_request(
                    url, "/api/compaction",
                    body={"project": "demo", "session": "FailPaid", "action": "preview"},
                    token=token, timeout=30,
                )
                ticket = next(o["ticket"] for o in json.loads(raw)["options"] if o["provider"] == "claude")
                with CompactionLocalServer.lock:
                    CompactionLocalServer.calls.clear()
                st, raw, _ = http_request(
                    url, "/api/compaction",
                    body={"project": "demo", "session": "FailPaid", "action": "generate", "ticket": ticket, "confirm": True},
                    token=token, timeout=30,
                )
                self.assertEqual(st, 400)
                self.assertEqual(json.loads(raw)["error"], messages.catalog(language)["compact_failed"])
                self.assertEqual(len(_ask_notes(home)), 1, "Must never retry a failed compaction call")
                with CompactionLocalServer.lock:
                    self.assertEqual(len(CompactionLocalServer.calls), 0, "Must never fall back to local model")
                # Reusing the consumed ticket returns compact_stale with 0 extra calls.
                st2, raw2, _ = http_request(
                    url, "/api/compaction",
                    body={"project": "demo", "session": "FailPaid", "action": "generate", "ticket": ticket, "confirm": True},
                    token=token, timeout=30,
                )
                self.assertEqual(st2, 400)
                self.assertEqual(json.loads(raw2)["error"], messages.catalog(language)["compact_stale"])
                self.assertEqual(len(_ask_notes(home)), 1)

        # 2. Oversized local summary (> target) -> 400 compact_failed, exactly 1 call, chat_compaction untouched.
        home = self.isolated_home(language="en", allow_commercial=False)
        _seed_turns(home, "demo", "OverSize", n=3, data="synthetic")
        _, url, token = self.start_isolated(home, rust=True, engine=NO_ENGINE)
        _, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "OverSize", "action": "preview"},
            token=token, timeout=30,
        )
        ticket = next(o["ticket"] for o in json.loads(raw)["options"] if o["provider"] == "mine")
        with CompactionLocalServer.lock:
            CompactionLocalServer.calls.clear()
            CompactionLocalServer.reply_text = "z" * 4000
        st, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "OverSize", "action": "generate", "ticket": ticket, "confirm": True},
            token=token, timeout=30,
        )
        self.assertEqual(st, 400)
        self.assertEqual(json.loads(raw)["error"], messages.catalog("en")["compact_failed"])
        with CompactionLocalServer.lock:
            self.assertEqual(len(CompactionLocalServer.calls), 1)

    def test_a_summary_is_never_asked_from_inside_the_same_client(self) -> None:
        for language in ("en", "es"):
            with self.subTest(language=language):
                home = self.isolated_home(language=language, allow_commercial=True)
                _seed_turns(home, "demo", "Inside", n=3, data="synthetic")
                _fresh_claude_quota(home)
                _, url, token = self.start_isolated(home, rust=True, engine=NO_ENGINE, CLAUDECODE="1")
                chat = {"project": "demo", "session": "Inside"}
                _, raw, _ = http_request(url, "/api/compaction", body={**chat, "action": "preview"}, token=token, timeout=30)
                ticket = next(o["ticket"] for o in json.loads(raw)["options"] if o["provider"] == "claude")
                status, raw, _ = http_request(
                    url, "/api/compaction", body={**chat, "action": "generate", "ticket": ticket, "confirm": True}, token=token, timeout=30)
                self.assertEqual((status, json.loads(raw)["error"]), (400, messages.catalog(language)["err_self_call"].format(name="claude")))
                self.assertEqual(_ask_notes(home), [])

    def test_all_rejections_make_zero_model_calls(self) -> None:
        home = self.isolated_home(language="en", allow_commercial=True)
        _seed_turns(home, "demo", "Rej", n=3, data="synthetic")
        _fresh_claude_quota(home)
        _, url, token = self.start_isolated(home, rust=True, engine=NO_ENGINE)

        def get_ticket(provider: str = "mine") -> str:
            st, raw, _ = http_request(
                url, "/api/compaction",
                body={"project": "demo", "session": "Rej", "action": "preview"},
                token=token, timeout=30,
            )
            self.assertEqual(st, 200, raw)
            return next(o["ticket"] for o in json.loads(raw)["options"] if o["provider"] == provider)

        with CompactionLocalServer.lock:
            CompactionLocalServer.calls.clear()

        # 1. Unconfirmed (missing, false, "true") -> 400 compact_confirm, 0 calls
        t_unconf = get_ticket("mine")
        for extra in ({}, {"confirm": False}, {"confirm": "true"}):
            st, raw, _ = http_request(
                url, "/api/compaction",
                body={"project": "demo", "session": "Rej", "action": "generate", "ticket": t_unconf, **extra},
                token=token, timeout=30,
            )
            self.assertEqual((st, json.loads(raw)["error"]), (400, messages.catalog("en")["compact_confirm"]))

        # 2. Invented ticket with NO_ENGINE -> handed to Python (503) without touching anything, 0 calls
        st, _, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "Rej", "action": "generate", "ticket": "invented-unknown-ticket", "confirm": True},
            token=token, timeout=30,
        )
        self.assertEqual(st, 503)

        # 3. Non-string ticket -> 400 compact_stale, 0 calls
        st, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "Rej", "action": "generate", "ticket": 999, "confirm": True},
            token=token, timeout=30,
        )
        self.assertEqual((st, json.loads(raw)["error"]), (400, messages.catalog("en")["compact_stale"]))

        # 4. Wrong project / wrong session -> 400 compact_stale AND consumes the ticket, 0 calls
        t_wrong = get_ticket("mine")
        st, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "OtherSession", "action": "generate", "ticket": t_wrong, "confirm": True},
            token=token, timeout=30,
        )
        self.assertEqual((st, json.loads(raw)["error"]), (400, messages.catalog("en")["compact_stale"]))
        # Now trying the SAME ticket on the original session ALSO fails (was consumed!)
        st, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "Rej", "action": "generate", "ticket": t_wrong, "confirm": True},
            token=token, timeout=30,
        )
        self.assertEqual((st, json.loads(raw)["error"]), (400, messages.catalog("en")["compact_stale"]))

        # 5. Cost estimate changes between preview & generate -> 400 compact_stale, 0 calls
        t_cost = get_ticket("claude")
        with Store(home / "chorastra.db").tx() as c:
            for k in range(5):
                c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,'ask','x','completed',1,1,'{}')", (f"T-shift{k}",))
                c.execute(
                    "INSERT INTO attempts(id,task_id,provider,status,simulated,prompt_chars,started_at,ended_at,usage) VALUES(?,?,'claude','succeeded',0,40,?,?,'{\"input_total\": 9900}')",
                    (f"A-shift{k}", f"T-shift{k}", 1_798_001_000.0 + k, 1_798_001_005.0 + k),
                )
        st, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "Rej", "action": "generate", "ticket": t_cost, "confirm": True},
            token=token, timeout=30,
        )
        self.assertEqual((st, json.loads(raw)["error"]), (400, messages.catalog("en")["compact_stale"]))

        # 5b. A spending limit that cannot be read never lets a paid call out
        cfg = json.loads((home / "config.json").read_text(encoding="utf-8"))
        (home / "config.json").write_text(json.dumps({**cfg, "burst_window_s": "soon"}), encoding="utf-8")
        st, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "Rej", "action": "generate", "ticket": get_ticket("claude"), "confirm": True},
            token=token, timeout=30,
        )
        self.assertEqual(st, 400, raw)
        self.assertIn(messages.catalog("en")["cli_quota_word"], json.loads(raw)["error"])
        (home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")

        # 6. Provider disabled between preview & generate (allow_commercial flipped to False) -> 400 compact_stale, 0 calls
        t_policy = get_ticket("claude")
        cfg = json.loads((home / "config.json").read_text(encoding="utf-8"))
        cfg["allow_commercial"] = False
        (home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")
        st, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "Rej", "action": "generate", "ticket": t_policy, "confirm": True},
            token=token, timeout=30,
        )
        self.assertEqual((st, json.loads(raw)["error"]), (400, messages.catalog("en")["compact_stale"]))

        # 7. Same-length in-place history edit (cost_prompt unchanged, fingerprint changed!) -> 400 compact_stale, 0 calls
        t_fp = get_ticket("mine")
        with Store(home / "chorastra.db").tx() as c:
            c.execute("UPDATE tasks SET objective = replace(objective, 'DETAIL', 'EDITED') WHERE objective LIKE '%DETAIL%'")
        st, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "Rej", "action": "generate", "ticket": t_fp, "confirm": True},
            token=token, timeout=30,
        )
        self.assertEqual((st, json.loads(raw)["error"]), (400, messages.catalog("en")["compact_stale"]))

        # 8. Chat changed between preview & generate (new turn added) -> 400 compact_stale, 0 calls
        t_chat = get_ticket("mine")
        _seed_turns(home, "demo", "Rej", n=1, data="work", label="NEW")
        st, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "Rej", "action": "generate", "ticket": t_chat, "confirm": True},
            token=token, timeout=30,
        )
        self.assertEqual((st, json.loads(raw)["error"]), (400, messages.catalog("en")["compact_stale"]))

        # ZERO calls made across ALL rejections above!
        with CompactionLocalServer.lock:
            self.assertEqual(len(CompactionLocalServer.calls), 0, "Rejections must make 0 local calls")
        self.assertEqual(len(_ask_notes(home)), 0, "Rejections must make 0 paid CLI calls")
        self.assertEqual(Store(home / "chorastra.db").query("SELECT id FROM tasks WHERE kind='compaction'"), [])

    def test_concurrent_same_ticket_and_two_simultaneous_generates(self) -> None:
        home = self.isolated_home(language="en", allow_commercial=False)
        _seed_turns(home, "demo", "Race", n=3, data="synthetic")
        _, url, token = self.start_isolated(home, rust=True, engine=NO_ENGINE)

        # Case 1: Two simultaneous `generate` with the SAME ticket -> 1 succeeds, 1 gets compact_stale, exactly 1 call!
        _, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "Race", "action": "preview"},
            token=token, timeout=30,
        )
        same_ticket = next(o["ticket"] for o in json.loads(raw)["options"] if o["provider"] == "mine")
        with CompactionLocalServer.lock:
            CompactionLocalServer.calls.clear()
            CompactionLocalServer.reply_delay_s = 0.45

        barrier = threading.Barrier(2)

        def hit(ticket: str) -> tuple[int, dict]:
            barrier.wait(timeout=10)
            st, body, _ = http_request(
                url, "/api/compaction",
                body={"project": "demo", "session": "Race", "action": "generate", "ticket": ticket, "confirm": True},
                token=token, timeout=30,
            )
            return st, json.loads(body)

        with ThreadPoolExecutor(2) as pool:
            res_same = list(pool.map(hit, [same_ticket, same_ticket]))
        statuses = sorted(st for st, _ in res_same)
        self.assertEqual(statuses, [200, 400], res_same)
        err_same = next(body["error"] for st, body in res_same if st == 400)
        self.assertEqual(err_same, messages.catalog("en")["compact_stale"])
        with CompactionLocalServer.lock:
            self.assertEqual(len(CompactionLocalServer.calls), 1, "Same ticket must only send once")

        # Case 2: Two simultaneous `generate` with DIFFERENT valid tickets + a wrong-chat ticket while busy
        # -> 1 succeeds (200), 1 gets compact_busy, wrong-chat gets compact_stale (checked before busy lock!), exactly 1 call!
        _, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "Race", "action": "preview"},
            token=token, timeout=30,
        )
        opts = json.loads(raw)["options"]
        t1 = next(o["ticket"] for o in opts if o["provider"] == "mine")
        t2 = next(o["ticket"] for o in opts if o["provider"] == "other")
        _, raw_w, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "Race", "action": "preview"},
            token=token, timeout=30,
        )
        t_wrong_busy = next(o["ticket"] for o in json.loads(raw_w)["options"] if o["provider"] == "mine")
        with CompactionLocalServer.lock:
            CompactionLocalServer.calls.clear()
            CompactionLocalServer.reply_delay_s = 0.65

        barrier = threading.Barrier(2)

        def hit_wrong_while_busy() -> tuple[int, dict]:
            time.sleep(0.15)
            st, body, _ = http_request(
                url, "/api/compaction",
                body={"project": "demo", "session": "WrongWhileBusy", "action": "generate", "ticket": t_wrong_busy, "confirm": True},
                token=token, timeout=30,
            )
            return st, json.loads(body)

        with ThreadPoolExecutor(3) as pool:
            f1 = pool.submit(hit, t1)
            f2 = pool.submit(hit, t2)
            fw = pool.submit(hit_wrong_while_busy)
            res_busy = [f1.result(), f2.result()]
            st_w, body_w = fw.result()
        statuses = sorted(st for st, _ in res_busy)
        self.assertEqual(statuses, [200, 400], res_busy)
        err_busy = next(body["error"] for st, body in res_busy if st == 400)
        self.assertEqual(err_busy, messages.catalog("en")["compact_busy"])
        self.assertEqual((st_w, body_w["error"]), (400, messages.catalog("en")["compact_stale"]))
        with CompactionLocalServer.lock:
            self.assertEqual(len(CompactionLocalServer.calls), 1, "Server must allow only one compaction at a time")

    def test_python_issued_ticket_and_invented_ticket_handoff_through_rust_server(self) -> None:
        home = self.isolated_home(language="en", allow_commercial=False)
        _seed_turns(home, "demo", "星", n=3, data="synthetic")
        server = self.start_isolated(home, rust=True, engine=sys.executable)
        self.wait_until_ready(server)
        _, url, token = server

        # Invented ticket forwarded cleanly to Python -> 400 compact_stale, 0 calls
        with CompactionLocalServer.lock:
            CompactionLocalServer.calls.clear()
        st, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "星", "action": "generate", "ticket": "invented-ticket", "confirm": True},
            token=token, timeout=30,
        )
        self.assertEqual((st, json.loads(raw)["error"]), (400, messages.catalog("en")["compact_stale"]))
        with CompactionLocalServer.lock:
            self.assertEqual(len(CompactionLocalServer.calls), 0)

        # Non-Latin session name hands preview to Python -> Python issues ticket -> Rust hands generate to Python -> 200!
        st, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "星", "action": "preview"},
            token=token, timeout=30,
        )
        self.assertEqual(st, 200, raw)
        py_ticket = next(o["ticket"] for o in json.loads(raw)["options"] if o["provider"] == "mine")
        st, raw, _ = http_request(
            url, "/api/compaction",
            body={"project": "demo", "session": "星", "action": "generate", "ticket": py_ticket, "confirm": True},
            token=token, timeout=30,
        )
        self.assertEqual(st, 200, raw)
        self.assertGreater(json.loads(raw)["savings"]["saved"], 0)
        with CompactionLocalServer.lock:
            self.assertEqual(len(CompactionLocalServer.calls), 1)


if __name__ == "__main__":
    unittest.main()
