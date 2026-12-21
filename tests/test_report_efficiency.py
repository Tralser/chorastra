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

    def test_metrics_payload_and_panel_render_efficiency_and_context_savings(self):
        from chorastra import policy, ui_state
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            cfg = policy.load_config(home)
            _, [a1] = store.create_task(
                "ask", "paid task",
                [{"provider": "claude", "model": "sonnet", "simulated": False, "prompt_sha": None, "prompt_chars": 100}],
                meta={"verdict": "aceptada", "verdict_by": "humano", "session_history": {"completo_chars": 5000, "chars": 1000}},
            )
            store.attempt_running(a1, 1)
            store.attempt_finish(a1, "succeeded", output="ok", usage={"input_total": 10000, "input_cached": 0, "output": 200})

            payload = ui_state.metrics_payload(store, cfg, 7)
            self.assertEqual(payload["quality"]["accepted_per_100k"], 10.0)
            self.assertEqual(payload["context_savings"]["saved_tokens_est"], 1000)

        from ui_js_harness import node_available, run_ui_v2_probe
        if not node_available():
            self.skipTest("node not installed")
        probe = r"""
        S = { seq: 1 };
        metricsDays = 7;
        metricsCache["7:1"] = {
          days: 7,
          quality: { real_tasks: 1, accepted: 1, rejected: 0, judged: 1, accept_rate_pct: 100, commercial_in_total: 10000, commercial_in_per_accepted: 10000, accepted_per_100k: 10 },
          balance: { local_calls: 0, paid_calls: 1, local_share_pct: 0 },
          context_savings: { tasks: 1, full_chars: 5000, sent_chars: 1000, saved_chars: 4000, saved_tokens_est: 1000 },
          providers: [], modes: [], fixed_costs: [],
        };
        const box = $("metricsBox");
        paintMetrics();
        const texts = [];
        const walk = n => {
          if (!n) return;
          if (n.textContent && (!n.children || !n.children.length)) texts.push(n.textContent);
          for (const ch of n.children || []) walk(ch);
        };
        walk(box);
        console.log(JSON.stringify({ texts }));
        """
        for lang, eff_lbl, ctx_lbl in [
            ("en", "Accepted / 100k", "Context saved"),
            ("es", "Aceptadas / 100k", "Contexto ahorrado"),
        ]:
            out = run_ui_v2_probe(probe, language=lang)
            self.assertIn(eff_lbl, out["texts"])
            self.assertIn(ctx_lbl, out["texts"])

    def test_bundle_selective_export_excludes_requested_sections(self):
        import io
        import zipfile
        from chorastra import bundle, policy, proyectos
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            cfg = policy.load_config(home)
            proyectos.guardar_instrucciones(home, "demo", "Keep answers concise.")
            store.add_note("decision", "Use stdlib only.", project="demo")
            kdir = proyectos.carpeta(home, "demo") / "conocimiento"
            kdir.mkdir(parents=True, exist_ok=True)
            (kdir / "guide.md").write_text("# Guide\nDetails\n", encoding="utf-8")

            prev_all, raw_all = bundle.build_bundle_bytes(home, store, "demo", cfg=cfg)
            with zipfile.ZipFile(io.BytesIO(raw_all)) as zf:
                self.assertIn("notes.json", zf.namelist())
                self.assertIn("knowledge/guide.md", zf.namelist())

            prev_filtered, raw_filtered = bundle.build_bundle_bytes(
                home, store, "demo", cfg=cfg, exclude={"notes", "knowledge"},
            )
            self.assertEqual(prev_filtered["notes"]["count"], 0)
            self.assertEqual(prev_filtered["knowledge"], [])
            with zipfile.ZipFile(io.BytesIO(raw_filtered)) as zf:
                self.assertNotIn("notes.json", zf.namelist())
                self.assertNotIn("knowledge/guide.md", zf.namelist())
                self.assertIn("instructions.md", zf.namelist())


if __name__ == "__main__":
    unittest.main()
