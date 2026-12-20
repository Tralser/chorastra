"""Tests for live composer cost estimation (/api/context) and Council follow-up actions (/api/compare, follow)."""
from __future__ import annotations

import contextlib
import io
import json
import os
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from unittest.mock import patch

from chorastra import cli, local_models, provider_setup, ui
from chorastra.store import Store


def _seed_fixed_cost(store: Store, provider: str, input_total: int = 3000, prompt_chars: int = 400):
    """Seed two real (non-simulated) completed attempts after LEAN_SINCE so fixed_cost() measures them."""
    now = time.time() + 10
    for idx in range(2):
        tid, aids = store.create_task("ask", f"q{idx}", [{
            "provider": provider, "model": "sonnet", "simulated": False,
            "prompt_sha": f"sha{idx}", "prompt_chars": prompt_chars,
        }], meta={"data": "personal"})
        with store.tx() as c:
            c.execute(
                "UPDATE attempts SET status='succeeded', started_at=?, ended_at=?, duration_s=1.5, usage=?, output='ok' WHERE id=?",
                (now + idx, now + idx + 1.5, json.dumps({"input_total": input_total, "output": 50}), aids[0]),
            )
            c.execute("UPDATE tasks SET status='completed', updated_at=? WHERE id=?", (now + idx + 1.5, tid))


def _seed_council_task(store: Store, project: str = "demo", session: str = "2026-12-18 10:00") -> str:
    now = time.time()
    tid, aids = store.create_task(
        "council",
        "Compare two designs",
        [
            {"provider": "claude", "model": "sonnet", "simulated": True, "prompt_sha": "s1", "prompt_chars": 120},
            {"provider": "codex", "model": "gpt-5", "simulated": True, "prompt_sha": "s1", "prompt_chars": 120},
        ],
        meta={"data": "personal", "project": project, "session": session, "prompt": "Compare two designs"},
    )
    out_a = "Use chorastra/ui.py:10-20 and chorastra/cli.py:45 for clean routing."
    out_b = "Use chorastra/ui.py:10-20 and chorastra/stages.py:32 for comparison."
    with store.tx() as c:
        c.execute(
            "UPDATE attempts SET status='succeeded', started_at=?, ended_at=?, duration_s=2.1, usage=?, output=? WHERE id=?",
            (now, now + 2.1, json.dumps({"input_total": 3100, "output": 90}), out_a, aids[0]),
        )
        c.execute(
            "UPDATE attempts SET status='succeeded', started_at=?, ended_at=?, duration_s=1.8, usage=?, output=? WHERE id=?",
            (now, now + 1.8, json.dumps({"input_total": 4200, "output": 85}), out_b, aids[1]),
        )
        c.execute("UPDATE tasks SET status='completed', updated_at=? WHERE id=?", (now + 2.1, tid))
    return tid


