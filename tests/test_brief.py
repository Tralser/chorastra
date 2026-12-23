"""Tests for the live per-project brief."""

import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock

from chorastra import brief
from chorastra.policy import PolicyError
from chorastra.projects import carpeta


class TestFicha(unittest.TestCase):
    def setUp(self):
        self.temporal = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporal.cleanup)

        self.home = Path(self.temporal.name)
        self.p = "prueba"

        self.base = brief.render(
            {
                "Objetivo": "- Mantener el contexto del proyecto.",
                "Decisiones": "- Usar un modelo local.",
                "Hecho": "- Crear el proyecto.",
                "Pendiente": "- Revisar las pruebas.",
                "Archivos clave": "- chorastra/brief.py",
                "Reglas": "- No enviar datos al exterior.",
            }
        )

        self.eventos = [
            {
                "tipo": "plan",
                "objetivo": "Implementar la ficha. Revisar el resultado.",
                "resultado": "Implementación terminada.",
            }
        ]

    def test_constantes(self):
        self.assertEqual(
            brief.SECCIONES,
            (
                "Objetivo",
                "Decisiones",
                "Hecho",
                "Pendiente",
                "Archivos clave",
                "Reglas",
            ),
        )
        self.assertEqual(brief.MAX_CHARS, 2500)

        prompt = brief.PROMPT_RESUMIDOR.format(max_chars=2500)
        self.assertIn("2500", prompt)

        posiciones = [
            prompt.index(f"## {nombre}")
            for nombre in ("Goal", "Decisions", "Done", "Pending", "Key files", "Rules")
        ]
        self.assertEqual(posiciones, sorted(posiciones))

    def test_parse_secciones_conocidas_y_desconocidas(self):
        texto = (
            "Texto introductorio.\n"
            "## Objetivo\n"
            "- Primer objetivo.\n"
            "- Segundo objetivo.\n\n"
            "## Desconocida\n"
            "- Este contenido debe ignorarse.\n\n"
            "## Reglas\n"
            "- Trabajar en local.\n"
        )

        secciones = brief.parse(texto)

        self.assertEqual(tuple(secciones), brief.SECCIONES)
        self.assertEqual(
            secciones["Objetivo"],
            "- Primer objetivo.\n- Segundo objetivo.",
        )
        self.assertEqual(secciones["Reglas"], "- Trabajar en local.")
        self.assertEqual(secciones["Decisiones"], "")
        self.assertEqual(secciones["Hecho"], "")
        self.assertEqual(secciones["Pendiente"], "")
        self.assertEqual(secciones["Archivos clave"], "")
        self.assertNotIn("Desconocida", secciones)
        self.assertNotIn("ignorarse", brief.render(secciones))

    def test_parse_vacio(self):
        self.assertEqual(
            brief.parse(""),
            {nombre: "" for nombre in brief.SECCIONES},
        )

    def test_render_orden_y_formato(self):
        secciones = {
            "Reglas": "- Regla.",
            "Archivos clave": "- archivo.py",
            "Pendiente": "- Pendiente.",
            "Hecho": "- Terminado.",
            "Decisiones": "- Decisión.",
            "Objetivo": "- Objetivo.",
        }

        esperado = (
            "## Objetivo\n- Objetivo.\n\n"
            "## Decisiones\n- Decisión.\n\n"
            "## Hecho\n- Terminado.\n\n"
            "## Pendiente\n- Pendiente.\n\n"
            "## Archivos clave\n- archivo.py\n\n"
            "## Reglas\n- Regla."
        )

        self.assertEqual(brief.render(secciones), esperado)
        self.assertEqual(brief.parse(esperado), secciones)
        self.assertEqual(brief.render(brief.parse(esperado)), esperado)
        self.assertFalse(esperado.endswith("\n"))

    def test_render_incluye_secciones_vacias(self):
        texto = brief.render({"Objetivo": "- Uno."})

        for nombre in brief.SECCIONES:
            self.assertIn(f"## {nombre}", texto)

        self.assertEqual(brief.parse(texto)["Objetivo"], "- Uno.")
        self.assertEqual(brief.parse(texto)["Reglas"], "")
        self.assertFalse(texto.endswith("\n"))
        self.assertEqual(brief.render(brief.parse(texto)), texto)

    def test_render_recorta_sin_cortar_lineas(self):
        originales = [
            f"- Línea {i:03d} " + "x" * 100
            for i in range(60)
        ]

        texto = brief.render(
            {
                "Objetivo": "- Conservar este objetivo.",
                "Hecho": "\n".join(originales),
                "Reglas": "- Conservar esta regla.",
            }
        )

        self.assertLessEqual(len(texto), brief.MAX_CHARS)

        secciones = brief.parse(texto)
        resultado = secciones["Hecho"].splitlines()

        self.assertEqual(resultado[-1], "…")
        self.assertEqual(resultado[:-1], originales[:len(resultado) - 1])
        self.assertLess(len(resultado) - 1, len(originales))
        self.assertEqual(
            secciones["Objetivo"],
            "- Conservar este objetivo.",
        )
        self.assertEqual(secciones["Reglas"], "- Conservar esta regla.")
        self.assertEqual(brief.render(secciones), texto)

    def test_render_linea_individual_demasiado_larga(self):
        texto = brief.render(
            {
                "Objetivo": "- Objetivo breve.",
                "Hecho": "x" * 5000,
            }
        )

        self.assertLessEqual(len(texto), brief.MAX_CHARS)
        self.assertEqual(brief.parse(texto)["Hecho"], "…")
        self.assertEqual(
            brief.parse(texto)["Objetivo"],
            "- Objetivo breve.",
        )

    def test_render_recorta_varias_secciones(self):
        texto = brief.render(
            {
                "Decisiones": "\n".join(
                    f"- D{i} " + "d" * 100 for i in range(30)
                ),
                "Hecho": "\n".join(
                    f"- H{i} " + "h" * 100 for i in range(30)
                ),
                "Reglas": "- Regla breve.",
            }
        )

        secciones = brief.parse(texto)
        self.assertLessEqual(len(texto), brief.MAX_CHARS)
        self.assertTrue(secciones["Decisiones"].endswith("…"))
        self.assertTrue(secciones["Hecho"].endswith("…"))
        self.assertEqual(secciones["Reglas"], "- Regla breve.")

    def test_lectura_inicial(self):
        self.assertEqual(brief.leer(self.home, self.p), "")
        self.assertEqual(brief.historial(self.home, self.p), [])
        self.assertIsNone(brief.propuesta(self.home, self.p))

    def test_guardar_normaliza_y_valida(self):
        texto = "## Objetivo\n- Una tarea.\n\n## Otra\n- Ignorar."
        resultado = brief.guardar(self.home, self.p, texto)

        esperada = brief.render({"Objetivo": "- Una tarea."})

        self.assertEqual(brief.leer(self.home, self.p), esperada)
        self.assertEqual(resultado["chars"], len(esperada))
        self.assertEqual(resultado["fuente"], "humano")
        self.assertRegex(
            resultado["version"],
            r"^\d{8}-\d{6}-\d{6}$",
        )

        with self.assertRaises(TypeError):
            brief.guardar(self.home, self.p, None)

        self.assertEqual(brief.leer(self.home, self.p), esperada)

    def test_guardar_dos_veces_conserva_anterior(self):
        brief.guardar(self.home, self.p, self.base)
        self.assertEqual(brief.historial(self.home, self.p), [])

        nueva = brief.render({"Objetivo": "- Nuevo objetivo."})
        resultado = brief.guardar(
            self.home,
            self.p,
            nueva,
            fuente="qwen-4b",
        )

        versiones = brief.historial(self.home, self.p)

        self.assertEqual(len(versiones), 1)
        self.assertEqual(versiones[0]["chars"], len(self.base))
        self.assertEqual(
            brief.leer_version(
                self.home,
                self.p,
                versiones[0]["version"],
            ),
            self.base,
        )
        self.assertEqual(brief.leer(self.home, self.p), nueva)
        self.assertEqual(resultado["fuente"], "qwen-4b")
        self.assertEqual(resultado["chars"], len(nueva))

    def test_leer_version_invalida(self):
        versiones = [
            "",
            "../ficha",
            "../../secreto",
            "20261217-123456",
            "20261217-123456-123456.md",
            "20261217-123456-123456\n",
            "20261217-123456-123456/otro",
            None,
        ]

        for version in versiones:
            with self.subTest(version=version):
                with self.assertRaises(PolicyError):
                    brief.leer_version(self.home, self.p, version)

    def test_historial_maximo_30_versiones(self):
        guardadas = []

        for i in range(36):
            texto = brief.render({"Objetivo": f"- Versión {i}."})
            guardadas.append(texto)
            brief.guardar(self.home, self.p, texto)

        versiones = brief.historial(self.home, self.p)

        self.assertEqual(len(versiones), 30)

        nombres = [entrada["version"] for entrada in versiones]
        self.assertEqual(nombres, sorted(nombres, reverse=True))
        self.assertEqual(len(set(nombres)), 30)

        recuperadas = [
            brief.leer_version(self.home, self.p, version)
            for version in nombres
        ]

        self.assertEqual(recuperadas, list(reversed(guardadas[-31:-1])))
        self.assertEqual(brief.leer(self.home, self.p), guardadas[-1])

    def test_borrado_anterior_vacia(self):
        self.assertEqual(brief.borrado("", self.base), 0.0)
        self.assertEqual(
            brief.borrado(brief.render({}), self.base),
            0.0,
        )

    def test_borrado_cincuenta_por_ciento(self):
        anterior = "## Hecho\n- Configuración.\n- Pruebas."
        nueva = "## Hecho\n- configuracion."

        self.assertEqual(brief.borrado(anterior, nueva), 0.5)

    def test_borrado_ignora_cabeceras_y_movimientos(self):
        anterior = "## Pendiente\n- Revisar código.\n\n"
        nueva = "## Hecho\n- REVISAR CODIGO."

        self.assertEqual(brief.borrado(anterior, nueva), 0.0)
        self.assertEqual(brief.borrado(anterior, ""), 1.0)

    def test_actualizar_sin_resumidor(self):
        brief.guardar(self.home, self.p, self.base)

        resultado = brief.actualizar(
            self.home,
            self.p,
            self.eventos,
        )

        actual = brief.leer(self.home, self.p)
        secciones = brief.parse(actual)
        anteriores = brief.parse(self.base)

        self.assertEqual(resultado["estado"], "aplicada")
        self.assertEqual(resultado["fuente"], "extractivo")
        self.assertIsNone(resultado["error"])          # missing model is not a failure
        self.assertEqual(resultado["chars"], len(actual))
        self.assertIn(
            "- plan: Implementar la ficha.",
            secciones["Hecho"],
        )
        self.assertNotIn("Revisar el resultado.", secciones["Hecho"])

        for nombre in brief.SECCIONES:
            if nombre != "Hecho":
                self.assertEqual(secciones[nombre], anteriores[nombre])

        repetido = brief.actualizar(
            self.home,
            self.p,
            self.eventos,
        )

        self.assertEqual(repetido["estado"], "igual")
        self.assertEqual(repetido["fuente"], "extractivo")
        self.assertEqual(brief.leer(self.home, self.p), actual)
        self.assertEqual(
            secciones["Hecho"].count("- plan: Implementar la ficha."),
            1,
        )
        self.assertEqual(len(brief.historial(self.home, self.p)), 1)

    def test_extractivo_varios_eventos_y_limite_objetivo(self):
        eventos = [
            {
                "tipo": "agente",
                "objetivo": "A" * 300,
                "resultado": "Completado.",
            },
            {
                "tipo": "chat",
                "objetivo": "Resolver la duda. Segunda frase.",
                "resultado": "Sirvió.",
            },
            {
                "tipo": "chat",
                "objetivo": "Resolver la duda. Otra frase.",
                "resultado": "Sirvió.",
            },
        ]

        resultado = brief.actualizar(self.home, self.p, eventos)
        hecho = brief.parse(brief.leer(self.home, self.p))["Hecho"]

        self.assertEqual(resultado["estado"], "aplicada")
        self.assertEqual(
            hecho.splitlines(),
            [
                "- agente: " + "A" * 160,
                "- chat: Resolver la duda.",
            ],
        )

    def test_actualizar_con_resumidor_conservador(self):
        brief.guardar(self.home, self.p, self.base)

        secciones = brief.parse(self.base)
        secciones["Hecho"] += "\n- Implementar la ficha."
        esperada = brief.render(secciones)

        resumidor = Mock(return_value=(esperada, "qwen-4b"))

        resultado = brief.actualizar(
            self.home,
            self.p,
            self.eventos,
            resumidor=resumidor,
        )

        resumidor.assert_called_once_with(
            self.base,
            [
                {
                    "objective": "Implementar la ficha. Revisar el resultado.",
                    "answer": "Implementación terminada.",
                    "kind": "plan",
                }
            ],
            brief.MAX_CHARS,
        )

        self.assertEqual(
            resultado,
            {
                "estado": "aplicada",
                "fuente": "qwen-4b",
                "error": None,
                "chars": len(esperada),
            },
        )
        self.assertEqual(brief.leer(self.home, self.p), esperada)
        self.assertIsNone(brief.propuesta(self.home, self.p))

    def test_actualizar_recorta_resultado_a_1500(self):
        eventos = [
            {
                "tipo": "agente",
                "objetivo": "Realizar tarea.",
                "resultado": "x" * 2000,
            }
        ]

        resumidor = Mock(return_value=(self.base, "qwen-4b"))

        brief.actualizar(
            self.home,
            self.p,
            eventos,
            resumidor=resumidor,
        )

        resumidor.assert_called_once_with(
            "",
            [
                {
                    "objective": "Realizar tarea.",
                    "answer": "x" * 1500,
                    "kind": "agente",
                }
            ],
            brief.MAX_CHARS,
        )
        self.assertEqual(len(eventos[0]["resultado"]), 2000)

    def test_actualizar_resumidor_sin_cambios(self):
        brief.guardar(self.home, self.p, self.base)
        resumidor = Mock(return_value=(self.base, "qwen-4b"))

        resultado = brief.actualizar(
            self.home,
            self.p,
            self.eventos,
            resumidor=resumidor,
        )

        self.assertEqual(
            resultado,
            {
                "estado": "igual",
                "fuente": "qwen-4b",
                "error": None,
                "chars": len(self.base),
            },
        )
        self.assertEqual(brief.historial(self.home, self.p), [])
        self.assertIsNone(brief.propuesta(self.home, self.p))

    def test_actualizar_borrado_excesivo_y_aceptar(self):
        brief.guardar(self.home, self.p, self.base)

        reducida = brief.render(
            {"Objetivo": "- Mantener el contexto del proyecto."}
        )
        resumidor = Mock(return_value=(reducida, "qwen-4b"))

        resultado = brief.actualizar(
            self.home,
            self.p,
            self.eventos,
            resumidor=resumidor,
        )

        self.assertGreater(brief.borrado(self.base, reducida), 0.20)
        self.assertEqual(
            resultado,
            {
                "estado": "propuesta",
                "fuente": "qwen-4b",
                "error": None,
                "chars": len(reducida),
            },
        )
        self.assertEqual(brief.leer(self.home, self.p), self.base)
        self.assertEqual(brief.propuesta(self.home, self.p), reducida)
        self.assertEqual(brief.historial(self.home, self.p), [])

        aceptada = brief.aceptar_propuesta(self.home, self.p)

        self.assertEqual(aceptada["fuente"], "propuesta")
        self.assertEqual(aceptada["chars"], len(reducida))
        self.assertEqual(brief.leer(self.home, self.p), reducida)
        self.assertIsNone(brief.propuesta(self.home, self.p))

        versiones = brief.historial(self.home, self.p)
        self.assertEqual(len(versiones), 1)
        self.assertEqual(
            brief.leer_version(
                self.home,
                self.p,
                versiones[0]["version"],
            ),
            self.base,
        )

    def test_descartar_propuesta(self):
        brief.guardar(self.home, self.p, self.base)
        reducida = brief.render({"Hecho": "- Otra tarea."})
        resumidor = Mock(return_value=(reducida, "qwen-4b"))

        brief.actualizar(
            self.home,
            self.p,
            self.eventos,
            resumidor=resumidor,
        )

        self.assertEqual(brief.propuesta(self.home, self.p), reducida)

        brief.descartar_propuesta(self.home, self.p)
        brief.descartar_propuesta(self.home, self.p)

        self.assertIsNone(brief.propuesta(self.home, self.p))
        self.assertEqual(brief.leer(self.home, self.p), self.base)

    def test_borrado_exactamente_20_por_ciento_se_aplica(self):
        anterior = brief.render(
            {"Hecho": "\n".join(f"- Tarea {i}." for i in range(5))}
        )
        nueva = brief.render(
            {"Hecho": "\n".join(f"- Tarea {i}." for i in range(4))}
        )

        brief.guardar(self.home, self.p, anterior)
        resumidor = Mock(return_value=(nueva, "qwen-4b"))

        resultado = brief.actualizar(
            self.home,
            self.p,
            self.eventos,
            resumidor=resumidor,
        )

        self.assertEqual(brief.borrado(anterior, nueva), 0.20)
        self.assertEqual(resultado["estado"], "aplicada")
        self.assertEqual(brief.leer(self.home, self.p), nueva)
        self.assertIsNone(brief.propuesta(self.home, self.p))

    def test_actualizar_resumidor_con_excepcion(self):
        brief.guardar(self.home, self.p, self.base)
        resumidor = Mock(side_effect=RuntimeError("Modelo no disponible."))

        resultado = brief.actualizar(
            self.home,
            self.p,
            self.eventos,
            resumidor=resumidor,
        )

        actual = brief.leer(self.home, self.p)

        self.assertEqual(resultado["estado"], "aplicada")
        self.assertEqual(resultado["fuente"], "extractivo")
        self.assertTrue(resultado["error"])
        self.assertIn("Modelo no disponible", resultado["error"])
        self.assertEqual(resultado["chars"], len(actual))
        self.assertIn("- plan: Implementar la ficha.", actual)
        self.assertIn("- Usar un modelo local.", actual)

    def test_actualizar_resumidor_vacio(self):
        respuestas = [
            "",
            "   \n",
            "Texto sin secciones conocidas.",
            "## Desconocida\n- Algo.",
            brief.render({}),
        ]

        for i, respuesta in enumerate(respuestas):
            with self.subTest(respuesta=respuesta):
                proyecto = f"prueba{i}"
                resumidor = Mock(return_value=(respuesta, "qwen-4b"))

                resultado = brief.actualizar(
                    self.home,
                    proyecto,
                    self.eventos,
                    resumidor=resumidor,
                )

                self.assertEqual(resultado["estado"], "aplicada")
                self.assertEqual(resultado["fuente"], "extractivo")
                self.assertTrue(resultado["error"])
                self.assertIn(
                    "- plan: Implementar la ficha.",
                    brief.leer(self.home, proyecto),
                )

    def test_aislamiento_entre_proyectos(self):
        otro = "otro"
        brief.guardar(self.home, self.p, self.base)

        otra_ficha = brief.render({"Objetivo": "- Otro proyecto."})
        brief.guardar(self.home, otro, otra_ficha)

        resumidor = Mock(
            return_value=(brief.render({"Hecho": "- Cambio."}), "qwen-4b")
        )

        brief.actualizar(
            self.home,
            self.p,
            self.eventos,
            resumidor=resumidor,
        )

        self.assertIsNotNone(brief.propuesta(self.home, self.p))
        self.assertIsNone(brief.propuesta(self.home, otro))
        self.assertEqual(brief.leer(self.home, otro), otra_ficha)
        self.assertEqual(brief.historial(self.home, otro), [])

    def test_archivos_en_carpeta_del_proyecto(self):
        brief.guardar(self.home, self.p, self.base)
        brief.guardar(self.home, self.p, self.base)

        base = carpeta(self.home, self.p)

        self.assertTrue((base / "ficha.md").is_file())
        self.assertTrue((base / "ficha_hist").is_dir())
        self.assertEqual(len(list((base / "ficha_hist").glob("*.md"))), 1)
        self.assertEqual(list(base.rglob("*.tmp")), [])



