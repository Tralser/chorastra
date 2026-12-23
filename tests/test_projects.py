import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from chorastra import messages
from chorastra.policy import PolicyError
from chorastra.projects import (
    agregar_conocimiento,
    buscar,
    carpeta,
    exportar,
    fijar,
    guardar_instrucciones,
    leer_instrucciones,
    listar_conocimiento,
    meta_sesiones,
    quitar_conocimiento,
    renombrar,
    seleccionar_conocimiento,
)
from chorastra.store import Store


class TestProyectosCarpetaEInstrucciones(unittest.TestCase):
    def test_carpeta_simple_y_especial(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            simple = carpeta(home, "proyecto_1.0-a")
            self.assertEqual(simple, home / "proyectos" / "proyecto_1.0-a")
            self.assertFalse(simple.exists())

            con_espacio = carpeta(home, "mi proyecto")
            con_dos_puntos = carpeta(home, "mi:proyecto")
            self.assertEqual(con_espacio, carpeta(home, "mi proyecto"))
            self.assertNotEqual(con_espacio, con_dos_puntos)
            self.assertTrue(con_espacio.name.startswith("mi_proyecto-"))
            self.assertFalse(con_espacio.exists())

            with self.assertRaises(PolicyError):
                carpeta(home, "")
            with self.assertRaises(PolicyError):
                carpeta(home, "malo/ruta")

    def test_instrucciones_ciclo_y_limite(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            self.assertEqual(leer_instrucciones(home, "demo"), "")
            self.assertFalse(carpeta(home, "demo").exists())

            guardar_instrucciones(home, "demo", "Regla con áéíóú")
            self.assertEqual(leer_instrucciones(home, "demo"), "Regla con áéíóú")
            self.assertTrue((carpeta(home, "demo") / "instrucciones.md").is_file())

            guardar_instrucciones(home, "demo", "")
            self.assertEqual(leer_instrucciones(home, "demo"), "")
            self.assertFalse((carpeta(home, "demo") / "instrucciones.md").exists())

            with self.assertRaises(PolicyError):
                guardar_instrucciones(home, "demo", "x" * 20_001)


class TestConocimiento(unittest.TestCase):
    def test_agregar_listar_dedup_renombrado_y_quitar(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / "home"
            origen_dir = Path(tmp) / "src"
            origen_dir.mkdir()

            f1 = origen_dir / "notas.md"
            f1.write_text("Contenido uno", encoding="utf-8")
            r1 = agregar_conocimiento(home, "p1", f1)
            self.assertEqual(r1["nombre"], "notas.md")

            # Same content: does not duplicate
            r1_dup = agregar_conocimiento(home, "p1", f1)
            self.assertEqual(r1_dup, r1)
            self.assertEqual(len(listar_conocimiento(home, "p1")), 1)

            # Different content, same name: -2
            f1.write_text("Contenido dos", encoding="utf-8")
            r2 = agregar_conocimiento(home, "p1", f1)
            self.assertEqual(r2["nombre"], "notas-2.md")

            lista = listar_conocimiento(home, "p1")
            self.assertEqual([item["nombre"] for item in lista], ["notas-2.md", "notas.md"])

            # Remove and reject malicious names
            self.assertTrue(quitar_conocimiento(home, "p1", "notas-2.md"))
            self.assertFalse(quitar_conocimiento(home, "p1", "no-existe.md"))
            for malo in ("../secreto.md", "sub/a.md", "sub\\a.md", "..", "a..b.md", ""):
                with self.assertRaises(PolicyError):
                    quitar_conocimiento(home, "p1", malo)

    def test_rechazos_extension_tamano_y_binario(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / "home"
            src = Path(tmp) / "src"
            src.mkdir()

            ext_mala = src / "programa.exe"
            ext_mala.write_text("hola", encoding="utf-8")
            with self.assertRaises(PolicyError):
                agregar_conocimiento(home, "p1", ext_mala)

            grande = src / "grande.txt"
            grande.write_bytes(b"a" * (512 * 1024 + 1))
            with self.assertRaises(PolicyError):
                agregar_conocimiento(home, "p1", grande)

            binario = src / "datos.txt"
            binario.write_bytes(b"\xff\xfe\x00\x01")
            with self.assertRaises(PolicyError):
                agregar_conocimiento(home, "p1", binario)

    def test_seleccionar_conocimiento_lineas_y_presupuesto(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / "home"
            src = Path(tmp) / "src"
            src.mkdir()

            doc = src / "guia.md"
            doc.write_text(
                "\n".join(
                    [
                        "Bloque introductorio sin relación.",
                        "",
                        "Arquitectura sqlite con sesiones persistentes.",
                        "Detalle adicional de tablas.",
                        "",
                        "Otro bloque sobre estilos visuales.",
                    ]
                ),
                encoding="utf-8",
            )
            agregar_conocimiento(home, "p1", doc)

            extra = src / "extra.py"
            extra.write_text(
                "def ayuda():\n    # arquitectura sqlite sesiones avanzada\n    pass\n",
                encoding="utf-8",
            )
            agregar_conocimiento(home, "p1", extra)

            res = seleccionar_conocimiento(
                home, "p1", "Cómo funciona la arquitectura sqlite de sesiones", presupuesto=4000
            )
            self.assertEqual(res["chars"], len(res["text"]))
            self.assertIn("## Project knowledge", res["text"])
            self.assertEqual(len(res["fragmentos"]), 2)
            self.assertEqual(res["fragmentos"][0]["nombre"], "extra.py")
            self.assertEqual(res["fragmentos"][0]["ini"], 1)
            self.assertEqual(res["fragmentos"][0]["fin"], 3)
            self.assertEqual(res["fragmentos"][1]["nombre"], "guia.md")
            # Contiguous short blocks are grouped up to ~800 characters: the whole file is one chunk.
            self.assertEqual(res["fragmentos"][1]["ini"], 1)
            self.assertEqual(res["fragmentos"][1]["fin"], 6)

            # Tight budget allows only one chunk (highest score first)
            acotado = seleccionar_conocimiento(
                home, "p1", "arquitectura sqlite sesiones", presupuesto=190
            )
            self.assertLessEqual(acotado["chars"], 190)
            self.assertEqual(len(acotado["fragmentos"]), 1)

            # Fewer than 2 matches -> empty
            vacio = seleccionar_conocimiento(home, "p1", "arquitectura", presupuesto=4000)
            self.assertEqual(vacio, {"text": "", "chars": 0, "fragmentos": []})


class TestKnowledgeLinks(unittest.TestCase):
    def test_a_link_in_place_of_the_knowledge_folder_is_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            home, outside = Path(tmp) / "home", Path(tmp) / "outside"
            outside.mkdir()
            (outside / "notes.md").write_text("release schedule for the harbor project", encoding="utf-8")
            source = Path(tmp) / "guide.md"
            source.write_text("guide", encoding="utf-8")
            folder = carpeta(home, "demo")
            folder.mkdir(parents=True)
            link = folder / "conocimiento"
            if os.name == "nt":            # a junction needs no special permission
                subprocess.run(["cmd", "/c", "mklink", "/J", str(link), str(outside)], check=True, capture_output=True)
            else:
                link.symlink_to(outside, target_is_directory=True)
            for action in (lambda: agregar_conocimiento(home, "demo", source),
                           lambda: listar_conocimiento(home, "demo"),
                           lambda: quitar_conocimiento(home, "demo", "notes.md"),
                           lambda: seleccionar_conocimiento(home, "demo", "harbor release schedule")):
                with self.assertRaises(PolicyError):
                    action()
            self.assertEqual([p.name for p in outside.iterdir()], ["notes.md"])
            os.rmdir(link) if os.name == "nt" else link.unlink()


class TestChatsBuscarYExportar(unittest.TestCase):
    def test_renombrar_fijar_y_meta(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "chorastra.db")
            self.assertEqual(meta_sesiones(store), {})

            renombrar(store, "proj", "s1", "  Mi sesión inicial  ")
            fijar(store, "proj", "s1", True)
            meta = meta_sesiones(store)
            self.assertEqual(
                meta[("proj", "s1")],
                {"title": "Mi sesión inicial", "pinned": True, "estado": None},
            )

            fijar(store, "proj", "s1", False)
            self.assertEqual(
                meta_sesiones(store)[("proj", "s1")],
                {"title": "Mi sesión inicial", "pinned": False, "estado": None},
            )

            with self.assertRaises(PolicyError):
                renombrar(store, "proj", "s1", "   ")
            with self.assertRaises(PolicyError):
                renombrar(store, "proj", "s1", "a" * 81)

    def test_buscar_tildes_campos_orden_limite_y_proyecto(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "chorastra.db")

            with self.assertRaises(PolicyError):
                buscar(store, "a")

            t1, a1 = store.create_task(
                "ask",
                "Pregunta sobre el árbol binario",
                [{"provider": "fake"}],
                meta={"project": "p1", "session": "s1"},
            )
            store.attempt_finish(a1[0], "succeeded", output="Respuesta sin coincidencia")
            time.sleep(0.02)

            t2, a2 = store.create_task(
                "ask",
                "Consulta general",
                [{"provider": "fake"}],
                meta={"project": "p2", "session": "s2"},
            )
            texto_largo = ("x" * 70) + " configuración del ÁRBOL balanceado " + ("y" * 70)
            store.attempt_finish(a2[0], "succeeded", output=texto_largo)
            time.sleep(0.02)

            renombrar(store, "p1", "s1", "Sesión sobre Árboles")

            res = buscar(store, "arbol")
            self.assertEqual([r["campo"] for r in res], ["titulo", "respuesta", "pregunta"])
            self.assertIsNone(res[0]["task_id"])
            self.assertEqual(res[1]["task_id"], t2)
            self.assertTrue(res[1]["fragmento"].startswith("…"))
            self.assertTrue(res[1]["fragmento"].endswith("…"))
            self.assertEqual(res[2]["task_id"], t1)

            solo_p1 = buscar(store, "arbol", project="p1")
            self.assertTrue(all(r["project"] == "p1" for r in solo_p1))
            self.assertEqual(len(solo_p1), 2)

            limitado = buscar(store, "arbol", limite=2)
            self.assertEqual(len(limitado), 2)

    def test_exportar_orden_turno_fallido_y_titulo(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "chorastra.db")
            renombrar(store, "proj", "s1", "Diseño final")

            t1, a1 = store.create_task(
                "ask",
                "Primera pregunta",
                [{"provider": "fake"}],
                meta={"project": "proj", "session": "s1"},
            )
            respuesta_larga = "R" * 300
            store.attempt_finish(a1[0], "succeeded", output=respuesta_larga)
            time.sleep(0.02)

            t2, a2 = store.create_task(
                "ask",
                "Segunda pregunta",
                [{"provider": "fake"}],
                meta={"project": "proj", "session": "s1"},
            )
            store.attempt_finish(a2[0], "failed", output="error interno")

            md = exportar(store, "proj", "s1")
            self.assertIn("# Diseño final", md)
            self.assertIn(messages.text("export_header", project="proj", session="s1"), md)
            self.assertIn(messages.text("export_turn", number=1, date=""), md)
            self.assertIn(messages.text("export_turn", number=2, date=""), md)
            self.assertLess(md.index(messages.text("export_turn", number=1, date="")),
                            md.index(messages.text("export_turn", number=2, date="")))
            self.assertIn(messages.text("export_answer", provider="fake"), md)
            self.assertIn(respuesta_larga, md)
            self.assertIn(messages.text("export_no_answer", state="failed")[:10], md)

            # Without a custom title, uses the session name
            md_sin_titulo = exportar(store, "proj", "s2")
            self.assertTrue(md_sin_titulo.startswith("# s2\n"))


if __name__ == "__main__":
    unittest.main()


class TestTroceo(unittest.TestCase):
    """Blocks that together exceed ~800 characters are split while preserving their line numbers."""

    def test_bloques_largos_se_separan_con_lineas_correctas(self):
        from chorastra.projects import _trocear_archivo
        largo = "relleno " * 70
        texto = "\n".join([largo, "", "arquitectura sqlite", largo, "", largo])
        frs = _trocear_archivo("a.md", texto)
        self.assertEqual([(f["ini"], f["fin"]) for f in frs], [(1, 1), (3, 4), (6, 6)])


class TestCredenciales(unittest.TestCase):
    def test_protected_source_is_rejected_before_resolving(self):
        from unittest.mock import patch

        from chorastra.policy import PolicyError
        from chorastra.projects import agregar_conocimiento

        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            source = home / "Windows" / "System32" / "example.txt"
            resolve = Path.resolve

            def resolve_checked(path, *args, **kwargs):
                if path == source:
                    self.fail("A protected input path must be rejected before resolution")
                return resolve(path, *args, **kwargs)

            with patch.object(Path, "resolve", resolve_checked), self.assertRaises(PolicyError):
                agregar_conocimiento(home, "demo", source)

    def test_archivo_protegido_no_se_copia(self):
        from chorastra.policy import PolicyError
        from chorastra.projects import agregar_conocimiento, listar_conocimiento
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / "home"
            sec = Path(tmp) / ".ssh"
            sec.mkdir()
            (sec / "config.json").write_text("{}", encoding="utf-8")
            with self.assertRaises(PolicyError):
                agregar_conocimiento(home, "p1", sec / "config.json")
            (Path(tmp) / "api_token.txt").write_text("x", encoding="utf-8")
            with self.assertRaises(PolicyError):
                agregar_conocimiento(home, "p1", Path(tmp) / "api_token.txt")
            self.assertEqual(listar_conocimiento(home, "p1"), [])
