"""Tests for automatic project brief updates, without real models or processes."""

from __future__ import annotations

import argparse
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from support_env import override_env

from chorastra import brief, brief_cli, messages, no_windows
from chorastra.policy import PolicyError
from chorastra.projects import carpeta
from chorastra.store import Store


class AdaptadorSimulado:
    """Local test adapter that retains the last prompt received."""

    name = "qwen-4b"
    commercial = False

    def __init__(self, respuesta="## Hecho\n- Trabajo terminado"):
        self.respuesta = respuesta
        self.prompt = None

    def spec(self, prompt, model):
        self.prompt = prompt
        return SimpleNamespace(
            argv=["modelo-simulado"],
            stdin=prompt,
            env={},
        )

    def parse(self, stdout, stderr, rc):
        return SimpleNamespace(
            ok=rc == 0,
            output=self.respuesta,
            error_class="simulado",
            error=stderr,
        )


class TestFichaAuto(unittest.TestCase):
    """Verify selection, updating, scheduling, and management of project briefs."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.home = Path(self.tmp.name)
        self.store = Store(self.home / "chorastra.db")
        self.enterContext(override_env("CHORASTRA_FICHA_AUTO", "1"))

    def tarea(
        self,
        kind="ask",
        objetivo="Trabajo terminado",
        respuesta="Resultado de prueba",
        proyecto="p",
        estado="succeeded",
        simulado=False,
        **meta,
    ):
        datos = {}
        if proyecto is not None:
            datos["project"] = proyecto
        datos.update(meta)
        tid, (aid,) = self.store.create_task(
            kind,
            objetivo,
            [{"provider": "fake", "simulated": simulado}],   # database record only, no external calls
            meta=datos,
        )
        if estado is not None:
            self.store.attempt_finish(aid, estado, output=respuesta)
        return tid

    def meta(self, tid):
        t, _ = self.store.task(tid)
        return json.loads(t["meta"] or "{}")

    def actualizar(self, cfg=None, registry=None):
        return brief_cli.actualizar_pendientes(
            self.home,
            self.store,
            cfg if cfg is not None else {},
            "p",
            registry={} if registry is None else registry,
        )

    def cerrojo(self):
        ruta = carpeta(self.home, "p") / "ficha.lock"
        ruta.parent.mkdir(parents=True, exist_ok=True)
        ruta.touch()
        return ruta

    def orden(self, *args):
        parser = argparse.ArgumentParser()
        brief_cli.register(parser.add_subparsers())
        a = parser.parse_args(["brief", *args])
        salida = io.StringIO()
        with patch(
            "chorastra.cli.ctx",
            return_value=(self.home, self.store, {"ficha_resumidor": None}),
        ):
            with redirect_stdout(salida):
                codigo = a.fn(a)
        self.assertEqual(codigo, 0)
        return salida.getvalue().strip()

    def test_elegibilidad_y_aislamiento(self):
        self.tarea("plan")
        self.tarea("plan", ejecutado=False, verdict="aceptada")
        plan = self.tarea("plan", ejecutado=True)
        agente = self.tarea("agent", applied={"applied": ["a.py"]})
        self.tarea("agent")                                     # unapplied agent is excluded
        self.tarea("agent", applied={"applied": ["a.py"]}, undone={"undone": True})  # undone agent is excluded
        agente_sin_sesion = self.tarea("agent", proyecto=None, applied={"applied": ["b.py"]})
        self.store.set_meta(
            agente_sin_sesion,
            "prueba.proyecto",
            proyecto="p",
        )
        self.tarea("agent", verdict="rechazada", applied={"applied": ["c.py"]})
        self.tarea("agent", estado="failed", verdict="aceptada", applied={"applied": ["c.py"]})
        self.tarea("agent", estado=None, applied={"applied": ["c.py"]})
        chat = self.tarea(verdict="aceptada")
        consilio = self.tarea("consilio", verdict="aceptada")
        self.tarea(verdict="rechazada")
        self.tarea()
        self.tarea(proyecto="otro", verdict="aceptada")
        self.tarea(verdict="aceptada", ficha={"estado": "aplicada"})
        self.tarea("plan", ejecutado=True, ficha={"estado": "igual"})
        self.tarea("agent", ficha={"estado": "propuesta"})

        ids = [t["id"] for t in brief_cli.elegibles(self.store, "p")]
        self.assertEqual(
            ids,
            [plan, agente, agente_sin_sesion, chat, consilio],
        )

    def test_project_prevalece_sobre_proyecto(self):
        tid = self.tarea("agent", proyecto="otro", applied={"applied": ["a.py"]})
        self.store.set_meta(tid, "prueba.proyecto", proyecto="p")
        self.assertEqual(brief_cli.elegibles(self.store, "p"), [])
        self.assertEqual(
            [t["id"] for t in brief_cli.elegibles(self.store, "otro")],
            [tid],
        )

    def test_limite_y_orden_de_elegibles(self):
        ids = [
            self.tarea(objetivo=f"Tarea {n}", verdict="aceptada")
            for n in range(12)
        ]
        self.assertEqual(
            [t["id"] for t in brief_cli.elegibles(self.store, "p")],
            ids[:10],
        )
        self.assertEqual(
            [t["id"] for t in brief_cli.elegibles(self.store, "p", 2)],
            ids[:2],
        )
        self.assertEqual(brief_cli.elegibles(self.store, "p", 0), [])

    def test_eventos_de_plan_agente_y_chat(self):
        pasos = [
            {"n": 1, "ejecutor": "agy", "tarea": "Preparar"},
            {"n": 2, "ejecutor": "local", "tarea": "Revisar"},
        ]
        self.tarea(
            "plan",
            objetivo="Plan de prueba",
            ejecutado=True,
            plan={"pasos": pasos},
        )
        self.tarea(
            "agent",
            objetivo="Editar",
            respuesta="Cambios listos",
            applied={"applied": ["a.py"]},
        )
        self.tarea(
            objetivo="Pregunta",
            respuesta="Respuesta",
            verdict="aceptada",
        )

        eventos = [
            brief_cli.evento_de(self.store, t)
            for t in brief_cli.elegibles(self.store, "p")
        ]
        self.assertEqual(
            eventos,
            [
                {
                    "tipo": "plan",
                    "objetivo": "Plan de prueba",
                    "resultado": "1. [agy] Preparar\n2. [local] Revisar",
                    "ejecutado": True,
                },
                {
                    "tipo": "agente",
                    "objetivo": "Editar",
                    "resultado": "Cambios listos",
                    "applied": True,
                    "undone": False,
                },
                {
                    "tipo": "chat",
                    "objetivo": "Pregunta",
                    "resultado": "Respuesta",
                },
            ],
        )

    def test_evento_sin_respuesta_efectiva(self):
        tid = self.tarea(estado="failed")
        t, _ = self.store.task(tid)
        self.assertEqual(brief_cli.evento_de(self.store, t)["resultado"], "")

    def test_actualizacion_local_marca_y_no_repite(self):
        chat = self.tarea(verdict="aceptada")
        agente = self.tarea("agent", objetivo="Segundo trabajo", applied={"applied": ["a.py"]})
        otro = self.tarea(proyecto="otro", verdict="aceptada")
        adapter = AdaptadorSimulado(
            "<think>razonamiento</think>\n## Hecho\n- Ambos trabajos listos"
        )
        proceso = SimpleNamespace(stdout="", stderr="", returncode=0)

        with patch("chorastra.brief_cli.subprocess.run", return_value=proceso) as run:
            r = self.actualizar(registry={"qwen-4b": adapter})
            segunda = self.actualizar(registry={"qwen-4b": adapter})

        self.assertEqual(r["estado"], "aplicada")
        self.assertEqual(r["eventos"], 2)
        self.assertEqual(r["fuente"], "local:qwen-4b")
        self.assertIsNone(r["error"])
        self.assertEqual(segunda, {"estado": "sin_eventos", "eventos": 0})
        run.assert_called_once()

        texto = brief.leer(self.home, "p")
        self.assertIn("Ambos trabajos listos", texto)
        self.assertNotIn("<think>", texto)
        self.assertIn("[chat] Trabajo terminado", adapter.prompt)
        self.assertIn("[agente] Segundo trabajo", adapter.prompt)

        marca = {"estado": "aplicada", "fuente": "local:qwen-4b"}
        self.assertEqual(self.meta(chat)["ficha"], marca)
        self.assertEqual(self.meta(agente)["ficha"], marca)
        self.assertNotIn("ficha", self.meta(otro))
        self.assertFalse((carpeta(self.home, "p") / "ficha.lock").exists())

    def test_sin_eventos_no_crea_cerrojo_ni_consulta_registro(self):
        with patch("chorastra.brief_cli._adquirir_cerrojo") as adquirir:
            with patch("chorastra.adapters.registry") as registro:
                r = brief_cli.actualizar_pendientes(
                    self.home, self.store, {}, "p",
                )
        self.assertEqual(r, {"estado": "sin_eventos", "eventos": 0})
        adquirir.assert_not_called()
        registro.assert_not_called()

    def test_sin_resumidor_usa_extractivo(self):
        tid = self.tarea(
            objetivo="Corregir el historial. Segunda frase.",
            verdict="aceptada",
        )
        with patch("chorastra.brief_cli.subprocess.run") as run:
            r = self.actualizar(registry={})

        run.assert_not_called()
        self.assertEqual(r["fuente"], "extractivo")
        self.assertEqual(r["estado"], "aplicada")
        self.assertEqual(r["eventos"], 1)
        self.assertIsNone(r["error"])
        self.assertIn(
            "- chat: Corregir el historial.",
            brief.leer(self.home, "p"),
        )
        self.assertEqual(
            self.meta(tid)["ficha"],
            {"estado": "aplicada", "fuente": "extractivo"},
        )

    def test_resumidor_desactivado_no_consulta_registro(self):
        self.tarea(verdict="aceptada")
        with patch("chorastra.adapters.registry") as registro:
            r = brief_cli.actualizar_pendientes(
                self.home,
                self.store,
                {"ficha_resumidor": None, "session_summarizer": "qwen-4b"},
                "p",
            )
        registro.assert_not_called()
        self.assertEqual(r["fuente"], "extractivo")

    def test_resumidor_de_sesion_como_configuracion_alternativa(self):
        self.tarea(verdict="aceptada")
        adapter = AdaptadorSimulado()
        adapter.name = "local-prueba"
        proceso = SimpleNamespace(stdout="", stderr="", returncode=0)
        with patch("chorastra.brief_cli.subprocess.run", return_value=proceso):
            r = self.actualizar(
                cfg={"session_summarizer": "local-prueba"},
                registry={"local-prueba": adapter},
            )
        self.assertEqual(r["fuente"], "local:local-prueba")

    def test_comercial_no_se_invoca_con_datos_laborales(self):
        self.tarea(verdict="aceptada", data="laboral")
        comercial = Mock(commercial=True)
        with patch("chorastra.brief_cli.subprocess.run") as run:
            r = self.actualizar(
                cfg={"ficha_resumidor": "comercial"},
                registry={"comercial": comercial},
            )
        comercial.spec.assert_not_called()
        run.assert_not_called()
        self.assertEqual(r["fuente"], "extractivo")
        self.assertIsNone(r["error"])

    def test_fallo_local_recurre_al_extractivo(self):
        tid = self.tarea(verdict="aceptada")
        adapter = AdaptadorSimulado()
        with patch(
            "chorastra.brief_cli.subprocess.run",
            side_effect=TimeoutError("Tiempo agotado"),
        ):
            r = self.actualizar(registry={"qwen-4b": adapter})

        self.assertEqual(r["fuente"], "extractivo")
        self.assertEqual(r["estado"], "aplicada")
        self.assertIn("Tiempo agotado", r["error"])
        self.assertEqual(self.meta(tid)["ficha"]["fuente"], "extractivo")
        self.assertFalse((carpeta(self.home, "p") / "ficha.lock").exists())

    def test_estado_igual_tambien_marca(self):
        self.tarea(verdict="aceptada")
        self.actualizar()
        repetida = self.tarea(verdict="aceptada")
        r = self.actualizar()

        self.assertEqual(r["estado"], "igual")
        self.assertEqual(self.meta(repetida)["ficha"]["estado"], "igual")
        self.assertEqual(self.actualizar()["estado"], "sin_eventos")

    def test_estado_propuesta_tambien_marca(self):
        brief.guardar(
            self.home,
            "p",
            "## Objetivo\n- Conservar esto\n## Reglas\n- Regla anterior",
        )
        anterior = brief.leer(self.home, "p")
        tid = self.tarea(verdict="aceptada")
        adapter = AdaptadorSimulado("## Hecho\n- Resultado nuevo")
        proceso = SimpleNamespace(stdout="", stderr="", returncode=0)

        with patch("chorastra.brief_cli.subprocess.run", return_value=proceso):
            r = self.actualizar(registry={"qwen-4b": adapter})

        self.assertEqual(r["estado"], "propuesta")
        self.assertEqual(self.meta(tid)["ficha"]["estado"], "propuesta")
        self.assertEqual(brief.leer(self.home, "p"), anterior)
        self.assertIn("Resultado nuevo", brief.propuesta(self.home, "p"))
        self.assertEqual(self.actualizar()["estado"], "sin_eventos")

    def test_cerrojo_reciente_devuelve_ocupada(self):
        tid = self.tarea(verdict="aceptada")
        ruta = self.cerrojo()
        r = self.actualizar()

        self.assertEqual(r, {"estado": "ocupada", "eventos": 0})
        self.assertTrue(ruta.exists())
        self.assertNotIn("ficha", self.meta(tid))
        self.assertEqual(brief.leer(self.home, "p"), "")

    def test_cerrojo_caducado_se_sustituye(self):
        self.tarea(verdict="aceptada")
        ruta = self.cerrojo()
        viejo = time.time() - 601
        os.utime(ruta, (viejo, viejo))

        r = self.actualizar()
        self.assertEqual(r["estado"], "aplicada")
        self.assertFalse(ruta.exists())

    def test_error_libera_cerrojo_y_conserva_tarea_pendiente(self):
        tid = self.tarea(verdict="aceptada")
        with patch(
            "chorastra.brief_cli.brief.actualizar",
            side_effect=OSError("Fallo de escritura"),
        ):
            with self.assertRaisesRegex(OSError, "Fallo de escritura"):
                self.actualizar()

        self.assertFalse((carpeta(self.home, "p") / "ficha.lock").exists())
        self.assertNotIn("ficha", self.meta(tid))
        self.assertEqual(self.actualizar()["estado"], "aplicada")

    def test_resumidor_prompt_limites_y_razonamiento(self):
        adapter = AdaptadorSimulado(
            "<think>línea 1\nlínea 2</think>\n## Hecho\n- Listo"
        )
        resumir = brief_cli.resumidor_ficha(adapter, timeout_s=37)
        turnos = [
            {
                "kind": "chat",
                "objective": "q" * 1600,
                "answer": "a" * 1600,
            },
            {
                "kind": "plan",
                "objective": "Organizar",
                "answer": "1. [local] Revisar",
            },
        ]
        proceso = SimpleNamespace(stdout="", stderr="", returncode=0)
        with patch(
            "chorastra.brief_cli.subprocess.run",
            return_value=proceso,
        ) as run:
            texto, fuente = resumir("", turnos, 2500)

        esperado = (
            brief.PROMPT_RESUMIDOR.format(max_chars=2500)
            + "\n\nPrevious brief:\n(empty)\n\nTurns:\n"
            + "[chat] " + "q" * 1500
            + "\nResult: " + "a" * 1500
            + "\n\n[plan] Organizar\nResult: 1. [local] Revisar"
        )
        self.assertEqual(adapter.prompt, esperado)
        self.assertEqual(texto, "## Hecho\n- Listo")
        self.assertEqual(fuente, "local:qwen-4b")
        self.assertEqual(run.call_args.kwargs["timeout"], 37)
        self.assertEqual(run.call_args.kwargs["input"], esperado)

    def test_resumidor_rechaza_comercial(self):
        comercial = Mock(commercial=True)
        with self.assertRaises(ValueError):
            brief_cli.resumidor_ficha(comercial)
        comercial.spec.assert_not_called()

    def test_programar_argumentos_entorno_y_sin_espera(self):
        popen = Mock()
        env = {"VARIABLE_PRUEBA": "valor"}
        ok = brief_cli.programar(self.home, "p", popen=popen, env=env)

        self.assertTrue(ok)
        popen.assert_called_once()
        argv = popen.call_args.args[0]
        kw = popen.call_args.kwargs
        self.assertEqual(
            argv,
            [sys.executable, "-B", "-m", "chorastra", "brief", "p", "update"],
        )
        self.assertEqual(kw["stdin"], subprocess.DEVNULL)
        self.assertEqual(kw["stdout"], subprocess.DEVNULL)
        self.assertEqual(kw["stderr"], subprocess.DEVNULL)
        self.assertEqual(
            kw["creationflags"],
            no_windows.flags(0) if os.name == "nt" else 0,
        )
        self.assertEqual(kw["env"]["CHORASTRA_HOME"], str(self.home))
        self.assertEqual(kw["env"]["VARIABLE_PRUEBA"], "valor")
        self.assertNotIn("CHORASTRA_HOME", env)
        popen.return_value.wait.assert_not_called()
        popen.return_value.communicate.assert_not_called()

    def test_programar_desactivado_no_lanza(self):
        popen = Mock()
        with override_env("CHORASTRA_FICHA_AUTO", "0"):
            self.assertFalse(brief_cli.programar(self.home, "p", popen=popen, env={}))
        popen.assert_not_called()

    def test_programar_error_no_se_propaga(self):
        popen = Mock(side_effect=OSError("No se pudo lanzar"))
        self.assertFalse(brief_cli.programar(self.home, "p", popen=popen))

    def test_lo_simulado_no_alimenta_la_ficha(self):
        tid = self.tarea(simulado=True, verdict="aceptada")
        self.assertEqual(brief_cli.elegibles(self.store, "p"), [])
        llamadas = []
        self.assertFalse(brief_cli.al_terminar(self.store, self.home, tid, popen=lambda *a, **k: llamadas.append(a)))
        self.assertEqual(llamadas, [])

    def test_al_terminar_no_elegible_no_lanza(self):
        popen = Mock()
        ids = [
            self.tarea(),
            self.tarea("plan", ejecutado=False),
            self.tarea("agent", verdict="rechazada"),
            self.tarea(verdict="aceptada", ficha={"estado": "aplicada"}),
            "inexistente",
        ]
        for tid in ids:
            with self.subTest(tid=tid):
                self.assertFalse(
                    brief_cli.al_terminar(
                        self.store, self.home, tid, popen=popen,
                    )
                )
        popen.assert_not_called()

    def test_al_terminar_usa_el_proyecto_del_agente_sin_sesion(self):
        tid = self.tarea("agent", proyecto=None, applied={"applied": ["a.py"]})
        self.store.set_meta(tid, "prueba.proyecto", proyecto="agente-local")
        popen = Mock()

        self.assertTrue(
            brief_cli.al_terminar(self.store, self.home, tid, popen=popen)
        )
        self.assertEqual(
            popen.call_args.args[0][-3:],
            ["brief", "agente-local", "update"],
        )

    def test_al_terminar_no_depende_del_limite_del_lote(self):
        for n in range(11):
            self.tarea(objetivo=f"Anterior {n}", verdict="aceptada")
        tid = self.tarea(objetivo="Última", verdict="aceptada")
        popen = Mock()
        self.assertTrue(
            brief_cli.al_terminar(self.store, self.home, tid, popen=popen)
        )
        popen.assert_called_once()

    def test_al_terminar_nunca_propaga_excepciones(self):
        store = Mock()
        store.query.side_effect = RuntimeError("Consulta fallida")
        popen = Mock()
        self.assertFalse(
            brief_cli.al_terminar(store, self.home, "T", popen=popen)
        )
        popen.assert_not_called()

        tid = self.tarea(verdict="aceptada")
        popen.side_effect = OSError("Lanzamiento fallido")
        self.assertFalse(
            brief_cli.al_terminar(self.store, self.home, tid, popen=popen)
        )

    def test_cli_ver_por_defecto_actualizar_e_historial_json(self):
        self.tarea(objetivo="Primera tarea", verdict="aceptada")
        r = json.loads(self.orden("p", "actualizar", "--json"))
        self.assertEqual(r["estado"], "aplicada")
        self.assertEqual(r["fuente"], "extractivo")
        self.assertIn("Primera tarea", self.orden("p"))

        anterior = brief.leer(self.home, "p")
        brief.guardar(self.home, "p", "## Hecho\n- Segunda tarea")
        historial = json.loads(self.orden("p", "historial", "--json"))
        self.assertEqual(len(historial), 1)
        version = historial[0]["version"]
        self.assertEqual(self.orden("p", "--version", version), anterior)

        actual = json.loads(self.orden("p", "ver", "--json"))
        self.assertIn("Segunda tarea", actual["texto"])
        self.assertIsNone(actual["propuesta"])

    def test_cli_ver_aceptar_y_descartar_propuesta(self):
        brief.guardar(self.home, "p", "## Objetivo\n- Anterior")
        ruta = carpeta(self.home, "p") / "ficha_propuesta.md"
        ruta.write_text("## Objetivo\n- Nuevo", encoding="utf-8")

        self.assertIn("100.0", self.orden("p", "ver"))
        vista = json.loads(self.orden("p", "--json"))
        self.assertEqual(vista["borrado_pct"], 100.0)
        self.assertIn("Nuevo", vista["propuesta"])

        r = json.loads(self.orden("p", "aceptar", "--json"))
        self.assertEqual(r["estado"], "aceptada")
        self.assertIn("Nuevo", brief.leer(self.home, "p"))
        self.assertIsNone(brief.propuesta(self.home, "p"))

        ruta.write_text("## Objetivo\n- Descartable", encoding="utf-8")
        r = json.loads(self.orden("p", "descartar", "--json"))
        self.assertEqual(r["estado"], "descartada")
        self.assertIsNone(brief.propuesta(self.home, "p"))
        self.assertIn("Nuevo", brief.leer(self.home, "p"))

    def test_cli_sin_propuesta_y_proyecto_invalido(self):
        expected_err = re.escape(messages.text("cli_ficha_err_no_proposal", {}, project="p"))
        for accion in ("aceptar", "descartar"):
            with self.subTest(accion=accion):
                with self.assertRaisesRegex(PolicyError, expected_err):
                    self.orden("p", accion)

        with self.assertRaises(PolicyError):
            self.orden("../otro", "actualizar")

    def test_plan_completo_marca_y_programa(self):
        from chorastra.orchestrator import ejecutar

        pasos = [
            {"n": 1, "ejecutor": "local", "tarea": "Primero", "valido": True},
            {"n": 2, "ejecutor": "local", "tarea": "Omitido", "valido": False},
            {"n": 3, "ejecutor": "local", "tarea": "Último", "valido": True},
        ]
        for seleccion in (None, [1, 3]):
            with self.subTest(seleccion=seleccion):
                tid = self.tarea("plan", plan={"pasos": pasos})
                run = Mock(return_value=SimpleNamespace(returncode=0))
                with patch("chorastra.permissions.record"):
                    with patch("chorastra.brief_cli.al_terminar") as terminar:
                        codigo = ejecutar(
                            self.store, tid, seleccion, True,
                            say=lambda mensaje: None,
                            run=run,
                            home=self.home,
                            skip_invalid=(seleccion is None),
                        )
                self.assertEqual(codigo, 0)
                self.assertEqual(run.call_count, 2)
                self.assertTrue(self.meta(tid)["ejecutado"])
                terminar.assert_called_once_with(self.store, self.home, tid)

    def test_plan_parcial_fallido_o_sin_confirmar_no_marca(self):
        from chorastra.orchestrator import ejecutar

        pasos = [
            {"n": 1, "ejecutor": "local", "tarea": "Primero", "valido": True},
            {"n": 2, "ejecutor": "local", "tarea": "Segundo", "valido": True},
        ]
        casos = [
            ([1], True, 0, 0),
            (None, True, 7, 7),
            (None, False, 0, 3),
        ]
        for seleccion, si, retorno, esperado in casos:
            with self.subTest(seleccion=seleccion, si=si, retorno=retorno):
                tid = self.tarea("plan", plan={"pasos": pasos})
                run = Mock(return_value=SimpleNamespace(returncode=retorno))
                with patch("chorastra.permissions.record"):
                    with patch("chorastra.brief_cli.al_terminar") as terminar:
                        codigo = ejecutar(
                            self.store, tid, seleccion, si,
                            say=lambda mensaje: None,
                            run=run,
                            home=self.home,
                        )
                self.assertEqual(codigo, esperado)
                self.assertNotIn("ejecutado", self.meta(tid))
                terminar.assert_not_called()
                if not si:
                    run.assert_not_called()

    def test_plan_sin_home_marca_sin_programar(self):
        from chorastra.orchestrator import ejecutar

        pasos = [
            {"n": 1, "ejecutor": "local", "tarea": "Único", "valido": True},
        ]
        tid = self.tarea("plan", plan={"pasos": pasos})
        run = Mock(return_value=SimpleNamespace(returncode=0))
        with patch("chorastra.permissions.record"):
            with patch("chorastra.brief_cli.al_terminar") as terminar:
                codigo = ejecutar(
                    self.store, tid, None, True,
                    say=lambda mensaje: None,
                    run=run,
                )
        self.assertEqual(codigo, 0)
        self.assertTrue(self.meta(tid)["ejecutado"])
        terminar.assert_not_called()


if __name__ == "__main__":
    unittest.main()
