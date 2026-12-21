"""Tests for deterministic routing explanation and pre-send token savings hints."""
from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from chorastra import adapters, policy, router
from chorastra.store import Store


class RoutingExplainerTests(unittest.TestCase):
    def test_explain_routing_reports_chosen_and_reasons_without_raising(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            cfg = policy.load_config(home)
            res = router.explain_routing(store, cfg, {}, data="personal", prefer="auto", kind="ask")
            self.assertFalse(res["ok"])
            self.assertEqual(res["chosen"], [])
            self.assertTrue(res["reasons"])

            fake = adapters.Fake(name="sim-local", commercial=False)
            res_ok = router.explain_routing(store, cfg, {"sim-local": fake}, data="personal", prefer="auto", kind="ask")
            self.assertTrue(res_ok["ok"] or len(res_ok["reasons"]) >= 1)

    def test_savings_hint_classifies_light_normal_and_heavy_prompts(self):
        light = router.savings_hint("What does git rebase do?", mode="chat", attached_chars=0, has_paid_target=True)
        self.assertEqual(light["level"], "light")
        self.assertTrue(light["suggest_local"])
        self.assertEqual(light["suggest_budget"], "economic")

        normal = router.savings_hint("What does git rebase do?", mode="chat", attached_chars=0, has_paid_target=False)
        self.assertEqual(normal["level"], "normal")
        self.assertIsNone(normal["suggest_budget"])

        heavy = router.savings_hint("Review this diff", mode="chat", attached_chars=5000, has_paid_target=True)
        self.assertEqual(heavy["level"], "heavy")
        self.assertEqual(heavy["suggest_budget"], "deep")

    def test_panel_context_renders_routing_explainer_and_savings_hint(self):
        from ui_js_harness import node_available, run_ui_v2_probe
        if not node_available():
            self.skipTest("node not installed")
        probe = r"""
        view = { kind: "chat", project: "demo", session: "s1" };
        scheduleContext = () => {};
        S = { notes: [], providers: [{ name: "ollama", commercial: false }] };
        contextResult = {
          chars: 400,
          capas: { memoria: 400 },
          breakdown: [{ key: "memory", chars: 400, tokens: 100, excluded: false, removable: true }],
          estimates: [],
          routing: { ok: true, chosen: ["ollama"], reasons: ["ollama: local free", "claude: auto_commercial is off"] },
          savings_hint: { level: "light", suggest_local: true, suggest_budget: "economic", reason: "short_simple" },
        };
        const host = el("div");
        panelContext(host);
        const texts = [];
        const walk = n => {
          if (!n) return;
          if (n.textContent && (!n.children || !n.children.length)) texts.push(n.textContent);
          for (const ch of n.children || []) walk(ch);
        };
        walk(host);
        console.log(JSON.stringify({ texts }));
        """
        for lang, routing_lbl, hint_lbl in [
            ("en", "Routing decision: Ollama", "Short question — consider a local model or Economic budget to save paid tokens."),
            ("es", "Decisión de enrutado: Ollama", "Pregunta breve — considera un modelo local o presupuesto Económico para ahorrar tokens."),
        ]:
            out = run_ui_v2_probe(probe, language=lang)
            self.assertIn(routing_lbl, out["texts"])
            self.assertIn(hint_lbl, out["texts"])
            self.assertIn("claude: auto_commercial is off", out["texts"])


if __name__ == "__main__":
    unittest.main()
