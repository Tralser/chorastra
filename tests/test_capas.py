import os
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from synodia.capas import leer_resumen, paquete, ratio, resumen_extractivo
from synodia.store import Store


def _turno(idx: int, q: str | None = None, a: str | None = None, prov: str = "local") -> dict:
    return {
        "id": f"t{idx}",
        "q": q if q is not None else f"Pregunta unica numero {idx}",
        "a": a if a is not None else f"Respuesta detallada del turno {idx}.",
        "prov": prov,
    }


class CapasTests(unittest.TestCase):
    def test_1_sin_resumen_tres_turnos_normal_no_pliega(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "synodia.db")
            turnos = [_turno(1), _turno(2), _turno(3)]

            p = paquete(store, "proj", "sess", "siguiente paso", turnos, presupuesto="normal")

            self.assertIsNone(p["resumen"])
            self.assertEqual(p["literal_ids"], ["t1", "t2", "t3"])
            self.assertEqual(p["recuperados_ids"], [])
            self.assertIsNone(leer_resumen(store, "proj", "sess"))
            self.assertEqual(store.query("SELECT * FROM session_summary"), [])

    def test_2_ocho_y_nueve_turnos_append_only_sin_replegar(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "synodia.db")
            llamadas: list[tuple[str, list[dict], int]] = []

            def resumidor_falso(previo: str, a_plegar: list[dict], max_chars: int) -> tuple[str, str]:
                llamadas.append((previo, a_plegar, max_chars))
                ids = ",".join(t["id"] for t in a_plegar)
                return f"Resumen acumulado: {ids}", "falso"

            turnos8 = [_turno(i) for i in range(1, 9)]
            p8 = paquete(
                store,
                "proj",
                "sess",
                "siguiente accion",
                turnos8,
                presupuesto="normal",
                resumidor=resumidor_falso,
            )

            self.assertEqual(len(llamadas), 1)
            self.assertEqual(p8["literal_ids"], ["t5", "t6", "t7", "t8"])
            self.assertEqual(p8["resumen"]["covered"], 4)
            self.assertTrue(p8["resumen"]["actualizado"])

            turnos9 = turnos8 + [_turno(9)]
            p9 = paquete(
                store,
                "proj",
                "sess",
                "siguiente accion",
                turnos9,
                presupuesto="normal",
                resumidor=resumidor_falso,
            )

            self.assertEqual(len(llamadas), 1)
            self.assertEqual(p9["literal_ids"], ["t5", "t6", "t7", "t8", "t9"])
            self.assertFalse(p9["resumen"]["actualizado"])
            self.assertEqual(p9["recuperados_ids"], [])
            self.assertTrue(p9["text"].startswith(p8["text"]))
            sufijo = p9["text"][len(p8["text"]) :].lstrip("\n")
            self.assertTrue(sufijo.startswith("### Turno 9\n"))

    def test_3_doce_turnos_vuelve_a_plegar_con_resumen_previo(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "synodia.db")
            llamadas: list[tuple[str, list[dict], int]] = []

            def resumidor_falso(previo: str, a_plegar: list[dict], max_chars: int) -> tuple[str, str]:
                llamadas.append((previo, a_plegar, max_chars))
                ids = ",".join(t["id"] for t in a_plegar)
                base = f"{previo} | " if previo else ""
                return f"{base}{ids}", "falso"

            turnos8 = [_turno(i) for i in range(1, 9)]
            p8 = paquete(
                store, "proj", "sess", "estado", turnos8, presupuesto="normal", resumidor=resumidor_falso
            )
            turnos12 = turnos8 + [_turno(i) for i in range(9, 13)]
            p12 = paquete(
                store, "proj", "sess", "estado", turnos12, presupuesto="normal", resumidor=resumidor_falso
            )

            self.assertEqual(len(llamadas), 2)
            self.assertEqual(llamadas[1][0], "t1,t2,t3,t4")
            self.assertEqual([t["id"] for t in llamadas[1][1]], ["t5", "t6", "t7", "t8"])
            self.assertEqual(p12["resumen"]["covered"], 8)
            self.assertEqual(p12["resumen"]["upto"], "t8")
            self.assertTrue(p12["resumen"]["actualizado"])
            self.assertEqual(p12["literal_ids"], ["t9", "t10", "t11", "t12"])
            self.assertNotEqual(p8["resumen"]["upto"], p12["resumen"]["upto"])

    def test_4_resumidor_falla_y_recorte_a_max_resumen(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "synodia.db")
            turnos8 = [_turno(i) for i in range(1, 9)]

            def resumidor_roto(_previo: str, _a_plegar: list[dict], _max_chars: int) -> tuple[str, str]:
                raise RuntimeError("ollama desconectado")

            p_err = paquete(
                store, "proj", "sess", "consulta", turnos8, presupuesto="normal", resumidor=resumidor_roto
            )
            self.assertEqual(p_err["resumen"]["source"], "extractivo")
            self.assertIn("ollama desconectado", p_err["resumen_error"])

            def resumidor_vacio(_previo: str, _a_plegar: list[dict], _max_chars: int) -> tuple[str, str]:
                return "   ", "falso"

            p_vac = paquete(
                store, "proj", "s_vac", "consulta", turnos8, presupuesto="normal", resumidor=resumidor_vacio
            )
            self.assertEqual(p_vac["resumen"]["source"], "extractivo")
            self.assertIn("resumen_error", p_vac)

            def resumidor_largo(_previo: str, _a_plegar: list[dict], _max_chars: int) -> tuple[str, str]:
                return "A" * 5000, "falso"

            p_largo = paquete(
                store, "proj", "s_largo", "consulta", turnos8, presupuesto="normal", resumidor=resumidor_largo
            )
            guardado = leer_resumen(store, "proj", "s_largo")
            self.assertIsNotNone(guardado)
            self.assertEqual(len(guardado["text"]), 1500)
            self.assertTrue(guardado["text"].endswith("…"))
            self.assertIn(guardado["text"], p_largo["text"])

            ext, fuente = resumen_extractivo(
                "- antiguo → linea muy vieja",
                [_turno(10, q="nueva consulta", a="respuesta reciente")],
                max_chars=55,
            )
            self.assertEqual(fuente, "extractivo")
            self.assertLessEqual(len(ext), 55)
            self.assertIn("nueva consulta", ext)
            self.assertNotIn("antiguo", ext)

    def test_5_recuperacion_por_terminos(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "synodia.db")
            turnos = [
                _turno(1, q="Configurar sqlite y migracion", a="Tabla creada con exito."),
                _turno(2, q="Color del boton principal", a="Azul marino."),
                _turno(3, q="Indice en sqlite tras migracion", a="Mejora latencia de lectura."),
                _turno(4, q="Almuerzo del equipo", a="Empanadas."),
                _turno(5),
                _turno(6),
                _turno(7),
                _turno(8),
            ]

            p = paquete(
                store,
                "proj",
                "sess",
                "Como optimizar el indice sqlite en la migracion?",
                turnos,
                presupuesto="normal",
            )

            self.assertEqual(p["recuperados_ids"], ["t1", "t3"])
            self.assertNotIn("t2", p["recuperados_ids"])
            self.assertNotIn("t4", p["recuperados_ids"])
            self.assertIn("## Turnos antiguos relevantes (recuperados por búsqueda local)", p["text"])

    def test_6_recorte_presupuesto_orden_secciones_y_ratio(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "synodia.db")

            p_vacio = paquete(store, "proj", "vacio", "hola", [], presupuesto="normal", memoria="")
            self.assertEqual(p_vacio["text"], "")
            self.assertIsNone(ratio(p_vacio))

            with self.assertRaises(ValueError):
                paquete(store, "proj", "sess", "hola", [], presupuesto="desconocido")

            turnos = [
                _turno(1, q="Optimizar cache sqlite", a="Usar indice compuesto en sqlite."),
                _turno(2),
                _turno(3),
                _turno(4),
                _turno(5),
                _turno(6),
                _turno(7),
                _turno(8, q="Pregunta larga", a="Z" * 4000),
            ]
            p = paquete(
                store,
                "proj",
                "orden",
                "Como optimizar cache sqlite?",
                turnos,
                presupuesto="normal",
                memoria="No usar dependencias externas.",
            )
            self.assertIn(" … [recortado; el turno t8 está completo en local]", p["text"])

            cabeceras = [
                "## Memoria del proyecto",
                "## Resumen de la sesión (turnos 1–4)",
                "## Turnos recientes (literales)",
                "## Turnos antiguos relevantes (recuperados por búsqueda local)",
            ]
            posiciones = [p["text"].index(cab) for cab in cabeceras]
            self.assertEqual(posiciones, sorted(posiciones))

            turnos_20 = [
                _turno(
                    i,
                    q=f"Consulta numero {i} " + ("q" * 180),
                    a=f"Respuesta numero {i}. " + ("r" * 1775),
                )
                for i in range(1, 21)
            ]
            p_eco = paquete(
                store,
                "proj",
                "eco",
                "Consulta numero 1",
                turnos_20,
                presupuesto="economico",
                memoria="Regla breve.",
            )
            r = ratio(p_eco)
            self.assertIsNotNone(r)
            self.assertLess(r, 1 / 3)


