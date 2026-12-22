"""Tests for the layer turn inspector and per-project memory_budget control."""
from __future__ import annotations

import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

from chorastra import permissions, sessions, ui_routes
from chorastra.policy import PolicyError
from chorastra.store import Store


class LayerInspectorTests(unittest.TestCase):
    def test_memory_budget_persists_validates_and_controls_brief_size(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            for i in range(25):
                store.add_note("decision", f"Architectural decision number {i} explaining token efficiency trade-offs.", project="demo")

            with self.assertRaises(PolicyError):
                permissions.set_(home, "demo", memory_budget=100)
            with self.assertRaises(PolicyError):
                permissions.set_(home, "demo", memory_budget=50000)
            with self.assertRaises(PolicyError):
                permissions.set_(home, "demo", memory_budget=True)

            permissions.set_(home, "demo", memory_budget=800)
            lean = sessions.memoria_partes(home, "demo", store)["memory"]
            permissions.set_(home, "demo", memory_budget=6000)
            deep = sessions.memoria_partes(home, "demo", store)["memory"]
            self.assertTrue(len(lean) < len(deep), f"expected lean ({len(lean)}) < deep ({len(deep)})")

            sent = []
            handler = SimpleNamespace(
                server=SimpleNamespace(home=home),
                _send=lambda code, data: sent.append((code, data)),
            )
            ui_routes._post_memory(handler, {"action": "budget", "project": "demo", "memory_budget": 3000}, home)
            self.assertEqual(sent[-1][0], 200)
            self.assertEqual(sent[-1][1]["memory_budget"], 3000)
            self.assertEqual(permissions.get(home, "demo")["memory_budget"], 3000)

            permissions.set_(home, "demo", memory_budget=None)
            self.assertNotIn("memory_budget", permissions.get(home, "demo"))

    def test_panel_context_renders_attached_turns_and_budget_selector(self):
        from ui_js_harness import node_available, run_ui_v2_probe
        if not node_available():
            self.skipTest("node not installed")
        probe = r"""
        view = { kind: "chat", project: "demo", session: "s1" };
        scheduleContext = () => {};
        S = { notes: [], providers: [] };
        contextResult = {
          chars: 500,
          capas: { literales: 300, recuperados: 200 },
          memory_budget: 3000,
          layer_turns: { literal: ["T-10", "T-11"], retrieved: ["T-2"] },
          breakdown: [{ key: "history", chars: 500, tokens: 125, excluded: false, removable: true }],
          estimates: [],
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
        for lang, summary_lbl, budget_lbl in [
            ("en", "Attached turns (2 verbatim, 1 retrieved)", "Notes budget"),
            ("es", "Turnos adjuntos (2 literales, 1 recuperados)", "Presupuesto de notas"),
        ]:
            out = run_ui_v2_probe(probe, language=lang)
            self.assertIn(summary_lbl, out["texts"])
            self.assertIn("T-10", out["texts"])
            self.assertIn("T-11", out["texts"])
            self.assertIn("T-2", out["texts"])
            self.assertIn(budget_lbl, out["texts"])


if __name__ == "__main__":
    unittest.main()
