"""Tests for chorastra.assistant and the `chorastra nuevo` subcommand."""
from __future__ import annotations

import contextlib
import io
import shutil
import tempfile
import unittest
from pathlib import Path

from chorastra.assistant import aplicar, diagnosticar
from chorastra.cli import main as cli_main


def _snapshot(root: Path) -> dict[str, tuple[int, int]]:
    snap: dict[str, tuple[int, int]] = {}
    if not root.exists():
        return snap
    for p in sorted(root.rglob("*")):
        rel = str(p.relative_to(root))
        st = p.stat()
        snap[rel] = (st.st_size, st.st_mtime_ns)
    return snap


class TestAsistente(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_01_carpeta_nueva_vacia(self) -> None:
        diag = diagnosticar(self.root, {"language": "es"})
        self.assertEqual(diag["estado"], "nueva")
        tipos = {(p["tipo"], p["ruta"]) for p in diag["propuestas"]}
        self.assertIn(("crear", "AGENTS.md"), tipos)
        self.assertIn(("crear", ".gitignore"), tipos)
        self.assertIn(("crear", "docs/DECISIONES.md"), tipos)
        self.assertIn(("crear", "tasks/EJEMPLO.json"), tipos)
        self.assertIn(("git_init", ".git"), tipos)

    def test_02_carpeta_inexistente_es_nueva(self) -> None:
        diag = diagnosticar(self.root / "no_existe")
        self.assertEqual(diag["estado"], "nueva")

    def test_03_carpeta_desordenada(self) -> None:
        for i in range(15):
            (self.root / f"archivo_{i}.txt").write_text("x", encoding="utf-8")
        (self.root / "notas.md").write_text("# notas\n", encoding="utf-8")
        (self.root / "test_x.py").write_text("def test_ok(): pass\n", encoding="utf-8")

        diag = diagnosticar(self.root)
        self.assertEqual(diag["estado"], "desordenada")
        movs = {(p["origen"], p["destino"]) for p in diag["propuestas"] if p["tipo"] == "mover"}
        self.assertIn(("notas.md", "docs/notas.md"), movs)
        self.assertIn(("test_x.py", "tests/test_x.py"), movs)

    def test_04_carpeta_ordenada(self) -> None:
        (self.root / "AGENTS.md").write_text("# Proyecto\nCorto.\n", encoding="utf-8")
        (self.root / ".git").mkdir()
        (self.root / ".gitignore").write_text(".state/\n.env\n", encoding="utf-8")
        (self.root / "docs").mkdir()
        (self.root / "docs" / "DECISIONES.md").write_text("# Decisiones\n", encoding="utf-8")

        diag = diagnosticar(self.root)
        self.assertEqual(diag["estado"], "ordenada")

    def test_05_aviso_claude_md_junto_a_agents(self) -> None:
        (self.root / "AGENTS.md").write_text("# A\n", encoding="utf-8")
        (self.root / "CLAUDE.md").write_text("# C\n", encoding="utf-8")
        diag = diagnosticar(self.root)
        avisos = [h for h in diag["hallazgos"] if not h["ok"] and "CLAUDE.md" in h["texto"]]
        self.assertTrue(avisos)

    def test_06_agents_largo_no_es_ordenada(self) -> None:
        (self.root / "AGENTS.md").write_text("\n".join(f"linea {i}" for i in range(65)), encoding="utf-8")
        (self.root / ".git").mkdir()
        (self.root / ".gitignore").write_text(".state/\n.env\n", encoding="utf-8")
        (self.root / "docs").mkdir()
        diag = diagnosticar(self.root)
        self.assertEqual(diag["estado"], "desordenada")

    def test_07_diagnosticar_no_modifica_nada(self) -> None:
        (self.root / "README.md").write_text("# Hola\n", encoding="utf-8")
        antes = _snapshot(self.root)
        diagnosticar(self.root)
        despues = _snapshot(self.root)
        self.assertEqual(antes, despues)

    def test_08_aplicar_sin_aprobadas_no_hace_nada(self) -> None:
        diag = diagnosticar(self.root)
        antes = _snapshot(self.root)
        res = aplicar(self.root, diag, set())
        self.assertEqual(res, [])
        self.assertEqual(antes, _snapshot(self.root))

    def test_09_aplicar_crear_no_sobrescribe_existente(self) -> None:
        diag = diagnosticar(self.root)
        prop_agents = next(p for p in diag["propuestas"] if p["ruta"] == "AGENTS.md")
        (self.root / "AGENTS.md").write_text("MI CONTENIDO", encoding="utf-8")

        res = aplicar(self.root, diag, {prop_agents["n"]})
        self.assertEqual(len(res), 1)
        self.assertFalse(res[0]["hecho"])
        self.assertEqual((self.root / "AGENTS.md").read_text(encoding="utf-8"), "MI CONTENIDO")

    def test_10_aplicar_crear_aprobado_escribe_archivo(self) -> None:
        diag = diagnosticar(self.root)
        prop_gi = next(p for p in diag["propuestas"] if p["ruta"] == ".gitignore")
        res = aplicar(self.root, diag, {prop_gi["n"]})
        self.assertTrue(res[0]["hecho"])
        self.assertTrue((self.root / ".gitignore").is_file())

    def test_11_aplicar_mover_solo_aprobado_y_no_pisa_destino(self) -> None:
        (self.root / "notas.md").write_text("origen", encoding="utf-8")
        (self.root / "test_x.py").write_text("test", encoding="utf-8")
        (self.root / "docs").mkdir()
        (self.root / "docs" / "notas.md").write_text("destino_existente", encoding="utf-8")

        diag = diagnosticar(self.root)
        p_md = next(p for p in diag["propuestas"] if p.get("origen") == "notas.md")
        res = aplicar(self.root, diag, {p_md["n"]})
        self.assertFalse(res[0]["hecho"])
        self.assertEqual((self.root / "docs" / "notas.md").read_text(encoding="utf-8"), "destino_existente")
        self.assertTrue((self.root / "notas.md").is_file())
        self.assertTrue((self.root / "test_x.py").is_file())

    def test_12_git_init_aprobado(self) -> None:
        if shutil.which("git") is None:
            self.skipTest("git no está en el PATH")
        diag = diagnosticar(self.root)
        p_git = next(p for p in diag["propuestas"] if p["tipo"] == "git_init")
        res = aplicar(self.root, diag, {p_git["n"]})
        self.assertTrue(res[0]["hecho"])
        self.assertTrue((self.root / ".git").exists())

    def test_13_cli_sin_si_no_escribe(self) -> None:
        antes = _snapshot(self.root)
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = cli_main(["nuevo", str(self.root), "--aprobar", "1"])
        self.assertEqual(rc, 0)
        self.assertEqual(antes, _snapshot(self.root))
        from chorastra import messages
        expected_status = messages.text("init_status_new")
        self.assertIn(messages.text("cli_new_status", status=expected_status), buf.getvalue())

    def test_14_cli_con_aprobar_y_si_aplica_solo_esa(self) -> None:
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = cli_main(["nuevo", str(self.root), "--aprobar", "1", "--si"])
        self.assertEqual(rc, 0)
        self.assertTrue((self.root / "AGENTS.md").is_file())
        self.assertFalse((self.root / ".gitignore").exists())


class TestAsistenteGuardas(unittest.TestCase):
    def test_propuesta_manipulada_no_escapa_de_la_carpeta(self):
        from chorastra.policy import PolicyError
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "p"
            root.mkdir()
            diag = {"propuestas": [{"n": 1, "tipo": "crear", "ruta": "../fuera.md", "contenido": "x"}]}
            with self.assertRaises(PolicyError):
                aplicar(root, diag, {1})
            self.assertFalse((Path(tmp) / "fuera.md").exists())

    def test_aprobar_invalido_o_inexistente_no_escribe(self):
        with tempfile.TemporaryDirectory() as tmp:
            antes = _snapshot(Path(tmp))
            for val in ("1,x", "99"):
                with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                    rc = cli_main(["nuevo", tmp, "--aprobar", val, "--si"])
                self.assertNotEqual(rc, 0)
            self.assertEqual(antes, _snapshot(Path(tmp)))


if __name__ == "__main__":
    unittest.main()
