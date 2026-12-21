"""Tests for Boomerang plan handoffs, scope fields in UI catalog, and mode polish."""
from __future__ import annotations

import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

from chorastra import orquesta, orquestar, ui, ui_cmds
from chorastra.store import Store


class ModesPolishTests(unittest.TestCase):
    def test_compact_step_handoff_bounds_and_formats(self):
        step = {"n": 2, "ejecutor": "ollama", "tarea": "Inspect modules"}
        long_output = "\n".join(f"finding line {i}: detail" for i in range(100))
        packet = orquesta.compact_step_handoff(step, "succeeded", long_output, "T-123", max_chars=400)
        self.assertLessEqual(len(packet), 400)
        self.assertIn("Step 2 (ollama)", packet)
        self.assertIn("[T-123]", packet)
        self.assertIn("succeeded", packet)
        self.assertTrue(packet.endswith("[truncated]"))

    def test_plan_execute_isolates_follow_up_steps_with_boomerang_handoff(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            tid, _ = store.create_task(
                "plan", "ship feature",
                [{"provider": "claude", "model": None, "simulated": True, "prompt_sha": None, "prompt_chars": 10}],
                meta={
                    "project": "demo",
                    "session": "s1",
                    "data": "personal",
                    "plan": {
                        "pasos": [
                            {"n": 1, "ejecutor": "ollama", "tarea": "Draft outline", "valido": True, "motivo": None},
                            {"n": 2, "ejecutor": "ollama", "tarea": "Implement outline", "valido": True, "motivo": None},
                        ],
                        "riesgos": None,
                    },
                },
            )
            calls: list[list[str]] = []
            logs: list[str] = []

            def fake_run(argv, stdin=None):
                calls.append(list(argv))
                step_tid, [aid] = store.create_task(
                    "ask", argv[-1],
                    [{"provider": "ollama", "model": None, "simulated": True, "prompt_sha": None, "prompt_chars": len(argv[-1])}],
                )
                store.attempt_running(aid, 1)
                store.attempt_finish(aid, "succeeded", output="Outline ready: module A and B.", usage={})
                return SimpleNamespace(returncode=0)

            rc = orquestar.ejecutar(store, tid, None, True, say=logs.append, run=fake_run, home=home)
            self.assertEqual(rc, 0)
            self.assertEqual(len(calls), 2)
            # Step 1 keeps normal session context; step 2 is isolated with compact handoff.
            self.assertNotIn("--no-history", calls[0])
            self.assertIn("--no-history", calls[1])
            self.assertIn("Previous step summary:", calls[1][-1])
            self.assertIn("Outline ready: module A and B.", calls[1][-1])
            self.assertIn("Task:\nImplement outline", calls[1][-1])
            plan_task, _ = store.task(tid)
            step_results = json.loads(plan_task["meta"])["step_results"]
            self.assertEqual(len(step_results), 2)
            self.assertEqual(step_results[0]["step"], 1)
            self.assertTrue(any("summary prepared" in line.lower() or "resumen del paso" in line.lower() for line in logs))

    def test_ui_cmds_agent_and_apply_accept_scope_globs(self):
        with tempfile.TemporaryDirectory() as tmp:
            argv_agent = ui_cmds.build(
                "agent",
                {"carpeta": tmp, "tarea_txt": "Update docs", "allow_path": ["docs/**"], "deny_path": [".env"]},
                {"claude", "agy", "codex"},
                True,
            )
            self.assertIn("--allow-path=docs/**", argv_agent)
            self.assertIn("--deny-path=.env", argv_agent)

            argv_apply = ui_cmds.build(
                "apply",
                {"tarea": "T-1", "allow_path": ["tests/**"], "deny_path": [".github/**"]},
                {"claude", "agy", "codex"},
                True,
            )
            self.assertIn("--allow-path=tests/**", argv_apply)
            self.assertIn("--deny-path=.github/**", argv_apply)

    def test_ui_chat_syntax_clean(self):
        path = Path(ui.__file__).with_name("ui_chat.js")
        res = subprocess.run(["node", "--check", str(path)], capture_output=True, text=True, check=False)
        self.assertEqual(res.returncode, 0, res.stderr)


if __name__ == "__main__":
    unittest.main()
