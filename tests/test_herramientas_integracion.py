"""Integration of on-demand tools with adapters, recorded argv, and auditing."""
from __future__ import annotations

import io
import json
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from support_env import override_env

from chorastra import adapters as ad  # noqa: E402
from chorastra import herramientas as hr  # noqa: E402
from chorastra import messages  # noqa: E402
from chorastra.cli import main as cli_main  # noqa: E402
from chorastra.herramientas_cli import auditoria  # noqa: E402
from chorastra.runner import write_argv  # noqa: E402
from chorastra.store import Store  # noqa: E402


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
        self.assertEqual(hr.auditar(claude, "claude", None), [])
        self.assertEqual(hr.auditar(codex, "codex", None), [])

    def test_web_solo_cuando_se_pide(self):
        claude, codex = self._argv(ad.Claude, ["web"]), self._argv(ad.Codex, ["web"])
        self.assertEqual(claude[claude.index("--tools") + 1], "WebSearch,WebFetch")
        self.assertIn('web_search="live"', codex)
        self.assertEqual(hr.auditar(claude, "claude", ["web"]), [])
        self.assertNotEqual(hr.auditar(claude, "claude", None), [])     # web enabled without requesting it: violation
        self.assertNotEqual(hr.auditar(codex, "codex", None), [])

    def test_argv_registrado_sin_el_prompt(self):
        with tempfile.TemporaryDirectory() as tmp:
            prompt = "pregunta confidencial " * 5
            write_argv(Path(tmp), ["agy", "-p", "Solicitud:\n" + prompt, "--mode", "plan"], prompt)
            saved = json.loads((Path(tmp) / "argv.json").read_text(encoding="utf-8"))
            self.assertEqual(saved[0], "agy")
            self.assertNotIn("confidencial", json.dumps(saved))
            self.assertEqual(saved[-2:], ["--mode", "plan"])

    def test_auditoria_sobre_intentos_registrados(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            _, [ok] = store.create_task("ask", "x", [{"provider": "claude"}], meta={"herramientas": None})
            _, [mal] = store.create_task("ask", "y", [{"provider": "claude"}], meta={"herramientas": None})
            _, [viejo] = store.create_task("ask", "z", [{"provider": "codex"}], meta={})
            for att, pedidas in ((ok, None), (mal, ["web"])):          # 'mal' enables web without requesting it
                store.claim(att)
                (home / "runs" / att).mkdir(parents=True)
                write_argv(home / "runs" / att, self._argv(ad.Claude, pedidas), "x")
            store.claim(viejo)
            r = auditoria(store, home, 1)
            self.assertEqual((r["intentos"], r["sin_argv"]), (2, 1))
            self.assertEqual([x["intento"] for x in r["infracciones"]], [mal])

    def test_auditar_json_y_codigo_de_salida(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            _, [ok] = store.create_task("ask", "x", [{"provider": "claude"}], meta={"herramientas": None})
            store.claim(ok)
            (home / "runs" / ok).mkdir(parents=True)
            write_argv(home / "runs" / ok, self._argv(ad.Claude, None), "x")

            with override_env("CHORASTRA_HOME", str(home)):
                out = io.StringIO()
                with redirect_stdout(out):
                    rc_ok = cli_main(["herramientas", "--auditar", "--json"])
                self.assertEqual(rc_ok, 0)
                self.assertEqual(
                    out.getvalue().rstrip("\n"),
                    json.dumps(auditoria(store, home, 7), ensure_ascii=False, indent=2),
                )
                self.assertEqual(json.loads(out.getvalue()), {"intentos": 1, "sin_argv": 0, "infracciones": []})

                _, [mal] = store.create_task("ask", "y", [{"provider": "claude"}], meta={"herramientas": None})
                store.claim(mal)
                (home / "runs" / mal).mkdir(parents=True)
                write_argv(home / "runs" / mal, self._argv(ad.Claude, ["web"]), "y")

                out = io.StringIO()
                with redirect_stdout(out):
                    rc_mal = cli_main(["herramientas", "--auditar", "--json"])
                self.assertEqual(rc_mal, 1)
                esperado = auditoria(store, home, 7)
                self.assertEqual(out.getvalue().rstrip("\n"), json.dumps(esperado, ensure_ascii=False, indent=2))
                self.assertEqual([x["intento"] for x in json.loads(out.getvalue())["infracciones"]], [mal])

                err = io.StringIO()
                with redirect_stderr(err):
                    rc_sin_auditar = cli_main(["herramientas", "--json"])
                self.assertEqual(rc_sin_auditar, 2)
                self.assertIn(messages.text("cli_tools_err_json_needs_audit", home=home), err.getvalue())


if __name__ == "__main__":
    unittest.main()
