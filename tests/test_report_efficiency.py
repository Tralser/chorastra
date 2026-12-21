"""Tests for deterministic efficiency and context-savings metrics in chorastra.report."""
from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from chorastra import report, term
from chorastra.store import Store


class ReportEfficiencyTests(unittest.TestCase):
    def test_report_computes_efficiency_local_share_and_context_savings(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "chorastra.db")
            # Paid accepted task with layered session history savings (5000 -> 1000 chars).
            t1, [a1] = store.create_task(
                "ask", "paid task",
                [{"provider": "claude", "model": "sonnet", "simulated": False, "prompt_sha": None, "prompt_chars": 100}],
                meta={
                    "verdict": "aceptada",
                    "verdict_by": "humano",
                    "session_history": {"completo_chars": 5000, "chars": 1000},
                },
            )
            store.attempt_running(a1, 1)
            store.attempt_finish(a1, "succeeded", output="ok", usage={"input_total": 10000, "input_cached": 2000, "output": 500})

            # Local succeeded task (0 paid tokens).
            t2, [a2] = store.create_task(
                "ask", "local task",
                [{"provider": "ollama", "model": "qwen", "simulated": False, "prompt_sha": None, "prompt_chars": 50}],
                meta={"session_history": {"completo_chars": 2000, "chars": 800}},
            )
            store.attempt_running(a2, 1)
            store.attempt_finish(a2, "succeeded", output="ok", usage={"input_total": 200, "input_cached": 0, "output": 40})

            rep = report.build(store, days=7)
            self.assertEqual(rep["aceptadas"], 1)
            self.assertEqual(rep["entrada_comercial_total"], 10000)
            self.assertEqual(rep["aceptadas_por_100k"], 10.0)
            self.assertEqual(rep["local_ok"], 1)
            self.assertEqual(rep["paid_ok"], 1)
            self.assertEqual(rep["cuota_local_pct"], 50.0)
            self.assertEqual(rep["ahorro_contexto"]["saved_chars"], 5200)
            self.assertEqual(rep["ahorro_contexto"]["saved_tokens_est"], 1300)
            self.assertEqual(rep["ahorro_contexto"]["tasks"], 2)

            th = term.Theme(color_mode="none", unicode_ok=False, width=100)
            rendered_en = report.render(rep, {"language": "en"}, theme=th)
            self.assertIn("10.0 accepted tasks per 100k paid input tokens", rendered_en)
            self.assertIn("50.0% (1 local / 1 paid succeeded)", rendered_en)
            self.assertIn("~1,300 tokens (5,200 / 7,000 chars across 2 layered tasks)", rendered_en)

            rendered_es = report.render(rep, {"language": "es"}, theme=th)
            self.assertIn("10.0 tareas aceptadas por cada 100k tokens pagados de entrada", rendered_es)
            self.assertIn("50.0% (1 locales / 1 pagadas exitosas)", rendered_es)
            self.assertIn("~1.300 tokens (5.200 / 7.000 car. en 2 tareas por capas)", rendered_es)


if __name__ == "__main__":
    unittest.main()