class TestComposerEstimateAndCouncilActions(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        provider_setup.configure_language(self.home, "en")
        local_models.add_profile(self.home, "qwen3.5:9b", name="ollama", url="http://127.0.0.1:11434", style="ollama")
        self.store = Store(self.home / "chorastra.db")
        _seed_fixed_cost(self.store, "claude", input_total=3100, prompt_chars=400)  # fixed = 3000
        self.council_id = _seed_council_task(self.store)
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

    def test_context_endpoint_returns_live_measured_estimates_per_provider(self):
        prompt = "a" * 400  # 100 tokens
        code, data = self._req("/api/context", {
            "project": "demo",
            "session": "2026-12-18 10:00",
            "prompt": prompt,
            "mode": "chat",
            "providers": ["claude", "ollama"],
            "images": 1,
        })
        self.assertEqual(code, 200)
        self.assertEqual(data["prompt_chars"], 400)
        ests = {row["provider"]: row for row in data["estimates"]}
        self.assertIn("claude", ests)
        self.assertIn("ollama", ests)
        # Claude has measured fixed cost = 3000 + prompt/context/image tokens
        self.assertTrue(ests["claude"]["commercial"])
        self.assertEqual(ests["claude"]["fixed"], 3000)
        self.assertEqual(ests["claude"]["fixed_n"], 2)
        self.assertGreater(ests["claude"]["prompt"], 1000)  # includes 1 image + prompt + context
        self.assertEqual(ests["claude"]["total"], 3000 + ests["claude"]["prompt"])
        # Local ollama has 0 fixed cost and commercial=False
        self.assertFalse(ests["ollama"]["commercial"])
        self.assertEqual(ests["ollama"]["fixed"], 0)

        # Reject invalid providers/images payload cleanly
        code, _ = self._req("/api/context", {
            "project": "demo", "session": None, "prompt": "hi", "mode": "chat", "images": 9,
        })
        self.assertEqual(code, 400)

        # Auto selection (providers=[]) still returns valid estimate structure
        code, auto_ctx = self._req("/api/context", {
            "project": "demo", "session": None, "prompt": "x" * 80, "mode": "chat", "providers": [], "images": 0,
        })
        self.assertEqual(code, 200)
        self.assertEqual(auto_ctx["prompt_chars"], 80)
        self.assertIsInstance(auto_ctx["estimates"], list)

    def test_compare_endpoint_returns_deterministic_council_comparison(self):
        q = urllib.parse.urlencode({"task": self.council_id})
        code, _ = self._req("/api/compare?" + q, with_token=False)
        self.assertEqual(code, 403)

        code, _ = self._req("/api/compare?task=T-does-not-exist")
        self.assertEqual(code, 404)

        code, cmp = self._req("/api/compare?" + q)
        self.assertEqual(code, 200)
        self.assertEqual(cmp["task"], self.council_id)
        self.assertEqual(len(cmp["respuestas"]), 2)
        self.assertEqual(len(cmp["pares"]), 1)
        pair = cmp["pares"][0]
        self.assertEqual(pair["refs_comunes"], ["chorastra/ui.py:10-20"])
        self.assertEqual(pair["solo_a"], ["chorastra/cli.py:45"])
        self.assertEqual(pair["solo_b"], ["chorastra/stages.py:32"])
        self.assertGreater(pair["similitud_texto"], 0.0)

    def test_follow_preview_uses_measured_cost_in_en_and_es(self):
        for lang, expected_word, expected_cost in (("en", "fixed", "3,000"), ("es", "fijo", "3.000")):
            provider_setup.configure_language(self.home, lang)
            code, res = self._req("/api/run", {
                "id": "follow",
                "args": {"tarea": self.council_id, "op": "synthesize", "by": "claude"},
            })
            self.assertEqual(code, 200)
            self.assertTrue(res["confirm"])
            self.assertEqual(res["risk"], "gasto")
            self.assertIn(expected_cost, res["preview"])
            self.assertIn(expected_word, res["preview"])

    def test_follow_attaches_critique_and_synthesize_to_source_chat_session(self):
        out = io.StringIO()
        with (
            patch.dict(os.environ, {"CHORASTRA_HOME": str(self.home), "NO_COLOR": "1"}),
            contextlib.redirect_stdout(out),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            rc = cli.main(["--plain", "follow", self.council_id, "--op", "synthesize", "--by", "fake:ok"])
        self.assertEqual(rc, 0)
        rows = self.store.query("SELECT id, kind, meta FROM tasks WHERE parent_id=?", (self.council_id,))
        self.assertEqual(len(rows), 1)
        meta = json.loads(rows[0]["meta"])
        self.assertEqual(rows[0]["kind"], "synthesize")
        self.assertEqual(meta["project"], "demo")
        self.assertEqual(meta["session"], "2026-12-18 10:00")
        self.assertFalse(meta["automatic_audit"])

        # Critique op also previews measured cost and attaches to the source chat session
        code, crit_prev = self._req("/api/run", {
            "id": "follow",
            "args": {"tarea": self.council_id, "op": "critique", "by": "claude"},
        })
        self.assertEqual(code, 200)
        self.assertTrue(crit_prev["confirm"])
        self.assertIn("3,000", crit_prev["preview"])
        with (
            patch.dict(os.environ, {"CHORASTRA_HOME": str(self.home), "NO_COLOR": "1"}),
            contextlib.redirect_stdout(io.StringIO()),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            rc = cli.main(["--plain", "follow", self.council_id, "--op", "critique", "--by", "fake:ok"])
        self.assertEqual(rc, 0)
        crit_rows = self.store.query(
            "SELECT kind, meta FROM tasks WHERE parent_id=? AND kind='critique'", (self.council_id,)
        )
        self.assertEqual(len(crit_rows), 1)
        self.assertEqual(json.loads(crit_rows[0]["meta"])["session"], "2026-12-18 10:00")


if __name__ == "__main__":
    unittest.main()