class TestEvalRecuerda(unittest.TestCase):
    def test_two_independent_conditions_with_synthetic_project(self):
        from types import SimpleNamespace
        from chorastra.recall_eval import HECHOS, evaluar

        def responder(adapter, prompt):
            for tema, valor in HECHOS.items():
                if f"«{tema}»" in prompt:
                    return (valor if valor in prompt else "NO SÉ"), {}
            self.fail("Pregunta sintética desconocida")

        result = evaluar(SimpleNamespace(default_model="fake"), responder)
        self.assertEqual(result["preguntas"], 10)
        self.assertEqual(result["aciertos"], {"con_paquete": 10, "sin_paquete": 0})

    def test_every_heading_the_summarizer_is_asked_for_is_understood(self):
        headings = [line for line in brief.PROMPT_RESUMIDOR.splitlines() if line.startswith("## ")]
        self.assertEqual([brief.canonical_line(h) for h in headings], [f"## {name}" for name in brief.SECCIONES])
        self.assertEqual(brief.parse("## Objective\n- Ship it")["Objetivo"], "- Ship it")


if __name__ == "__main__":
    unittest.main()


class TestPaqueteDeProyecto(unittest.TestCase):
    """Instructions, project brief, and open notes are passed together to Chat, Plan, and Agent."""

    def test_memoria_proyecto_compone_las_tres_capas(self):
        from chorastra import projects
        from chorastra.sessions import memoria_proyecto
        from chorastra.store import Store
        with tempfile.TemporaryDirectory() as d:
            home = Path(d)
            st = Store(home / "s.db")
            self.assertEqual(memoria_proyecto(home, "p", st, "x"), "")
            projects.guardar_instrucciones(home, "p", "Responde breve.")
            brief.guardar(home, "p", "## Decisiones\n- La UI vive en ui_v2.js")
            st.add_note("rule", "Preserve protected folders", project="p")
            st.add_note("rule", "Nota de otro proyecto", project="q")
            m = memoria_proyecto(home, "p", st, "interfaz")
            self.assertLess(m.index("Responde breve."), m.index("La UI vive en ui_v2.js"))
            self.assertLess(m.index("La UI vive en ui_v2.js"), m.index("Preserve protected folders"))
            self.assertNotIn("otro proyecto", m)                       # nothing leaks across projects
            self.assertEqual(memoria_proyecto(home, "p"), m.split("\n\n### Project notes")[0])   # no store, no notes


