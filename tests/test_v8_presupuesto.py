"""V8: con agy entre los destinos, el contexto se acota al límite de su línea de comandos."""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from synodia import adapters as ad  # noqa: E402
from synodia.cli import AGY_MARGIN, context_budget  # noqa: E402


class TestPresupuestoAgy(unittest.TestCase):
    def test_agy_acota_y_los_demas_no(self):
        cfg = {"context_char_budget": 60000}
        self.assertEqual(context_budget(cfg, [ad.Codex()], "x" * 100), 60000)
        b = context_budget(cfg, [ad.Codex(), ad.Antigravity()], "x" * 100)
        self.assertEqual(b, ad.AGY_ARG_LIMIT - 100 - AGY_MARGIN)
        self.assertLess(b + 100 + AGY_MARGIN, ad.AGY_ARG_LIMIT + 1)
        self.assertEqual(context_budget(cfg, [ad.Antigravity()], "x" * 29000), 2000)   # nunca negativo
        self.assertEqual(context_budget({"context_char_budget": 5000}, [ad.Antigravity()], "x"), 5000)


if __name__ == "__main__":
    unittest.main()
