"""V8 (E2): `--find auto` pone primero los símbolos que nombra la pregunta, también por raíz española
(«audita» → `auditoria`), sin que un concepto con muchos nombres (`*_argv`) deje fuera a otro."""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from synodia.context import pick_symbols, select, symbol_terms  # noqa: E402

Q = "¿Cómo se registra y se audita el argv de cada intento? Cita archivos y funciones."


def repo_sintetico(base: Path) -> Path:
    repo = base / "r"
    (repo / "pkg").mkdir(parents=True)
    (repo / "tests").mkdir()
    argv = "".join(f'def {n}_argv(x):\n    """Registra el argv de la llamada."""\n    return x\n\n\n'
                   for n in ("build", "dump", "emit", "fmt", "show"))
    (repo / "pkg" / "ui.py").write_text(argv, encoding="utf-8")
    (repo / "pkg" / "revision.py").write_text(
        'def auditoria(filas):\n    """Audita las llamadas guardadas."""\n    return [f for f in filas if f]\n',
        encoding="utf-8")
    for m in ("a", "b", "c"):     # nombre genérico: definido en 3 archivos, no gana por la raíz «regis»
        (repo / "pkg" / f"cli_{m}.py").write_text('def register(sub):\n    """Añade el subcomando."""\n'
                                                   '    return sub\n', encoding="utf-8")
    for m in ("agent_a", "AgentB", "run_agent"):   # raíz común a 3 nombres: no distingue
        (repo / "pkg" / f"{m.lower()}.py").write_text(f'def {m}():\n    """Sin relación."""\n', encoding="utf-8")
    (repo / "tests" / "test_revision.py").write_text(
        "from pkg.revision import auditoria\n\n\ndef test_auditoria():\n"
        + "".join("    assert auditoria([1]) == [1]\n" for _ in range(6)), encoding="utf-8")
    for args in (["init", "-q"], ["add", "-A"],
                 ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "b"]):
        subprocess.run(["git", "-C", str(repo), *args], check=True, stdin=subprocess.DEVNULL,
                       capture_output=True)
    return repo


class TestFindAutoV8(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls._tmp = tempfile.TemporaryDirectory()
        cls.repo = repo_sintetico(Path(cls._tmp.name))

    @classmethod
    def tearDownClass(cls):
        cls._tmp.cleanup()

    def test_cada_concepto_pone_su_mejor_simbolo(self):
        hits = symbol_terms(Q, self.repo, max_terms=4)
        names = [n for n, _ in hits]
        self.assertIn("auditoria", names)                     # raíz «audit»: antes sumaba 1 y quedaba fuera
        self.assertEqual(dict(hits)["auditoria"], 3)          # 2 por el nombre + 1 por el docstring
        self.assertEqual(sum(n.endswith("_argv") for n in names), 3)   # los *_argv (4 puntos) no lo desplazan
        self.assertEqual(hits[0][1], 4)                        # el orden sigue siendo por puntuación
        self.assertEqual(pick_symbols(hits), names)

    def test_nombres_genericos_y_raices_comunes_no_puntuan_por_raiz(self):
        names = [n for n, _ in symbol_terms(Q, self.repo, max_terms=10)]
        self.assertNotIn("register", names)
        self.assertEqual(symbol_terms("¿Dónde se valida el agente?", self.repo), [])

    def test_la_definicion_entra_antes_que_las_pruebas(self):
        sel = select(self.repo, ["auditoria"], budget=200)
        self.assertEqual([c["spec"] for c in sel["chosen"]], ["pkg/revision.py:1-3"])
        self.assertTrue(any(c["spec"].startswith("tests/") for c in sel["omitted"]))


if __name__ == "__main__":
    unittest.main()