class TestAgenteRecibeLaMemoria(unittest.TestCase):
    def test_prompt_del_agente_lleva_ficha(self):
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        from test_agent import FakeAgentAdapter, _git, _init_repo
        from chorastra import agent
        from chorastra.store import Store

        class Espia(FakeAgentAdapter):
            visto = None

            def spec(self, prompt, *a, **k):
                Espia.visto = prompt
                return super().spec(prompt, *a, **k)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp); repo, home = root / "repo", root / "home"
            home.mkdir(); _init_repo(repo)
            (repo / "README.md").write_text("hola\n", encoding="utf-8")
            _git(repo, "add", "-A"); _git(repo, "commit", "-m", "init")
            brief.guardar(home, "p", "## Pendiente\n- Integrar el paquete de proyecto")
            store = Store(home / "chorastra.db")
            cfg = {"providers": {"fake": {"enabled": True, "data": ["personal"]}}, "allow_commercial": False}
            tid = agent.run_agent(store, cfg, home, repo, "Crea hola.txt", "fake", adapter=Espia(), proyecto="p")
            self.assertIn("Integrar el paquete de proyecto", Espia.visto)
            self.assertIn("## Task\nCrea hola.txt", Espia.visto)
            agent.workcopy.discard(agent.info_of(store, tid), home=home)