if __name__ == "__main__":
    unittest.main()


class TestIntegracionSesion(unittest.TestCase):
    """Claude: integración de capas con las sesiones reales (tareas + intentos) y el resumidor local."""

    def setUp(self):
        import time as _t
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name)
        self.store = Store(self.home / "synodia.db")
        self.t0 = _t.time()

    def tearDown(self):
        self.tmp.cleanup()

    def turno(self, q, a, status="succeeded", meta=None):
        tid, (aid,) = self.store.create_task("ask", q, [{"provider": "fake"}],
                                             meta={"project": "p", "session": "s", **(meta or {})})
        self.store.attempt_finish(aid, status, output=a)
        return tid

    def test_turnos_utiles_y_paquete_con_memoria_de_proyecto(self):
        from synodia.sessions import paquete_sesion, turnos_capas
        bueno = self.turno("¿qué hace capas.py?", "Arma el paquete.")
        self.turno("pregunta rechazada", "mala", meta={"verdict": "rechazada"})
        self.turno("pregunta fallida", "", status="failed")
        self.assertEqual([t["id"] for t in turnos_capas(self.store, "p", "s")], [bueno])
        (self.home / "proyectos" / "p").mkdir(parents=True)
        (self.home / "proyectos" / "p" / "instrucciones.md").write_text("Responde breve.\n", encoding="utf-8")
        pk = paquete_sesion(self.store, {"session_summarizer": None}, self.home, "p", "s", "otra", registry={})
        self.assertTrue(pk["text"].startswith("## Memoria del proyecto\n### Instrucciones del proyecto\nResponde breve."))
        self.assertIn("Usuario: ¿qué hace capas.py?", pk["text"])
        self.assertNotIn("rechazada", pk["text"])

    def test_resumidor_local_quita_razonamiento_y_rechaza_comerciales(self):
        from synodia import adapters as ad
        from synodia.sessions import resumidor_local

        class Eco(ad.Adapter):
            name = "eco"

            def spec(self, prompt, model, resume=None, effort=None):
                code = "import json,sys; sys.stdin.read(); print(json.dumps({'output': '<think>x</think>- hecho A'}))"
                return ad.Spec([sys.executable, "-c", code], prompt, dict(os.environ))

            def parse(self, stdout, stderr, rc):
                return ad.HttpLocal("e", "http://127.0.0.1:1/", "m", "ollama").parse(stdout, stderr, rc)

        texto, fuente = resumidor_local(Eco())("", [{"q": "q", "a": "a"}], 500)
        self.assertEqual((texto, fuente), ("- hecho A", "local:eco"))
        with self.assertRaises(ValueError):
            resumidor_local(ad.Claude())
