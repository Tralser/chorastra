"""Unit tests for chorastra.permissions."""

import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from support_env import override_env

from chorastra import permissions
from chorastra.policy import PolicyError
from chorastra.store import Store


class TestPermisos(unittest.TestCase):
    def test_flags_tabla_exacta_y_writes(self):
        esperado_claude = {
            "plan": ["--permission-mode", "plan", "--tools", "Read,Glob,Grep"],
            "preguntar": ["--permission-mode", "plan", "--tools", "Read,Glob,Grep"],
            "lectura": ["--permission-mode", "default", "--tools", "Read,Glob,Grep"],
            "edicion": ["--permission-mode", "acceptEdits", "--tools", "Read,Edit,Write,Glob,Grep"],
        }
        esperado_agy = {
            "plan": ["--mode", "plan"],
            "preguntar": ["--mode", "plan"],
            "lectura": ["--mode", "plan"],
            "edicion": ["--mode", "accept-edits"],
        }
        prohibidas = {"Bash", "WebFetch", "WebSearch", "--dangerously-skip-permissions"}

        for modo in permissions.MODES:
            f_claude = permissions.flags("claude", modo)
            f_agy = permissions.flags("agy", modo)
            self.assertEqual(f_claude, esperado_claude[modo])
            self.assertEqual(f_agy, esperado_agy[modo])
            self.assertEqual(permissions.writes(modo), modo == "edicion")
            joined = " ".join(f_claude + f_agy)
            for token in prohibidas:
                self.assertNotIn(token, joined)

    def test_flags_interseccion_y_vacia(self):
        res = permissions.flags("claude", "edicion", ["Write", "Read", "Bash", "WebFetch"])
        self.assertEqual(res, ["--permission-mode", "acceptEdits", "--tools", "Read,Write"])
        self.assertNotIn("Bash", " ".join(res))
        self.assertNotIn("WebFetch", " ".join(res))

        with self.assertRaises(PolicyError):
            permissions.flags("claude", "lectura", ["Edit"])
        with self.assertRaises(PolicyError):
            permissions.flags("claude", "plan", ["Bash", "WebSearch"])
        with self.assertRaises(PolicyError):
            permissions.flags("claude", "edicion", [])

    def test_set_get_validacion_y_escritura_atomica(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            self.assertEqual(
                permissions.get(home, "mi-repo_1.0"),
                {"modo": "preguntar", "herramientas": None, "umbral_tokens": 50000},
            )

            with patch("chorastra.policy.os.replace", wraps=os.replace) as spy_replace:
                actual = permissions.set_(
                    home,
                    "mi-repo_1.0",
                    modo="edicion",
                    herramientas=["Read", "Edit"],
                    umbral_tokens=12000,
                )
                self.assertEqual(spy_replace.call_count, 1)
                src, dst = spy_replace.call_args.args
                self.assertEqual(Path(src).parent, home)
                self.assertEqual(Path(dst), home / "permisos.json")

            self.assertEqual(
                actual,
                {"modo": "edicion", "herramientas": ["Read", "Edit"], "umbral_tokens": 12000},
            )
            self.assertEqual(permissions.get(home, "mi-repo_1.0"), actual)
            self.assertEqual([p.name for p in home.iterdir()], ["permisos.json"])

            with self.assertRaises(PolicyError):
                permissions.set_(home, "mi-repo_1.0", modo="libre")
            with self.assertRaises(PolicyError):
                permissions.set_(home, "../fuera", modo="plan")
            with self.assertRaises(PolicyError):
                permissions.set_(home, "a" * 41, modo="plan")
            with self.assertRaises(PolicyError):
                permissions.set_(home, "mi-repo_1.0", herramientas=["Read", "Bash"])
            with self.assertRaises(PolicyError):
                permissions.set_(home, "mi-repo_1.0", umbral_tokens=-1)

    def test_check_spend(self):
        permissions.check_spend({"commercial": True, "total": 40000}, 50000, False)

        with self.assertRaises(PolicyError) as ctx:
            permissions.check_spend({"commercial": True, "total": 60000}, 50000, False)
        self.assertIn("60000", str(ctx.exception))
        self.assertIn("50000", str(ctx.exception))
        self.assertIn("--confirm-spend", str(ctx.exception))

        permissions.check_spend({"commercial": True, "total": 60000}, 50000, True)

        with self.assertRaises(PolicyError) as ctx_none:
            permissions.check_spend({"commercial": True, "total": None}, 50000, False)
        self.assertIn("--confirm-spend", str(ctx_none.exception))
        permissions.check_spend({"commercial": True, "total": None}, 50000, True)

        permissions.check_spend({"commercial": False, "total": 999999}, 10, False)
        permissions.check_spend({"commercial": False, "total": None}, 10, False)

    def test_record_listar_y_render(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "chorastra.db")
            try:
                tid1, _ = store.create_task("agent", "x", [{"provider": "fake"}])
                tid2, _ = store.create_task("agent", "x", [{"provider": "fake"}])
                base_ts = 1_700_000_000.0

                with patch("time.time", return_value=base_ts - 10 * 86400):
                    permissions.record(store, tid1, "descartar", "cli")
                with patch("time.time", return_value=base_ts - 300):
                    permissions.record(store, tid1, "plan", "cli")
                with patch("time.time", return_value=base_ts - 200):
                    permissions.record(store, tid2, "aplicar", "ui")
                with patch("time.time", return_value=base_ts - 100):
                    permissions.record(store, tid1, "gasto", "cli", total=65000)

                with patch("time.time", return_value=base_ts):
                    filas = permissions.listar(store, dias=7)

                self.assertEqual(len(filas), 3)
                self.assertEqual([f["accion"] for f in filas], ["gasto", "aplicar", "plan"])
                self.assertEqual([f["via"] for f in filas], ["cli", "ui", "cli"])
                self.assertEqual([f["task_id"] for f in filas], [tid1, tid2, tid1])
                self.assertEqual(
                    [f["ts"] for f in filas],
                    [base_ts - 100, base_ts - 200, base_ts - 300],
                )

                tabla = permissions.render(filas)
                self.assertIn("gasto", tabla)
                self.assertIn("aplicar", tabla)
                self.assertIn("plan", tabla)
                self.assertIn(tid1, tabla)
                self.assertIn(tid2, tabla)
                self.assertTrue(permissions.render([]))
            finally:
                if hasattr(store, "close"):
                    store.close()



class TestIntegracionV2(unittest.TestCase):
    """Agent integration (Claude): project mode, plan approval, and irreversible actions with --si."""

    def setUp(self):
        import subprocess
        from tests.test_agent import FakeAgentAdapter, _init_repo, _git
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.home, self.repo = root / "home", root / "repo"
        self.home.mkdir()
        _init_repo(self.repo)
        (self.repo / "a.txt").write_text("a\n", encoding="utf-8")
        _git(self.repo, "add", "-A")
        _git(self.repo, "commit", "-m", "init")
        self.Fake = FakeAgentAdapter
        FakeAgentAdapter.calls.clear()
        self.store = Store(self.home / "chorastra.db")
        self.cfg = {"providers": {"fake": {"enabled": True, "data": ["personal"]}}, "allow_commercial": False}

    def tearDown(self):
        self.tmp.cleanup()

    def cli(self, *argv):
        import contextlib, io, os
        from unittest import mock
        from chorastra.cli import main
        with override_env("CHORASTRA_HOME", str(self.home)), \
                contextlib.redirect_stdout(io.StringIO()) as out:
            return main(list(argv)), out.getvalue()

    def test_plan_mode_then_approval_runs_editing_and_is_logged(self):
        from chorastra import agent
        tid = agent.run_agent(self.store, self.cfg, self.home, self.repo, "Crea hola.txt", "fake",
                              adapter=self.Fake())             # new project: "preguntar" mode
        first = self.Fake.calls[-1]
        self.assertEqual(first["modo"], "preguntar")
        self.assertIn("Do not edit files.", first["prompt"])
        new = agent.approve_plan(self.store, self.cfg, self.home, tid, adapter=self.Fake())
        self.assertEqual(self.Fake.calls[-1]["modo"], "edicion")
        self.assertIn("Approved plan:", self.Fake.calls[-1]["prompt"])
        self.assertNotEqual(new, tid)
        rows = permissions.listar(self.store)
        self.assertEqual([(r["accion"], r["task_id"], r["nueva"]) for r in rows], [("plan", tid, new)])
        with self.assertRaises(PolicyError):                    # an already executed plan cannot be approved twice
            agent.approve_plan(self.store, self.cfg, self.home, new, adapter=self.Fake())

    def test_irreversible_actions_need_si_and_leave_a_record(self):
        from chorastra import agent
        permissions.set_(self.home, "general", modo="edicion")
        tid = agent.run_agent(self.store, self.cfg, self.home, self.repo, "Crea hola.txt", "fake", adapter=self.Fake())
        self.assertEqual(self.cli("aplicar", tid)[0], 3)
        self.assertEqual(self.cli("descartar", tid)[0], 3)
        self.assertFalse((self.repo / "hola.txt").exists())
        self.assertTrue(Path(agent.info_of(self.store, tid)["work"]).exists())
        self.assertEqual(self.cli("aplicar", tid, "--si")[0], 0)
        self.assertEqual(self.cli("descartar", tid, "--si")[0], 0)
        rc, out = self.cli("aprobaciones")
        self.assertEqual(rc, 0)
        self.assertIn("aplicar", out)
        self.assertIn("descartar", out)
        rc, out = self.cli("permisos", "general")
        self.assertIn("claude: --permission-mode acceptEdits --tools Read,Edit,Write,Glob,Grep", out)


if __name__ == "__main__":
    unittest.main()