class TestHechoSoloAplicado(unittest.TestCase):
    def test_extractivo_and_quitar_hecho_filter_unapplied_undone_and_unexecuted(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            p = "demo"
            eventos = [
                {"tipo": "agente", "objetivo": "Unapplied edit.", "resultado": "ok", "applied": False, "undone": False},
                {"tipo": "agente", "objetivo": "Undone edit.", "resultado": "ok", "applied": True, "undone": True},
                {"tipo": "agente", "objetivo": "Applied edit.", "resultado": "ok", "applied": True, "undone": False},
                {"tipo": "plan", "objetivo": "Unexecuted plan.", "resultado": "1. step", "ejecutado": False},
                {"tipo": "plan", "objetivo": "Executed plan.", "resultado": "1. step", "ejecutado": True},
            ]
            res = brief.actualizar(home, p, eventos)
            self.assertEqual(res["estado"], "aplicada")
            hecho = brief.parse(brief.leer(home, p))["Hecho"]
            self.assertNotIn("Unapplied edit.", hecho)
            self.assertNotIn("Undone edit.", hecho)
            self.assertNotIn("Unexecuted plan.", hecho)
            self.assertIn("- agente: Applied edit.", hecho)
            self.assertIn("- plan: Executed plan.", hecho)

            removed = brief.quitar_hecho(home, p, "Applied edit.", kind="agente")
            self.assertTrue(removed)
            hecho_after = brief.parse(brief.leer(home, p))["Hecho"]
            self.assertNotIn("Applied edit.", hecho_after)
            self.assertIn("- plan: Executed plan.", hecho_after)

    def test_elegibles_and_undo_remove_done_line(self):
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        from test_agent import _git, _init_repo
        from chorastra import brief_cli, ui_agent, workcopy
        from chorastra.store import Store

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo, home = root / "repo", root / "home"
            home.mkdir()
            _init_repo(repo)
            (repo / "hello.txt").write_text("before\n", encoding="utf-8")
            _git(repo, "add", "-A")
            _git(repo, "commit", "-m", "init")
            store = Store(home / "chorastra.db")

            t_unapplied, (a1,) = store.create_task(
                "agent", "Draft only edit", [{"provider": "fake", "simulated": False}],
                meta={"project": "demo"},
            )
            store.attempt_finish(a1, "succeeded", output="draft")

            t_applied, (a2,) = store.create_task(
                "agent", "Change hello text", [{"provider": "fake", "simulated": False}],
                meta={"project": "demo"},
            )
            store.attempt_finish(a2, "succeeded", output="done")
            info = workcopy.prepare(repo, home, t_applied)
            (Path(info["cwd"]) / "hello.txt").write_text("after\n", encoding="utf-8")
            store.set_meta(t_applied, "agent.workcopy", workcopy=info)
            _, cp_dir = workcopy.new_checkpoint_dir(home, t_applied)
            applied = workcopy.apply(info, {"hello.txt": None}, checkpoint_dir=cp_dir)
            store.set_meta(t_applied, "agent.applied", applied=applied, undone=None)

            self.assertEqual([r["id"] for r in brief_cli.elegibles(store, "demo")], [t_applied])
            brief_cli.actualizar_pendientes(home, store, {"ficha_resumidor": None}, "demo", registry={})
            self.assertIn("- agente: Change hello text", brief.parse(brief.leer(home, "demo"))["Hecho"])

            ui_agent.post_undo(store, home, t_applied)
            self.assertNotIn("Change hello text", brief.parse(brief.leer(home, "demo"))["Hecho"])
            self.assertEqual(brief_cli.elegibles(store, "demo"), [])

    def test_plan_with_code_steps_tracks_applied_steps_and_undo_removes_plan_lines(self):
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        from test_agent import _git, _init_repo
        from chorastra import brief_cli, ui_agent, workcopy
        from chorastra.store import Store

        # Defensive check: legacy "Previous step summary:" never lands in Done.
        legacy = [
            {
                "tipo": "agente",
                "objetivo": "Previous step summary:\nStep 1 ok\n\nTask:\nClean legacy edit.",
                "resultado": "ok",
                "applied": True,
                "undone": False,
            }
        ]
        with tempfile.TemporaryDirectory() as tmp2:
            brief.actualizar(Path(tmp2), "leg", legacy)
            hecho_leg = brief.parse(brief.leer(Path(tmp2), "leg"))["Hecho"]
            self.assertNotIn("Previous step summary:", hecho_leg)
            self.assertIn("- agente: Clean legacy edit.", hecho_leg)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo, home = root / "repo", root / "home"
            home.mkdir()
            _init_repo(repo)
            (repo / "greet.py").write_text("def g(): return 'old'\n", encoding="utf-8")
            _git(repo, "add", "-A")
            _git(repo, "commit", "-m", "init")
            store = Store(home / "chorastra.db")

            t_a1, (aa1,) = store.create_task(
                "agent", "Create greet helper", [{"provider": "fake", "simulated": False}],
                meta={"project": "demo", "mode": "edit"},
            )
            store.attempt_finish(aa1, "succeeded", output="step 1 done")
            info1 = workcopy.prepare(repo, home, t_a1)
            (Path(info1["cwd"]) / "greet.py").write_text("def g(): return 'v1'\n", encoding="utf-8")
            store.set_meta(t_a1, "agent.workcopy", workcopy=info1)

            t_a2, (aa2,) = store.create_task(
                "agent", "Update greet helper", [{"provider": "fake", "simulated": False}],
                meta={"project": "demo", "mode": "edit", "continued_from": t_a1},
            )
            store.attempt_finish(aa2, "succeeded", output="step 2 done")
            (Path(info1["cwd"]) / "greet.py").write_text("def g(): return 'v2'\n", encoding="utf-8")
            info2 = {**info1, "continued_from": t_a1}
            store.set_meta(t_a2, "agent.workcopy", workcopy=info2)

            t_plan, (ap,) = store.create_task(
                "plan", "Ship greet feature", [{"provider": "fake", "simulated": False}],
                meta={
                    "project": "demo",
                    "ejecutado": True,
                    "agent_copy_task": t_a1,
                    "plan": {
                        "pasos": [
                            {"n": 1, "ejecutor": "fake", "tipo": "edit", "tarea": "Create greet helper", "valido": True, "motivo": None},
                            {"n": 2, "ejecutor": "fake", "tipo": "edit", "tarea": "Update greet helper", "valido": True, "motivo": None},
                            {"n": 3, "ejecutor": "fake", "tipo": "text", "tarea": "Summarize greet.py", "valido": True, "motivo": None},
                        ],
                        "riesgos": None,
                    },
                    "step_results": [
                        {"step": 1, "executor": "fake", "task_id": t_a1, "status": "succeeded", "summary_chars": 10},
                        {"step": 2, "executor": "fake", "task_id": t_a2, "status": "succeeded", "summary_chars": 10},
                        {"step": 3, "executor": "fake", "task_id": None, "status": "succeeded", "summary_chars": 0},
                    ],
                },
            )
            store.attempt_finish(ap, "succeeded", output="plan")

            # Before apply: plan with unapplied code steps is NOT eligible / NOT Done.
            self.assertEqual(brief_cli.elegibles(store, "demo"), [])
            brief_cli.actualizar_pendientes(home, store, {"ficha_resumidor": None}, "demo", registry={})
            self.assertEqual(brief.parse(brief.leer(home, "demo"))["Hecho"], "")

            # Apply the shared working copy via step 2's agent task.
            _, cp_dir = workcopy.new_checkpoint_dir(home, t_a2)
            applied = workcopy.apply(info2, {"greet.py": None}, checkpoint_dir=cp_dir)
            store.set_meta(t_a2, "agent.applied", applied=applied, undone=None)

            self.assertEqual([r["id"] for r in brief_cli.elegibles(store, "demo")], [t_plan])
            brief_cli.actualizar_pendientes(home, store, {"ficha_resumidor": None}, "demo", registry={})
            hecho = brief.parse(brief.leer(home, "demo"))["Hecho"]
            self.assertIn("- plan: Create greet helper", hecho)
            self.assertIn("- plan: Update greet helper", hecho)
            self.assertNotIn("Previous step summary:", hecho)
            self.assertNotIn("- agente:", hecho)

            # Undo must remove both plan lines from Done and clear plan brief eligibility.
            ui_agent.post_undo(store, home, t_a2)
            hecho_after = brief.parse(brief.leer(home, "demo"))["Hecho"]
            self.assertNotIn("Create greet helper", hecho_after)
            self.assertNotIn("Update greet helper", hecho_after)
            self.assertEqual(brief_cli.elegibles(store, "demo"), [])

    def test_partial_plan_apply_file_vs_hunk_records_only_what_was_applied_and_undo_clears(self):
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        from test_agent import _git, _init_repo
        from chorastra import brief_cli, ui_agent, workcopy
        from chorastra.store import Store

        # Case A: two steps edit disjoint files a.py and b.py; applying only a.py records only step 1.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo, home = root / "repo", root / "home"
            home.mkdir()
            _init_repo(repo)
            (repo / "a.py").write_text("A = 1\n", encoding="utf-8")
            (repo / "b.py").write_text("B = 1\n", encoding="utf-8")
            _git(repo, "add", "-A")
            _git(repo, "commit", "-m", "init")
            store = Store(home / "chorastra.db")

            t1, (a1,) = store.create_task(
                "agent", "Update a.py", [{"provider": "fake", "simulated": False}],
                meta={"project": "demo", "mode": "edit", "local_agent_edits": {"written": ["a.py"], "deleted": [], "blocked": []}},
            )
            store.attempt_finish(a1, "succeeded", output="ok1")
            info = workcopy.prepare(repo, home, t1)
            (Path(info["cwd"]) / "a.py").write_text("A = 2\n", encoding="utf-8")
            store.set_meta(t1, "agent.workcopy", workcopy=info)

            t2, (a2,) = store.create_task(
                "agent", "Update b.py", [{"provider": "fake", "simulated": False}],
                meta={"project": "demo", "mode": "edit", "continued_from": t1,
                      "local_agent_edits": {"written": ["b.py"], "deleted": [], "blocked": []}},
            )
            store.attempt_finish(a2, "succeeded", output="ok2")
            (Path(info["cwd"]) / "b.py").write_text("B = 2\n", encoding="utf-8")
            store.set_meta(t2, "agent.workcopy", workcopy={**info, "continued_from": t1})

            t_plan, (ap,) = store.create_task(
                "plan", "Update both files", [{"provider": "fake", "simulated": False}],
                meta={
                    "project": "demo", "ejecutado": True, "agent_copy_task": t1,
                    "plan": {
                        "pasos": [
                            {"n": 1, "ejecutor": "fake", "tipo": "edit", "tarea": "Update a.py", "valido": True, "motivo": None},
                            {"n": 2, "ejecutor": "fake", "tipo": "edit", "tarea": "Update b.py", "valido": True, "motivo": None},
                        ],
                        "riesgos": None,
                    },
                    "step_results": [
                        {"step": 1, "executor": "fake", "task_id": t1, "status": "succeeded", "summary_chars": 10},
                        {"step": 2, "executor": "fake", "task_id": t2, "status": "succeeded", "summary_chars": 10},
                    ],
                },
            )
            store.attempt_finish(ap, "succeeded", output="plan")

            # Apply ONLY a.py (--file a.py).
            _, cp = workcopy.new_checkpoint_dir(home, t2)
            applied = workcopy.apply({**info, "continued_from": t1}, {"a.py": None}, checkpoint_dir=cp)
            self.assertTrue(applied.get("partial"))
            store.set_meta(t2, "agent.applied", applied=applied, undone=None)

            brief_cli.actualizar_pendientes(home, store, {"ficha_resumidor": None}, "demo", registry={})
            hecho = brief.parse(brief.leer(home, "demo"))["Hecho"]
            self.assertIn("- plan: Update a.py", hecho)
            self.assertNotIn("Update b.py", hecho)

        # Case B: two steps edit the same file with 2 hunks; applying only hunk 0 writes "aplicado parcialmente: app.py".
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo, home = root / "repo", root / "home"
            home.mkdir()
            _init_repo(repo)
            original = "def top():\n    return 'a'\n" + ("\n" * 10) + "def bottom():\n    return 'b'\n"
            (repo / "app.py").write_text(original, encoding="utf-8")
            _git(repo, "add", "-A")
            _git(repo, "commit", "-m", "init")
            store = Store(home / "chorastra.db")

            t1, (a1,) = store.create_task(
                "agent", "Change top in app.py", [{"provider": "fake", "simulated": False}],
                meta={"project": "demo", "mode": "edit", "local_agent_edits": {"written": ["app.py"], "deleted": [], "blocked": []}},
            )
            store.attempt_finish(a1, "succeeded", output="ok1")
            info = workcopy.prepare(repo, home, t1)
            v1 = original.replace("'a'", "'A'")
            (Path(info["cwd"]) / "app.py").write_text(v1, encoding="utf-8")
            store.set_meta(t1, "agent.workcopy", workcopy=info)

            t2, (a2,) = store.create_task(
                "agent", "Change bottom in app.py", [{"provider": "fake", "simulated": False}],
                meta={"project": "demo", "mode": "edit", "continued_from": t1,
                      "local_agent_edits": {"written": ["app.py"], "deleted": [], "blocked": []}},
            )
            store.attempt_finish(a2, "succeeded", output="ok2")
            v2 = v1.replace("'b'", "'B'")
            (Path(info["cwd"]) / "app.py").write_text(v2, encoding="utf-8")
            store.set_meta(t2, "agent.workcopy", workcopy={**info, "continued_from": t1})

            t_plan, (ap,) = store.create_task(
                "plan", "Change top and bottom", [{"provider": "fake", "simulated": False}],
                meta={
                    "project": "demo", "ejecutado": True, "agent_copy_task": t1,
                    "plan": {
                        "pasos": [
                            {"n": 1, "ejecutor": "fake", "tipo": "edit", "tarea": "Change top in app.py", "valido": True, "motivo": None},
                            {"n": 2, "ejecutor": "fake", "tipo": "edit", "tarea": "Change bottom in app.py", "valido": True, "motivo": None},
                        ],
                        "riesgos": None,
                    },
                    "step_results": [
                        {"step": 1, "executor": "fake", "task_id": t1, "status": "succeeded", "summary_chars": 10},
                        {"step": 2, "executor": "fake", "task_id": t2, "status": "succeeded", "summary_chars": 10},
                    ],
                },
            )
            store.attempt_finish(ap, "succeeded", output="plan")

            # Apply ONLY hunk 0 of app.py.
            _, cp = workcopy.new_checkpoint_dir(home, t2)
            applied = workcopy.apply({**info, "continued_from": t1}, {"app.py": [0]}, checkpoint_dir=cp)
            self.assertTrue(applied.get("partial"))
            store.set_meta(t2, "agent.applied", applied=applied, undone=None)

            brief_cli.actualizar_pendientes(home, store, {"ficha_resumidor": None}, "demo", registry={})
            hecho = brief.parse(brief.leer(home, "demo"))["Hecho"]
            self.assertIn("- plan: aplicado parcialmente: app.py", hecho)
            self.assertNotIn("Change top in app.py", hecho)
            self.assertNotIn("Change bottom in app.py", hecho)

            # Undo removes the partial line as well.
            ui_agent.post_undo(store, home, t2)
            hecho_after = brief.parse(brief.leer(home, "demo"))["Hecho"]
            self.assertNotIn("aplicado parcialmente", hecho_after)
