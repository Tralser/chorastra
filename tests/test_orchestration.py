from datetime import datetime
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from chorastra import messages, orchestration  # noqa: E402
from chorastra.policy import PolicyError  # noqa: E402


class TestOrquestaConfig(unittest.TestCase):
    def test_get_sin_archivo_devuelve_copias_de_defecto(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            cfg1 = orchestration.get(tmp, "mi-proyecto")
            self.assertEqual(cfg1, orchestration.DEFECTO)
            cfg1["cadena"].append("extra")
            cfg1["ejecutores"].clear()

            cfg2 = orchestration.get(tmp, "mi-proyecto")
            self.assertEqual(cfg2, orchestration.DEFECTO)
            self.assertEqual(orchestration.DEFECTO["cadena"], ["claude", "codex", "agy", "ollama"])
            self.assertEqual(orchestration.DEFECTO["ejecutores"], ["agy", "ollama"])

    def test_set_y_get_redondo_y_parcial(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            guardado = orchestration.set_(
                tmp,
                "Proyecto: Alfa-1",
                cadena=["codex", "claude"],
                ejecutores=["ollama"],
            )
            self.assertEqual(guardado, {"cadena": ["codex", "claude"], "ejecutores": ["ollama"]})
            self.assertEqual(orchestration.get(tmp, "Proyecto: Alfa-1"), guardado)

            parcial = orchestration.set_(tmp, "Proyecto: Alfa-1", cadena=["agy"])
            self.assertEqual(parcial, {"cadena": ["agy"], "ejecutores": ["ollama"]})
            self.assertEqual(orchestration.get(tmp, "Proyecto: Alfa-1"), parcial)

    def test_validacion_policy_error(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(PolicyError):
                orchestration.set_(tmp, "Mi_Proyecto", cadena=["BadName"])
            with self.assertRaises(PolicyError):
                orchestration.set_(tmp, "Mi_Proyecto", cadena=["claude", "claude"])
            with self.assertRaises(PolicyError):
                orchestration.set_(tmp, "Mi_Proyecto", cadena=[])
            with self.assertRaises(PolicyError):
                orchestration.set_(tmp, "Mi_Proyecto", ejecutores=[])
            with self.assertRaises(PolicyError):
                orchestration.set_(tmp, "Mi_Proyecto", cadena=[f"p{i}" for i in range(9)])
            with self.assertRaises(PolicyError):
                orchestration.set_(
                    tmp,
                    "Mi_Proyecto",
                    cadena=["claude", "otro"],
                    nombres_validos={"claude", "codex"},
                )
            for proyecto_invalido in ("", "-mal", "mal/ruta", "a" * 61, "salto\nlinea"):
                with self.assertRaises(PolicyError):
                    orchestration.set_(tmp, proyecto_invalido, cadena=["claude"])

    def test_json_roto_y_no_objeto(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            ruta = Path(tmp) / "orquestacion.json"
            ruta.write_text("{json roto", encoding="utf-8")
            with self.assertRaises(PolicyError):
                orchestration.load(tmp)

            ruta.write_text('["no", "objeto"]', encoding="utf-8")
            with self.assertRaises(PolicyError):
                orchestration.load(tmp)

    def test_escritura_atomica_sin_temporales(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            orchestration.set_(home, "proj", cadena=["claude"])
            archivos = [p.name for p in home.iterdir()]
            self.assertEqual(archivos, ["orquestacion.json"])

            with patch("chorastra.policy.os.replace", side_effect=OSError("fallo simulado")):
                with self.assertRaises(OSError):
                    orchestration.set_(home, "proj", cadena=["codex"])

            self.assertEqual([p.name for p in home.iterdir()], ["orquestacion.json"])
            self.assertEqual(orchestration.get(home, "proj")["cadena"], ["claude"])


class TestDisponiblesYRelevable(unittest.TestCase):
    def test_disponibles_motivos_y_orden(self) -> None:
        ahora = 1_700_000_000.0
        futuro = ahora + 3600.0
        pasado = ahora - 60.0
        hhmm_futuro = datetime.fromtimestamp(futuro).strftime("%H:%M")

        estado = {
            "a": {"instalado": False, "habilitado": True, "admite_datos": True, "reserva": False, "limitado_hasta": None},
            "b": {"instalado": True, "habilitado": False, "admite_datos": True, "reserva": False, "limitado_hasta": None},
            "c": {"instalado": True, "habilitado": True, "admite_datos": False, "reserva": False, "limitado_hasta": None},
            "d": {"instalado": True, "habilitado": True, "admite_datos": True, "reserva": True, "limitado_hasta": None},
            "e": {"instalado": True, "habilitado": True, "admite_datos": True, "reserva": False, "limitado_hasta": futuro},
            "f": {"instalado": True, "habilitado": True, "admite_datos": True, "reserva": False, "limitado_hasta": pasado},
            "h": {"instalado": True, "habilitado": True, "admite_datos": True, "reserva": False, "limitado_hasta": None},
        }
        cadena = ["a", "b", "c", "d", "e", "f", "g", "h"]
        usables, saltados = orchestration.disponibles(cadena, estado, ahora, cfg={"language": "es"})

        self.assertEqual(usables, ["f", "h"])
        self.assertEqual(
            saltados,
            [
                ("a", "no instalado"),
                ("b", "no habilitado"),
                ("c", "no admite estos datos"),
                ("d", "en reserva de cuota"),
                ("e", f"limitado hasta {hhmm_futuro}"),
                ("g", "sin estado"),
            ],
        )

    def test_relevable_tabla_completa(self) -> None:
        casos = [
            ("rate_limited", None, True),
            ("rate_limited", "policy", True),
            ("timeout", None, True),
            ("failed", "rate_limited", True),
            ("failed", "provider_error", True),
            ("failed", "parse_error", True),
            ("failed", None, True),
            ("failed", "policy", False),
            ("succeeded", None, False),
            ("cancelled", None, False),
            ("interrupted", None, False),
        ]
        for status, error_class, esperado in casos:
            with self.subTest(status=status, error_class=error_class):
                self.assertEqual(orchestration.relevable(status, error_class), esperado)


class TestPromptYParsePlan(unittest.TestCase):
    def test_prompt_plan_determinista_y_sin_paquete(self) -> None:
        p1 = orchestration.prompt_plan("", "Crear módulo", ["agy", "ollama"])
        p2 = orchestration.prompt_plan("", "Crear módulo", ["agy", "ollama"])
        self.assertEqual(p1, p2)
        expected_rule = orchestration.PLAN_RULE.replace("| ollama |", "| agy |")
        self.assertTrue(p1.startswith(expected_rule))
        self.assertEqual(
            p1,
            f"{expected_rule}\n\n"
            "## Available executors\n- agy\n- ollama\n\n"
            "## Objective\nCrear módulo\n\n"
            "Write every task and risk in the same language as the objective.",
        )

        con_paquete = orchestration.prompt_plan("CONTEXTO FIJO\nlinea 2", "Crear módulo", ["agy"])
        self.assertIn("\n\nCONTEXTO FIJO\nlinea 2\n\n## Available executors", con_paquete)

    def test_parse_plan_formatos_errores_y_recorte(self) -> None:
        texto = "\n".join(
            [
                "Introducción ignorada",
                "- PASO 1 | agy | Primera tarea",
                "* **paso 2** | ollama |   Segunda tarea con | barra",
                "**STEP 3 | desconocido | Tercera tarea**",
                "Paso 4 | agy |   ",
                "RISKS: Posible latencia",
            ]
        )
        res = orchestration.parse_plan(texto, ["agy", "ollama"])
        self.assertEqual(res["riesgos"], "Posible latencia")
        self.assertEqual(
            res["pasos"],
            [
                {"n": 1, "ejecutor": "agy", "tipo": "text", "tarea": "Primera tarea", "valido": True, "motivo": None},
                {"n": 2, "ejecutor": "ollama", "tipo": "text", "tarea": "Segunda tarea con | barra", "valido": True, "motivo": None},
                {
                    "n": 3,
                    "ejecutor": "desconocido",
                    "tipo": "text",
                    "tarea": "Tercera tarea",
                    "valido": False,
                    "motivo": "disallowed executor: desconocido",
                },
                {"n": 4, "ejecutor": "agy", "tipo": "text", "tarea": "", "valido": False, "motivo": "empty task"},
            ],
        )

        nueve = "\n".join(f"PASO {i} | agy | Tarea {i}" for i in range(1, 10))
        res_recorte = orchestration.parse_plan(nueve + "\nRIESGOS: Tiempo", ["agy"])
        self.assertEqual(len(res_recorte["pasos"]), 8)
        self.assertEqual(res_recorte["pasos"][-1]["n"], 8)
        self.assertEqual(res_recorte["riesgos"], "Tiempo (plan trimmed to 8 steps)")

        res_recorte_sin_riesgos = orchestration.parse_plan(nueve, ["agy"])
        self.assertEqual(len(res_recorte_sin_riesgos["pasos"]), 8)
        self.assertEqual(res_recorte_sin_riesgos["riesgos"], "(plan trimmed to 8 steps)")


if __name__ == "__main__":
    unittest.main()


class TestRelevoIntegrado(unittest.TestCase):
    """Orchestrator handoff gate with simulated providers (no commercial calls or tokens)."""

    def setUp(self):
        import tempfile as _tf
        from chorastra.store import Store
        self.tmp = _tf.TemporaryDirectory()
        self.home = Path(self.tmp.name)
        self.store = Store(self.home / "chorastra.db")
        self.cfg = {"providers": {}, "allow_commercial": False, "timeout_s": 60, "session_summarizer": None}

    def tearDown(self):
        self.tmp.cleanup()

    def pedir(self, cadena, ejecutores=("fake", "codex")):
        from chorastra.orchestrator import pedir_plan
        dichos = []
        tid, plan = pedir_plan(self.store, self.cfg, self.home, "añade pruebas", "p", None, "personal",
                               list(cadena), list(ejecutores), say=dichos.append)
        return tid, plan, dichos

    def test_cuota_agotada_releva_con_el_mismo_paquete_sin_repreguntar(self):
        tid, plan, dichos = self.pedir(["fake:ratelimit", "fake:fail", "fake:plan"])
        _, atts = self.store.task(tid)
        self.assertEqual([a["status"] for a in atts], ["rate_limited", "failed", "succeeded"])
        self.assertEqual(len({a["prompt_sha"] for a in atts}), 1)          # same prompt package at each step in the chain
        self.assertEqual(sum(1 for a in atts if a["superseded_by"]), 2)
        import json as _j
        meta = _j.loads(self.store.task(tid)[0]["meta"])
        self.assertEqual([r["a"] for r in meta["orquestacion"]["relevos"]], ["fake:fail", "fake:plan"])
        self.assertEqual(meta["orquestador"], "fake:plan")
        self.assertEqual([(p["n"], p["valido"]) for p in plan["pasos"]], [(1, True), (2, True)])
        self.assertEqual(plan["riesgos"], "ninguno")
        handoff_prefix = messages.text(
            "cli_orq_handoff", self.cfg, from_provider="", status="", to_provider="", sha=""
        ).split(":", 1)[0]
        self.assertEqual(sum(handoff_prefix in d for d in dichos), 2)

    def test_proveedor_fuera_de_la_cadena_nunca_entra_y_sin_relevo_falla_claro(self):
        from chorastra.policy import PolicyError
        with self.assertRaises(PolicyError) as e:
            self.pedir(["fake:ratelimit"])
        tid = self.store.query("SELECT id FROM tasks WHERE kind='plan'")[0]["id"]
        self.assertEqual(
            str(e.exception),
            messages.text(
                "cli_orq_no_fallback",
                self.cfg,
                provider="fake:ratelimit",
                status="rate_limited",
                error_class="rate_limited",
                task=tid,
            ),
        )
        self.assertEqual({a["provider"] for a in self.store.task(tid)[1]}, {"fake:ratelimit"})

    def test_sin_comerciales_planifica_el_local_y_los_saltados_quedan_explicados(self):
        from chorastra.orchestrator import pedir_plan
        dichos = []
        # claude and codex are not enabled in this config: skipped with a reason; the local simulated provider plans.
        with patch("chorastra.adapters.find_exe", return_value="installed"):     # as if this computer had both
            tid, plan = pedir_plan(self.store, self.cfg, self.home, "x", "p", None, "work", ["claude", "codex", "fake:plan"],
                                   ["fake"], say=dichos.append)
        for name in ("claude", "codex"):
            reason = messages.text("orq_skip_disabled", self.cfg)
            self.assertIn(messages.text("cli_orq_skipped", self.cfg, provider=name, reason=reason), dichos)
        self.assertEqual(self.store.task(tid)[1][0]["provider"], "fake:plan")

    def test_policy_refusal_stops_chain_without_resending(self):
        from chorastra import adapters as ad
        from chorastra import orchestration
        from chorastra.policy import PolicyError

        self.assertEqual(ad.classify_failure("Request refused due to usage policy violation"), "policy_refusal")
        self.assertEqual(ad.classify_failure("content_policy violation"), "policy_refusal")
        self.assertEqual(ad.classify_failure("HTTP 429 rate limit exceeded"), "rate_limited")
        self.assertFalse(orchestration.relevable("failed", "policy_refusal"))

        claude_res = ad.Claude().parse(
            '{"type":"result","subtype":"refusal","is_error":true,"result":"Refused by safety policy"}',
            "",
            1,
        )
        self.assertEqual((claude_res.ok, claude_res.error_class), (False, "policy_refusal"))

        codex_res = ad.Codex().parse(
            '{"type":"error","message":"Request blocked: content_policy violation"}',
            "",
            1,
        )
        self.assertEqual((codex_res.ok, codex_res.error_class), (False, "policy_refusal"))

        agy_res = ad.Antigravity().parse(
            '{"status":"FAILED","error":"PROHIBITED_CONTENT safety filter"}',
            "",
            1,
        )
        self.assertEqual((agy_res.ok, agy_res.error_class), (False, "policy_refusal"))

        for lang in ("en", "es"):
            with self.subTest(lang=lang):
                from chorastra import provider_setup
                from chorastra.orchestrator import pedir_plan
                import tempfile as _tf
                from chorastra.store import Store

                with _tf.TemporaryDirectory() as tmp:
                    home = Path(tmp)
                    provider_setup.configure_language(home, lang)
                    st = Store(home / "chorastra.db")
                    cfg = {"language": lang, "providers": {}, "allow_commercial": False, "timeout_s": 60, "session_summarizer": None}
                    said = []
                    with self.assertRaises(PolicyError) as ctx:
                        pedir_plan(
                            st, cfg, home, "blocked prompt", "p", None, "personal",
                            ["fake:refusal", "fake:plan"], ["fake"], say=said.append,
                        )
                    tid = st.query("SELECT id FROM tasks WHERE kind='plan'")[0]["id"]
                    atts = st.task(tid)[1]
                    self.assertEqual(len(atts), 1)
                    self.assertEqual(atts[0]["provider"], "fake:refusal")
                    self.assertEqual((atts[0]["status"], atts[0]["error_class"]), ("failed", "policy_refusal"))
                    expected = messages.text("cli_orq_policy_refusal", cfg, provider="fake:refusal", task=tid)
                    self.assertEqual(str(ctx.exception), expected)
                    self.assertIn(expected, said)

    def test_el_orquestador_no_puede_invocar_chorastra(self):
        import json as _j
        tid, plan, _ = self.pedir(["fake:nest-plan"])
        out = self.store.task(tid)[1][0]["output"]
        self.assertTrue(out.startswith("rc=") and not out.startswith("rc=0"), out)
        self.assertRegex(out, r"anidamiento|no\s+puede\s+lanzar|nesting|cannot\s+start\s+more\s+agents")
        self.assertEqual(plan["pasos"], [])
        self.assertEqual(len(self.store.query("SELECT id FROM tasks WHERE kind='plan'")), 1)

    def test_ejecutar_sin_si_no_lanza_y_con_si_lanza_cada_paso_valido_via_chorastra(self):
        from chorastra.orchestrator import ejecutar
        tid, plan, _ = self.pedir(["fake:plan"], ejecutores=("fake",))
        lanzados = []

        class R:
            returncode = 0

        def run(argv, stdin=None):
            lanzados.append(argv)
            return R()
        self.assertEqual(ejecutar(self.store, tid, None, False, say=lambda m: None, run=run), 3)
        self.assertEqual(lanzados, [])
        self.assertEqual(ejecutar(self.store, tid, None, True, say=lambda m: None, run=run, skip_invalid=True), 0)
        self.assertEqual(len(lanzados), 1)                              # step 2 (codex) is skipped after confirmation
        self.assertEqual(lanzados[0][4:9], ["ask", "-p", "fake", "--data", "personal"])
        self.assertEqual(lanzados[0][-2:], ["--", "escribe la prueba"])

    def test_ejecutar_code_steps_with_folder_use_shared_agent_copy(self):
        import json as _j
        from chorastra.orchestrator import ejecutar
        repo = self.home / "repo"
        repo.mkdir()
        tid, _ = self.store.create_task(
            "plan", "ship helper",
            [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": "abc", "prompt_chars": 10}],
            meta={
                "data": "personal", "project": "demo", "session": None,
                "plan": {
                    "pasos": [
                        {"n": 1, "ejecutor": "fake", "tarea": "Create helper.py with add(a, b)", "valido": True, "motivo": None},
                        {"n": 2, "ejecutor": "fake", "tarea": "Explain how add handles negatives", "valido": True, "motivo": None},
                        {"n": 3, "ejecutor": "fake", "tarea": "Update helper.py to validate inputs", "valido": True, "motivo": None},
                    ],
                    "riesgos": None,
                },
            },
        )
        calls = []
        said = []
        created_agents = []

        class R:
            returncode = 0

        def run(argv, stdin=None):
            calls.append(argv)
            cmd = argv[4]
            if cmd == "agent":
                at, (aa,) = self.store.create_task(
                    "agent", argv[-1],
                    [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": "x", "prompt_chars": 5}],
                    meta={"project": "demo", "mode": "edit"},
                )
                self.store.attempt_running(aa, 1)
                self.store.attempt_finish(aa, "succeeded", output="edited", usage={})
                created_agents.append(at)
            else:
                qt, (qa,) = self.store.create_task(
                    "ask", argv[-1],
                    [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": "y", "prompt_chars": 5}],
                    meta={"project": "demo"},
                )
                self.store.attempt_running(qa, 1)
                self.store.attempt_finish(qa, "succeeded", output="explained", usage={})
            return R()

        rc = ejecutar(self.store, tid, None, True, say=said.append, run=run, home=self.home, folder=repo)
        self.assertEqual(rc, 0)
        self.assertEqual([c[4] for c in calls], ["agent", "ask", "agent"])
        self.assertNotIn("--continue-copy", calls[0])
        self.assertIn("--mode", calls[0])
        self.assertEqual(calls[0][calls[0].index("--mode") + 1], "edit")
        self.assertIn("--continue-copy", calls[2])
        self.assertEqual(calls[2][calls[2].index("--continue-copy") + 1], created_agents[0])
        meta = _j.loads(self.store.task(tid)[0]["meta"])
        self.assertEqual(meta["agent_copy_task"], created_agents[0])
        self.assertTrue(any(f"changes {created_agents[-1]}" in m for m in said), said)

    def test_ejecutar_code_step_without_folder_warns_text_only(self):
        from chorastra.orchestrator import ejecutar
        (self.home / "config.json").write_text('{"language": "en"}\n', encoding="utf-8")
        tid, _ = self.store.create_task(
            "plan", "fix greet",
            [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": "abc", "prompt_chars": 10}],
            meta={
                "data": "personal", "project": "demo", "session": None,
                "plan": {
                    "pasos": [
                        {"n": 1, "ejecutor": "fake", "tarea": "Edit app.py to fix greet", "valido": True, "motivo": None},
                    ],
                    "riesgos": None,
                },
            },
        )
        calls = []
        said_dry = []
        said_run = []

        class R:
            returncode = 0

        def run(argv, stdin=None):
            calls.append(argv)
            return R()

        self.assertEqual(ejecutar(self.store, tid, None, False, say=said_dry.append, run=run, home=self.home), 3)
        self.assertTrue(any("text" in m.lower() and "folder" in m.lower() for m in said_dry), said_dry)
        self.assertEqual(ejecutar(self.store, tid, None, True, say=said_run.append, run=run, home=self.home), 0)
        self.assertEqual(calls[0][4], "ask")
        self.assertTrue(any("text" in m.lower() and "folder" in m.lower() for m in said_run), said_run)

    def test_parse_plan_explicit_step_type_overrides_verb_heuristic(self):
        texto = "\n".join([
            "STEP 1 | fake | edit | Inspect README and note versions",
            "STEP 2 | fake | text | Update README wording ideas only",
            "STEP 3 | fake | shell | Run arbitrary command",
            "STEP 4 | fake | Legacy step without explicit type",
        ])
        parsed = orchestration.parse_plan(texto, ["fake"])
        pasos = parsed["pasos"]
        self.assertEqual(pasos[0]["tipo"], "edit")
        self.assertTrue(pasos[0]["valido"])
        self.assertEqual(pasos[1]["tipo"], "text")
        self.assertTrue(pasos[1]["valido"])
        self.assertFalse(pasos[2]["valido"])
        self.assertIn("invalid step type", (pasos[2]["motivo"] or "").lower())
        self.assertEqual(pasos[3]["tipo"], "text")

        from chorastra.orchestrator import is_code_step, render_plan
        # Explicit type wins over verb guessing.
        self.assertTrue(is_code_step(pasos[0]))
        self.assertFalse(is_code_step(pasos[1]))
        # Missing explicit type falls back to verb list.
        self.assertFalse(is_code_step(pasos[3]))
        self.assertTrue(is_code_step({"tarea": "Create helper.py", "tipo": None}))

        rendered = render_plan("T-1", "fake", parsed, {"language": "en"})
        self.assertIn("edit", rendered)
        self.assertIn("text", rendered)

    def test_plan_handoff_separate_from_objective_and_text_step_reads_shared_copy(self):
        import subprocess, tempfile as _tf
        from chorastra import agent, workcopy
        from chorastra.orchestrator import ejecutar

        repo_tmp = _tf.TemporaryDirectory()
        self.addCleanup(repo_tmp.cleanup)
        repo = Path(repo_tmp.name) / "repo"
        repo.mkdir()
        (repo / "greet.py").write_text("OLD_CONTENT\n", encoding="utf-8")
        subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@localhost", "add", "-A"], cwd=repo, check=True)
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "init"], cwd=repo, check=True)

        tid, _ = self.store.create_task(
            "plan", "ship greet",
            [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": "abc", "prompt_chars": 10}],
            meta={
                "data": "personal", "project": "demo", "session": None,
                "plan": {
                    "pasos": [
                        {"n": 1, "ejecutor": "fake", "tipo": "edit", "tarea": "Update greet.py", "valido": True, "motivo": None},
                        {"n": 2, "ejecutor": "fake", "tipo": "text", "tarea": "Summarize greet.py", "valido": True, "motivo": None},
                    ],
                    "riesgos": None,
                },
            },
        )
        calls = []
        shared_cwd = []

        class R:
            returncode = 0

        def run(argv, stdin=None):
            calls.append(list(argv))
            if argv[4] == "agent":
                at, (aa,) = self.store.create_task(
                    "agent", argv[-1],
                    [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": "x", "prompt_chars": 5}],
                    meta={"project": "demo", "mode": "edit"},
                )
                info = workcopy.prepare(repo, self.home, at)
                (Path(info["cwd"]) / "greet.py").write_text("UPDATED_IN_COPY\n", encoding="utf-8")
                shared_cwd.append(Path(info["cwd"]))
                self.store.set_meta(at, "agent.workcopy", workcopy=info)
                self.store.attempt_running(aa, 1)
                self.store.attempt_finish(aa, "succeeded", output="Updated greet.py cleanly.", usage={})
            else:
                qt, (qa,) = self.store.create_task(
                    "ask", argv[-1],
                    [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": "y", "prompt_chars": 5}],
                    meta={"project": "demo"},
                )
                self.store.attempt_running(qa, 1)
                self.store.attempt_finish(qa, "succeeded", output="Summary ready.", usage={})
            return R()

        rc = ejecutar(self.store, tid, None, True, say=lambda _m: None, run=run, home=self.home, folder=repo)
        self.assertEqual(rc, 0)
        self.assertEqual([c[4] for c in calls], ["agent", "ask"])
        ask_argv = calls[1]
        # Original step task stays pure; previous summary arrives via --handoff=...
        self.assertEqual(ask_argv[-2:], ["--", "Summarize greet.py"])
        self.assertTrue(any(tok.startswith("--handoff=") and "Updated greet.py cleanly." in tok for tok in ask_argv), ask_argv)
        # Named file is attached from the shared working copy, not the untouched repo.
        self.assertIn("-f", ask_argv)
        attached = Path(ask_argv[ask_argv.index("-f") + 1])
        self.assertEqual(attached.resolve(), (shared_cwd[0] / "greet.py").resolve())
        self.assertEqual(attached.read_text(encoding="utf-8"), "UPDATED_IN_COPY\n")

        # Verify agent.run_agent stores pure task as objective while sending handoff to the model.
        seen_prompts = []

        def fake_attempt(store, tid_, aid_, adp, prompt, model, run_dir, timeout_s, opts=None):
            seen_prompts.append(prompt)
            store.attempt_running(aid_, 1)
            store.attempt_finish(aid_, "succeeded", output="done", usage={})

        from chorastra import adapters as ad
        with patch.object(agent, "run_attempt", side_effect=fake_attempt):
            at2 = agent.run_agent(
                self.store,
                {"language": "en", "allow_commercial": False, "auto_commercial": False,
                 "providers": {"fake": {"enabled": True, "data": ["personal"]}}},
                self.home, repo, "Refactor greet.py", "fake", adapter=ad.Fake("fake"),
                modo="lectura", progress=False, auto_verify=False, handoff="Step 1 changed greeting.",
            )
        self.assertEqual(self.store.task(at2)[0]["objective"], "Refactor greet.py")
        self.assertIn("Step 1 changed greeting.", seen_prompts[0])

    def test_ejecutar_does_not_confirm_spend_by_default_and_stops_over_threshold(self):
        import json, subprocess, tempfile as _tf
        from chorastra import permissions
        from chorastra.orchestrator import ejecutar, ejecutar_argv, plan_spend_warnings
        from chorastra.policy import PolicyError

        repo_tmp = _tf.TemporaryDirectory()
        self.addCleanup(repo_tmp.cleanup)
        repo = Path(repo_tmp.name) / "repo"
        repo.mkdir()
        (repo / "a.py").write_text("x = 1\n", encoding="utf-8")
        subprocess.run(["git", "init", "-q"], cwd=repo, check=True)

        # Default ejecutar_argv never includes --confirm-spend.
        argv_default = ejecutar_argv(
            {"n": 1, "ejecutor": "claude", "tipo": "edit", "tarea": "Edit a.py"},
            "demo", None, "personal", folder=repo,
        )
        self.assertNotIn("--confirm-spend", argv_default)
        argv_confirmed = ejecutar_argv(
            {"n": 1, "ejecutor": "claude", "tipo": "edit", "tarea": "Edit a.py"},
            "demo", None, "personal", folder=repo, confirm_spend=True,
        )
        self.assertIn("--confirm-spend", argv_confirmed)

        # Commercial step over project threshold stops on run and warns on dry-run.
        permissions.set_(self.home, "demo", umbral_tokens=100)
        cfg = {
            "language": "en", "allow_commercial": True, "auto_commercial": False,
            "providers": {"claude": {"enabled": True, "data": ["personal"]}},
        }
        (self.home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")
        tid, _ = self.store.create_task(
            "plan", "commercial edit",
            [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": "a", "prompt_chars": 5}],
            meta={
                "data": "personal", "project": "demo", "session": None, "folder": str(repo),
                "plan": {
                    "pasos": [
                        {"n": 1, "ejecutor": "claude", "tipo": "edit", "tarea": "Edit a.py", "valido": True, "motivo": None},
                    ],
                    "riesgos": None,
                },
            },
        )
        warnings = plan_spend_warnings(self.store, cfg, self.home, tid, None, repo)
        self.assertEqual(len(warnings), 1)
        self.assertIn("100", warnings[0])

        calls = []

        class R:
            returncode = 0

        def run(argv, stdin=None):
            calls.append(list(argv))
            return R()

        dry_lines = []
        self.assertEqual(ejecutar(self.store, tid, None, False, say=dry_lines.append, run=run, home=self.home, folder=repo), 3)
        self.assertTrue(any("--confirm-spend" in m for m in dry_lines), dry_lines)
        with self.assertRaises(PolicyError):
            ejecutar(self.store, tid, None, True, say=lambda _m: None, run=run, home=self.home, folder=repo)
        self.assertEqual(calls, [])

        # With explicit confirm_spend=True, step proceeds and passes --confirm-spend.
        self.assertEqual(
            ejecutar(self.store, tid, None, True, say=lambda _m: None, run=run, home=self.home, folder=repo, confirm_spend=True),
            0,
        )
        self.assertIn("--confirm-spend", calls[0])

    def test_parse_plan_omitted_executor_adorned_types_synonyms_and_invalid_step_gate(self):
        from chorastra.orchestrator import ejecutar
        from chorastra.policy import PolicyError

        prompt = orchestration.prompt_plan("", "Add check", ["qwen-test", "oss-test"])
        self.assertIn("STEP 1 | qwen-test | edit |", prompt)
        self.assertNotIn("| ollama |", prompt)

        texto = "\n".join([
            "STEP 1 | text | Summarize app.py",
            "STEP 2 | **edit** | Fix bug in app.py",
            "STEP 3 | qwen-test | `edit` | Add helper",
            "STEP 4 | qwen-test | <edit> | Update README",
            "STEP 5 | qwen-test | [text] | Explain diff",
            "STEP 6 | qwen-test | editar | Patch handler",
            "STEP 7 | qwen-test | code | Refactor parser",
            "STEP 8 | qwen-test | texto | Describe flow",
        ])
        parsed = orchestration.parse_plan(texto, ["qwen-test", "oss-test"])
        pasos = parsed["pasos"]
        self.assertEqual(len(pasos), 8)
        self.assertTrue(all(p["valido"] for p in pasos), pasos)
        self.assertEqual(pasos[0]["ejecutor"], "qwen-test")
        self.assertEqual(pasos[0]["tipo"], "text")
        self.assertTrue(pasos[0].get("ejecutor_asignado"))
        self.assertEqual(pasos[1]["ejecutor"], "qwen-test")
        self.assertEqual(pasos[1]["tipo"], "edit")
        self.assertTrue(pasos[1].get("ejecutor_asignado"))
        self.assertEqual([p["tipo"] for p in pasos[2:]], ["edit", "edit", "text", "edit", "edit", "text"])
        self.assertFalse(pasos[2].get("ejecutor_asignado"))

        # Plan with an invalid step must warn on dry-run and require confirmation before skipping.
        tid, _ = self.store.create_task(
            "plan", "mixed plan",
            [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": "a", "prompt_chars": 5}],
            meta={
                "data": "personal", "project": "demo", "session": None,
                "plan": {
                    "pasos": [
                        {"n": 1, "ejecutor": "fake", "tipo": "text", "tarea": "Explain", "valido": True, "motivo": None},
                        {"n": 2, "ejecutor": "unknown", "tipo": "text", "tarea": "Bad step", "valido": False, "motivo": "disallowed executor: unknown"},
                    ],
                    "riesgos": None,
                },
            },
        )
        (self.home / "config.json").write_text('{"language":"en"}\n', encoding="utf-8")
        calls = []

        class R:
            returncode = 0

        def run(argv, stdin=None):
            calls.append(list(argv))
            return R()

        dry_out = []
        self.assertEqual(ejecutar(self.store, tid, None, False, say=dry_out.append, run=run, home=self.home), 3)
        self.assertTrue(any("2" in m and ("skip" in m.lower() or "omit" in m.lower()) for m in dry_out), dry_out)
        with self.assertRaises(PolicyError) as ctx:
            ejecutar(self.store, tid, None, True, say=lambda _m: None, run=run, home=self.home)
        self.assertIn("--skip-invalid", str(ctx.exception))
        self.assertEqual(calls, [])

        # With explicit skip_invalid=True, valid step runs and warns about skipped step.
        run_out = []
        self.assertEqual(
            ejecutar(self.store, tid, None, True, say=run_out.append, run=run, home=self.home, skip_invalid=True),
            0,
        )
        self.assertEqual(len(calls), 1)
        self.assertTrue(any("2" in m for m in run_out), run_out)

    def test_step_type_resolved_once_on_server_and_consistent_in_api_and_execution(self):
        from chorastra import ui_routes
        from chorastra.orchestrator import is_code_step

        # Legacy 3-column plan without explicit type resolves and saves tipo once in parse_plan.
        parsed = orchestration.parse_plan(
            "STEP 1 | fake | Create helper.py\nSTEP 2 | fake | Explain helper.py",
            ["fake"],
        )
        self.assertEqual(parsed["pasos"][0]["tipo"], "edit")
        self.assertEqual(parsed["pasos"][1]["tipo"], "text")
        self.assertTrue(is_code_step(parsed["pasos"][0]))
        self.assertFalse(is_code_step(parsed["pasos"][1]))

        # Legacy DB plan row missing tipo is normalized on the server before reaching the UI.
        tid, _ = self.store.create_task(
            "plan", "legacy plan",
            [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": "a", "prompt_chars": 5}],
            meta={
                "project": "demo", "session": "s1", "data": "personal",
                "plan": {
                    "pasos": [
                        {"n": 1, "ejecutor": "fake", "tarea": "Create helper.py", "valido": True, "motivo": None},
                        {"n": 2, "ejecutor": "fake", "tarea": "Summarize helper.py", "valido": True, "motivo": None},
                    ],
                    "riesgos": None,
                },
            },
        )
        sent = {}

        class _H:
            def _send(self, code, payload):
                sent["code"] = code
                sent["payload"] = payload

        ui_routes._get_session(_H(), self.store, {"project": ["demo"], "session": ["s1"]}, None)
        self.assertEqual(sent["code"], 200)
        served_pasos = sent["payload"][0]["orq"]["plan"]["pasos"]
        self.assertEqual(served_pasos[0]["tipo"], "edit")
        self.assertEqual(served_pasos[1]["tipo"], "text")
        self.assertEqual(served_pasos[0]["tipo"] == "edit", is_code_step(served_pasos[0]))
        self.assertEqual(served_pasos[1]["tipo"] == "edit", is_code_step(served_pasos[1]))

    def test_text_step_without_named_files_attaches_small_repo_or_lists_large_repo(self):
        import tempfile as _tf
        from chorastra.orchestrator import ejecutar

        # Small folder: text step naming no files attaches all safe files (skipping .env and what is not UTF-8 text).
        small_tmp = _tf.TemporaryDirectory()
        self.addCleanup(small_tmp.cleanup)
        small_repo = Path(small_tmp.name) / "small"
        small_repo.mkdir()
        (small_repo / "a.py").write_text("A = 1\n", encoding="utf-8")
        (small_repo / "b.py").write_text("B = 2\n", encoding="utf-8")
        (small_repo / ".env").write_text("SECRET=1\n", encoding="utf-8")
        (small_repo / "old.txt").write_bytes(b"caf\xe9\n")

        t_small, _ = self.store.create_task(
            "plan", "small summary",
            [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": "a", "prompt_chars": 5}],
            meta={
                "data": "personal", "project": "demo", "session": None,
                "plan": {
                    "pasos": [
                        {"n": 1, "ejecutor": "fake", "tipo": "text", "tarea": "Summarize the project", "valido": True, "motivo": None},
                    ],
                    "riesgos": None,
                },
            },
        )
        small_calls = []

        class R:
            returncode = 0

        self.assertEqual(
            ejecutar(self.store, t_small, None, True, say=lambda _m: None, run=lambda argv, stdin=None: (small_calls.append(list(argv)), R())[1], home=self.home, folder=small_repo),
            0,
        )
        attached = [Path(small_calls[0][i + 1]).name for i, tok in enumerate(small_calls[0]) if tok == "-f"]
        self.assertEqual(sorted(attached), ["a.py", "b.py"])

        # Large folder (>20 safe files): text step naming no files sends file list instead of attaching all.
        big_tmp = _tf.TemporaryDirectory()
        self.addCleanup(big_tmp.cleanup)
        big_repo = Path(big_tmp.name) / "big"
        big_repo.mkdir()
        for idx in range(24):
            (big_repo / f"f_{idx:02d}.py").write_text(f"X = {idx}\n", encoding="utf-8")

        t_big, _ = self.store.create_task(
            "plan", "big summary",
            [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": "b", "prompt_chars": 5}],
            meta={
                "data": "personal", "project": "demo", "session": None,
                "plan": {
                    "pasos": [
                        {"n": 1, "ejecutor": "fake", "tipo": "text", "tarea": "Summarize the project", "valido": True, "motivo": None},
                    ],
                    "riesgos": None,
                },
            },
        )
        big_calls = []
        self.assertEqual(
            ejecutar(self.store, t_big, None, True, say=lambda _m: None, run=lambda argv, stdin=None: (big_calls.append(list(argv)), R())[1], home=self.home, folder=big_repo),
            0,
        )
        self.assertNotIn("-f", big_calls[0])
        self.assertEqual(big_calls[0][-2:], ["--", "Summarize the project"])
        handoffs = [tok for tok in big_calls[0] if tok.startswith("--handoff=")]
        self.assertEqual(len(handoffs), 1, big_calls[0])
        self.assertIn("f_00.py", handoffs[0])
        self.assertIn("f_23.py", handoffs[0])
