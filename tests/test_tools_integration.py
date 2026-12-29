"""Integration of on-demand tools with adapters and recorded argv."""
from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from chorastra import adapters as ad  # noqa: E402
from chorastra.runner import write_argv  # noqa: E402


class TestHerramientasIntegracion(unittest.TestCase):
    def _argv(self, cls, pedidas=None, **kw):
        x = cls()
        x.herramientas = pedidas
        with mock.patch.object(ad, "native_exe", side_effect=lambda name: name):
            return x.spec("hola", None, **kw).argv

    def test_por_defecto_todo_apagado_en_el_argv_real(self):
        claude, codex = self._argv(ad.Claude), self._argv(ad.Codex)
        self.assertEqual(claude[claude.index("--tools") + 1], "")
        self.assertIn("--strict-mcp-config", claude)
        self.assertIn('web_search="disabled"', codex)
        self.assertIn('web_search="disabled"', self._argv(ad.Codex, resume="hilo-1"))
        self.assertNotIn('web_search="live"', codex)
        self.assertNotIn("--mcp-config", claude)

    def test_web_solo_cuando_se_pide(self):
        claude, codex = self._argv(ad.Claude, ["web"]), self._argv(ad.Codex, ["web"])
        self.assertEqual(claude[claude.index("--tools") + 1], "WebSearch,WebFetch")
        self.assertIn("--allowedTools", claude)
        self.assertEqual(claude[claude.index("--allowedTools") + 1], "WebSearch,WebFetch")
        self.assertIn('web_search="live"', codex)

    def test_argv_registrado_sin_el_prompt(self):
        with tempfile.TemporaryDirectory() as tmp:
            prompt = "pregunta confidencial " * 5
            write_argv(Path(tmp), ["agy", "-p", "Request:\n" + prompt, "--mode", "plan"], prompt)
            saved = json.loads((Path(tmp) / "argv.json").read_text(encoding="utf-8"))
            self.assertEqual(saved[0], "agy")
            self.assertNotIn("confidencial", json.dumps(saved))
            self.assertEqual(saved[-2:], ["--mode", "plan"])


if __name__ == "__main__":
    unittest.main()
