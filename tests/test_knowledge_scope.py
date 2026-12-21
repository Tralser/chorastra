"""Tests for glob-scoped project knowledge and council/audit context estimates."""
from __future__ import annotations

import json
import tempfile
import threading
import unittest
import urllib.request
from pathlib import Path

from chorastra import proyectos, ui


class KnowledgeScopeTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name)
        self.proj_dir = proyectos.carpeta(self.home, "demo") / "conocimiento"
        self.proj_dir.mkdir(parents=True)
        (self.proj_dir / "frontend.md").write_text(
            "<!-- scope: ui/**, *.js, *.css -->\nButton contrast rules for layout styles and sidebar spacing.\n",
            encoding="utf-8",
        )
        (self.proj_dir / "backend.py").write_text(
            "# scope: *.py, tests/**\nDatabase layout styles migration rules and sidebar spacing.\n",
            encoding="utf-8",
        )
        (self.proj_dir / "general.md").write_text(
            "Shared layout styles and sidebar spacing conventions for everyone.\n",
            encoding="utf-8",
        )

    def tearDown(self):
        self.tmp.cleanup()

    def test_extract_knowledge_scope_parses_and_strips_directive(self):
        pats, clean = proyectos.extract_knowledge_scope("<!-- scope: docs/**, *.md -->\nBody line\n")
        self.assertEqual(pats, ["docs/**", "*.md"])
        self.assertNotIn("scope:", clean)
        self.assertEqual(clean.strip(), "Body line")

        pats_py, clean_py = proyectos.extract_knowledge_scope("# scope: *.py\nprint(1)\n")
        self.assertEqual(pats_py, ["*.py"])
        self.assertEqual(clean_py.strip(), "print(1)")

        pats_none, clean_none = proyectos.extract_knowledge_scope("No directive here\n")
        self.assertEqual(pats_none, [])
        self.assertEqual(clean_none, "No directive here\n")

    def test_seleccionar_conocimiento_filters_by_active_paths_and_strips_header(self):
        q = "layout styles sidebar spacing"
        # Active JS file includes frontend + general, skips backend at 0 tokens.
        res_js = proyectos.seleccionar_conocimiento(self.home, "demo", q, active_paths=["chorastra/ui_chat.js"])
        names_js = {f["nombre"] for f in res_js["fragmentos"]}
        self.assertEqual(names_js, {"frontend.md", "general.md"})
        self.assertNotIn("<!-- scope:", res_js["text"])

        # Active Python file includes backend + general, skips frontend.
        res_py = proyectos.seleccionar_conocimiento(self.home, "demo", q, active_paths=["chorastra/store.py"])
        names_py = {f["nombre"] for f in res_py["fragmentos"]}
        self.assertEqual(names_py, {"backend.py", "general.md"})
        self.assertNotIn("# scope:", res_py["text"])

        # When no active paths are known, all three remain eligible.
        res_all = proyectos.seleccionar_conocimiento(self.home, "demo", q)
        names_all = {f["nombre"] for f in res_all["fragmentos"]}
        self.assertEqual(names_all, {"frontend.md", "backend.py", "general.md"})

    def test_context_endpoint_counts_knowledge_in_council_and_audit_modes(self):
        srv, url = ui.make_server(0, self.home)
        base = url.split("/#")[0]
        tok = srv.token
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        try:
            for mode in ("chat", "council", "audit"):
                req = urllib.request.Request(
                    base + "/api/context",
                    data=json.dumps({
                        "project": "demo",
                        "prompt": "layout styles sidebar spacing",
                        "mode": mode,
                        "providers": ["fake"],
                    }).encode("utf-8"),
                    headers={"X-Chorastra-Token": tok, "Content-Type": "application/json"},
                )
                with urllib.request.urlopen(req, timeout=20) as resp:
                    self.assertEqual(resp.status, 200)
                    data = json.loads(resp.read())
                kn_part = next(p for p in data["breakdown"] if p["key"] == "knowledge")
                self.assertGreater(kn_part["chars"], 0, f"Expected knowledge chars > 0 for mode={mode}")
        finally:
            srv.shutdown()
            srv.server_close()


if __name__ == "__main__":
    unittest.main()
