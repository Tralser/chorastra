"""Parity and safety tests for `POST /api/compaction` (`apply`, `restore`, `preview`, `generate`).

All official clients and local model servers are simulated using stub executables and a local test HTTP server.
"""
from __future__ import annotations

import json
import re
import sqlite3
import sys
import unittest
from contextlib import closing
from pathlib import Path

from chorastra import chat_compaction, sessions
from chorastra.store import Store
from tests.blackbox._harness import http_request
from tests.test_rust_parity import RUST
from tests.test_rust_server import NO_ENGINE, RustServerCase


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
                    # Draft whose summary is huge (exceeds savings -> compact_no_saving)
                    d_huge = _seed_draft(home, "demo", "Chat ñ", covered=3, output="x" * 2900, target=3000)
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
                        {**base, "action": "apply", "task": ctx["d_huge"], "confirm": True},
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


if __name__ == "__main__":
    unittest.main()
