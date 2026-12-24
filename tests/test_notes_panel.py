"""Tests for the in-app Project notes viewer, search filter, and /api/memory add/close actions."""
from __future__ import annotations

import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from chorastra import policy, ui_routes, ui_state
from chorastra.store import Store


class NotesPanelTests(unittest.TestCase):
    def test_ui_state_includes_project_and_post_memory_validates_add_and_close(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            cfg = policy.load_config(home)
            nid = store.add_note("decision", "Use stdlib only", project="demo")
            state = ui_state.state(store, cfg)
            match = next(n for n in state["notes"] if n["id"] == nid)
            self.assertEqual(match["project"], "demo")

            sent = []
            handler = SimpleNamespace(_send=lambda code, data: sent.append((code, data)), _child_env=lambda: {})
            with mock.patch("chorastra.ui_cmds.subprocess.run", return_value=SimpleNamespace(returncode=0, stdout="ok", stderr="")) as run_mock:
                ui_routes._post_memory(handler, {"action": "close", "id": nid}, home)
                self.assertEqual(sent[-1][0], 200)
                self.assertIn("note", run_mock.call_args.args[0])
                self.assertIn("close", run_mock.call_args.args[0])

                ui_routes._post_memory(handler, {"action": "add", "kind": "next", "text": "Measure real run", "project": "demo"}, home)
                self.assertEqual(sent[-1][0], 200)
                argv = run_mock.call_args.args[0]
                self.assertIn("add", argv)
                self.assertIn("--project", argv)
                self.assertIn("Measure real run", argv)

            with self.assertRaises(ValueError):
                ui_routes._post_memory(handler, {"action": "close", "id": 0}, home)
            with self.assertRaises(ValueError):
                ui_routes._post_memory(handler, {"action": "add", "kind": "invalid", "text": "x", "project": "demo"}, home)
            with self.assertRaises(ValueError):
                ui_routes._post_memory(handler, {"action": "add", "kind": "decision", "text": "   ", "project": "demo"}, home)

    def test_render_project_notes_filters_by_project_and_query(self):
        from ui_js_harness import node_available, run_ui_v2_probe
        if not node_available():
            self.skipTest("node not installed")
        probe = r"""
        view = { kind: "chat", project: "demo", session: "s1" };
        S = {
          notes: [
            { id: 1, kind: "decision", text: "Keep stdlib only", project: "demo" },
            { id: 2, kind: "next", text: "Measure real session", project: "demo" },
            { id: 3, kind: "rule", text: "Private other project note", project: "other" },
            { id: 4, kind: "rule", text: "Global safety rule", project: "global" },
          ],
        };
        notesQuery = "";
        const host = el("div");
        renderProjectNotes(host);
        const collect = root => {
          const out = [];
          const walk = n => {
            if (!n) return;
            if (n.textContent && (!n.children || !n.children.length)) out.push(n.textContent);
            for (const ch of n.children || []) walk(ch);
          };
          walk(root);
          return out;
        };
        const allTexts = collect(host);
        notesQuery = "stdlib";
        const filtered = el("div");
        renderProjectNotes(filtered);
        const filteredTexts = collect(filtered);
        console.log(JSON.stringify({ allTexts, filteredTexts }));
        """
        for lang, title, close_lbl in [
            ("en", "Project notes", "Close"),
            ("es", "Notas del proyecto", "Cerrar"),
        ]:
            out = run_ui_v2_probe(probe, language=lang)
            self.assertIn(title, out["allTexts"])
            self.assertIn("Keep stdlib only", out["allTexts"])
            self.assertIn("Measure real session", out["allTexts"])
            self.assertIn("Global safety rule", out["allTexts"])
            self.assertNotIn("Private other project note", out["allTexts"])
            self.assertIn(close_lbl, out["allTexts"])
            self.assertIn("Keep stdlib only", out["filteredTexts"])
            self.assertNotIn("Measure real session", out["filteredTexts"])


if __name__ == "__main__":
    unittest.main()
