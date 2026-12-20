"""Tests for local 7d/30d usage & quality metrics (/api/metrics) and guided quota actions."""
from __future__ import annotations

import json
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
from pathlib import Path

from chorastra import local_models, provider_setup, ui
from chorastra.store import Store


def _add_real_task(
    store: Store,
    *,
    provider: str,
    created_at: float,
    input_total: int,
    output: int,
    verdict: str | None = None,
    prompt_chars: int = 400,
    kind: str = "ask",
    session: str | None = None,
):
    meta: dict = {"data": "personal"}
    if verdict:
        meta["verdict"] = verdict
        meta["verdict_by"] = "humano"
    if session:
        meta["project"] = "demo"
        meta["session"] = session
    tid, aids = store.create_task(
        kind,
        f"task {provider}",
        [{
            "provider": provider, "model": "default", "simulated": False,
            "prompt_sha": f"sha-{provider}-{int(created_at)}", "prompt_chars": prompt_chars,
        }],
        meta=meta,
    )
    with store.tx() as c:
        c.execute(
            "UPDATE attempts SET status='succeeded', started_at=?, ended_at=?, duration_s=1.2, usage=?, output='ok' WHERE id=?",
            (created_at, created_at + 1.2, json.dumps({"input_total": input_total, "output": output}), aids[0]),
        )
        c.execute(
            "UPDATE tasks SET status='completed', created_at=?, updated_at=? WHERE id=?",
            (created_at, created_at + 1.2, tid),
        )
    return tid


class TestMetricsAndQuotaActions(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        provider_setup.configure_language(self.home, "en")
        local_models.add_profile(self.home, "qwen3.5:9b", name="ollama", url="http://127.0.0.1:11434", style="ollama")
        self.store = Store(self.home / "chorastra.db")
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

    def test_metrics_requires_token_validates_days_and_handles_empty_db(self):
        code, _ = self._req("/api/metrics?days=7", with_token=False)
        self.assertEqual(code, 403)

        for bad in ("0", "14", "abc"):
            code, _ = self._req(f"/api/metrics?days={bad}")
            self.assertEqual(code, 400)

        code, empty = self._req("/api/metrics?days=7")
        self.assertEqual(code, 200)
        self.assertEqual(empty["days"], 7)
        self.assertEqual(empty["quality"]["real_tasks"], 0)
        self.assertIsNone(empty["quality"]["accept_rate_pct"])
        self.assertIsNone(empty["balance"]["local_share_pct"])
        self.assertEqual(empty["providers"], [])

    def test_metrics_7d_and_30d_compute_quality_local_share_modes_and_fixed_costs(self):
        now = time.time()
        # 4 tasks within the last 7 days (2 paid, 2 local; 3 accepted, 1 rejected)
        _add_real_task(self.store, provider="claude", created_at=now - 3600, input_total=3100, output=100, verdict="aceptada", session="s1")
        _add_real_task(self.store, provider="claude", created_at=now - 7200, input_total=3100, output=80, verdict="rechazada", session="s1")
        _add_real_task(self.store, provider="ollama", created_at=now - 5400, input_total=500, output=90, verdict="aceptada")
        _add_real_task(self.store, provider="ollama", created_at=now - 9000, input_total=600, output=70, verdict="aceptada")
        # 1 older local task 15 days ago (only in 30d window)
        _add_real_task(self.store, provider="ollama", created_at=now - 15 * 86400, input_total=700, output=60, verdict="aceptada")
        # 1 unreviewed real task within 7 days (counts in real_tasks and unreviewed, not judged)
        _add_real_task(self.store, provider="ollama", created_at=now - 1800, input_total=450, output=50, verdict=None)
        # 1 simulated attempt within 7 days (must be completely excluded from metrics)
        sim_tid, sim_aids = self.store.create_task(
            "ask", "simulated", [{"provider": "fake", "model": "fake", "simulated": True, "prompt_sha": "s1", "prompt_chars": 100}],
            meta={"data": "synthetic", "verdict": "aceptada"},
        )
        with self.store.tx() as c:
            c.execute(
                "UPDATE attempts SET status='succeeded', started_at=?, ended_at=?, duration_s=0.1, usage=?, output='ok' WHERE id=?",
                (now - 600, now - 599, json.dumps({"input_total": 99999, "output": 99999}), sim_aids[0]),
            )
            c.execute("UPDATE tasks SET status='completed', created_at=?, updated_at=? WHERE id=?", (now - 600, now - 599, sim_tid))

        code, m7 = self._req("/api/metrics?days=7")
        self.assertEqual(code, 200)
        self.assertEqual(m7["quality"]["real_tasks"], 5)
        self.assertEqual(m7["quality"]["accepted"], 3)
        self.assertEqual(m7["quality"]["rejected"], 1)
        self.assertEqual(m7["quality"]["unreviewed"], 1)
        self.assertEqual(m7["quality"]["accept_rate_pct"], 75)
        self.assertEqual(m7["balance"]["local_calls"], 3)
        self.assertEqual(m7["balance"]["paid_calls"], 2)
        self.assertEqual(m7["balance"]["local_share_pct"], 60)
        self.assertEqual(m7["quality"]["commercial_in_total"], 6200)
        self.assertTrue(any(fc["provider"] == "claude" and fc["tokens"] == 3000 for fc in m7["fixed_costs"]))
        self.assertTrue(any(row["mode_label"] == "chat" and row["provider"] == "claude" for row in m7["modes"]))

        # Spanish localization for mode labels
        provider_setup.configure_language(self.home, "es")
        code, m30 = self._req("/api/metrics?days=30")
        self.assertEqual(code, 200)
        self.assertEqual(m30["quality"]["real_tasks"], 6)
        self.assertEqual(m30["quality"]["accepted"], 4)
        self.assertEqual(m30["quality"]["unreviewed"], 1)
        self.assertEqual(m30["quality"]["accept_rate_pct"], 80)
        self.assertEqual(m30["balance"]["local_calls"], 4)
        self.assertEqual(m30["balance"]["local_share_pct"], 67)
        self.assertTrue(any(row["mode_label"] == "consulta" and row["provider"] == "ollama" for row in m30["modes"]))

    def test_account_confirm_action_runs_zero_tokens(self):
        self.store.record_account("codex", None, None, False, "primera observación: falta declarar la cuenta")
        code, res = self._req("/api/run", {"id": "account", "args": {"provider": "codex", "label": "personal"}})
        self.assertEqual(code, 200)
        self.assertTrue(res["ok"])
        acc = self.store.account("codex")
        self.assertTrue(acc["confirmed"])
        self.assertEqual(acc["label"], "personal")


if __name__ == "__main__":
    unittest.main()
