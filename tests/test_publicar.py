"""The public version is produced by export with a fresh history, excluding .publicignore entries and private markers."""
import importlib.util
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("publicar", ROOT / "scripts" / "publicar.py")
publicar = importlib.util.module_from_spec(spec)
spec.loader.exec_module(publicar)


def git(cwd, *args):
    return subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True, check=True).stdout


class Publicar(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name) / "repo"
        self.root.mkdir()
        git(self.root, "init", "-q", "-b", "main")
        git(self.root, "config", "user.email", "persona@example.com")
        git(self.root, "config", "user.name", "Persona")
        files = {
            ".publicignore": "privado.md\nnotas/\n",
            "README.md": "Chorastra\n",
            "privado.md": "ruta C:\\Users\\Persona\\x\n",
            "notas/a.md": "algo PROYECTOX\n",
            "codigo.py": "x = 1\n",
            "prueba.py": 'k = "-----BEGIN RSA PRIVATE KEY-----"  # publico-ok\n',
        }
        for rel, text in files.items():
            (self.root / rel).parent.mkdir(parents=True, exist_ok=True)
            (self.root / rel).write_text(text, encoding="utf-8")
        git(self.root, "add", "-A")
        git(self.root, "commit", "-q", "-m", "historia privada")
        self.marks = ["C:\\Users\\Persona", "persona@example.com", "PROYECTOX"]

    def tearDown(self):
        self.tmp.cleanup()

    def test_excluye_lo_privado_y_acepta_publico_ok(self):
        r = publicar.plan(self.root, self.marks)
        self.assertNotIn("privado.md", r["public"])
        self.assertNotIn("notas/a.md", r["public"])
        self.assertIn("codigo.py", r["public"])
        self.assertEqual(r["findings"], [])

    def test_marca_en_lo_publico_bloquea_la_exportacion(self):
        (self.root / "codigo.py").write_text("# persona@example.com\nsk-" + "a" * 24 + "\n", encoding="utf-8")
        git(self.root, "commit", "-qam", "fuga")
        r = publicar.plan(self.root, self.marks)
        kinds = sorted(f[2] for f in r["findings"])
        self.assertEqual(kinds, ["marca privada «persona@example.com»", "posible secreto"])
        with self.assertRaises(SystemExit):
            publicar.export(self.root, Path(self.tmp.name) / "pub", r)
        self.assertFalse((Path(self.tmp.name) / "pub").exists())

    def test_exporta_con_historia_nueva(self):
        dest = Path(self.tmp.name) / "pub"
        publicar.export(self.root, dest, publicar.plan(self.root, self.marks), "Pub <pub@example.com>")
        self.assertFalse((dest / "privado.md").exists())
        self.assertTrue((dest / "codigo.py").exists())
        log = git(dest, "log", "--format=%an|%s")
        self.assertEqual(log.strip(), "Pub|Initial public snapshot")   # without the private history

    def test_public_checkout_ignores_private_files_without_publishing_them(self):
        dest = Path(self.tmp.name) / "pub"
        publicar.export(self.root, dest, publicar.plan(self.root, self.marks), "Pub <pub@example.com>")
        (dest / "privado.md").write_text("solo para el dueño\n", encoding="utf-8")
        self.assertEqual(git(dest, "status", "--porcelain").strip(), "")
        self.assertNotIn("privado.md", git(dest, "ls-files"))

    def test_detecta_carpeta_personal_y_correo(self):
        marks = publicar.markers(self.root, home=Path("C:\\Users\\Persona"), email="persona@example.com")
        for m in ("C:\\Users\\Persona", "C:/Users/Persona", "/c/Users/Persona", "persona@example.com"):
            self.assertIn(m, marks)


if __name__ == "__main__":
    unittest.main()
