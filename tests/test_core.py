"""Pruebas de contrato. Usan proveedores simulados (subprocesos reales) y no llaman a ningún servicio."""
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from support_env import override_env

from support_env import LOCAL_MODELS, config_with_local_models

from synodia import adapters as ad  # noqa: E402
from synodia.handoff import render, usage_by_provider  # noqa: E402
from synodia.policy import DEFAULT_CONFIG, PolicyError, admit, build_context, load_config  # noqa: E402
from synodia.runner import pid_alive, run_task  # noqa: E402
from synodia.store import Store  # noqa: E402

FIXTURES = ROOT / "tests" / "fixtures"


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name)
        self.store = Store(self.home / "synodia.db")

    def tearDown(self):
        self.tmp.cleanup()

    def run_fakes(self, behaviors, timeout=30, prompt="hola"):
        adapters = [ad.Fake(f"fake{i}", b) for i, b in enumerate(behaviors)]
        tid, aids = self.store.create_task("council", prompt, [{"provider": a.name, "simulated": True}
                                                               for a in adapters])
        return run_task(self.store, tid, list(zip(aids, adapters, [None] * len(adapters))), prompt,
                        self.home / "runs", timeout_s=timeout)


class TestPolicy(Base):
    def write_cfg(self, **over):
        cfg = json.loads(json.dumps(config_with_local_models(DEFAULT_CONFIG)))
        cfg.update(over)
        (self.home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")
        return cfg

    def test_commercial_flag_must_be_literal_boolean(self):
        for bad in ("false", "true", 1, 0, None):
            self.write_cfg(allow_commercial=bad)
            with self.assertRaises(PolicyError, msg=repr(bad)):
                load_config(self.home)

    def test_commercial_denied_by_default_and_allowed_only_with_true(self):
        cfg = load_config(self.home)  # crea los valores por defecto
        with self.assertRaises(PolicyError):
            admit(cfg, ad.Codex(), "personal")
        admit(self.write_cfg(), ad.registry({"local_models": LOCAL_MODELS})["ollama"], "work")
        cfg = self.write_cfg(allow_commercial=True)
        admit(load_config(self.home), ad.Codex(), "personal")
        with self.assertRaises(PolicyError):
            admit(load_config(self.home), ad.Codex(), "work")   # datos laborales nunca a cuenta personal
        with self.assertRaises(PolicyError):
            admit(load_config(self.home), ad.Codex(), "secreto")

    def test_context_is_never_truncated_silently(self):
        f = self.home / "a.txt"
        f.write_text("x" * 500 + "\nlinea2\nlinea3\n", encoding="utf-8")
        with self.assertRaises(PolicyError):
            build_context([str(f)], budget=100)
        text, refs = build_context([f"{f}:2-3"], budget=100)
        self.assertIn("linea2\nlinea3", text)
        self.assertEqual(refs[0]["lines"], [2, 3])
        self.assertEqual(len(refs[0]["sha256_16"]), 16)

    def test_protected_roots_are_refused(self):
        d = self.home / "Windows" / "System32"
        d.mkdir(parents=True)
        (d / "x.md").write_text("no", encoding="utf-8")
        with self.assertRaises(PolicyError):
            build_context([str(d / "x.md")], 1000)


class TestRunner(Base):
    def test_parallel_attempts_are_independent_and_no_extra_call(self):
        task, att = self.run_fakes(["ok", "fail"])
        self.assertEqual(task["status"], "partial")
        self.assertEqual(len(att), 2)                       # ninguna llamada de coordinación añadida
        self.assertEqual(att[0]["status"], "succeeded")
        self.assertEqual(att[0]["output"], "eco:hola")
        self.assertEqual(att[1]["status"], "failed")
        self.assertTrue(all(a["simulated"] == 1 for a in att))

    def test_rate_limit_is_classified_recorded_and_not_retried(self):
        task, att = self.run_fakes(["ratelimit"])
        self.assertEqual(task["status"], "waiting_quota")
        self.assertEqual(att[0]["status"], "rate_limited")
        self.assertEqual(len(self.store.query("SELECT * FROM attempts")), 1)
        q = self.store.query("SELECT state FROM quota_obs")
        self.assertEqual(q, [])  # un proveedor simulado no genera observaciones de cuota

    @unittest.skipUnless(os.name == "nt", "Job Objects solo en Windows")
    def test_timeout_kills_orphaned_grandchild_through_job(self):             # REV-01 H07
        from synodia.runner import pid_alive
        task, att = self.run_fakes(["orphan"], timeout=3)
        self.assertEqual(att[0]["status"], "timeout")
        pid = int((self.home / "runs" / att[0]["id"] / "nieto.pid").read_text())
        time.sleep(0.5)
        self.assertFalse(pid_alive(pid), "el nieto huérfano sigue vivo")

    def test_cancel_kills_process_and_keeps_other_result(self):
        adapters = [ad.Fake("fast", "slow-ok"), ad.Fake("slow", "slow")]
        tid, aids = self.store.create_task("council", "x", [{"provider": a.name, "simulated": True} for a in adapters])
        threading.Timer(3.0, self.store.request_cancel, args=(tid,)).start()
        t0 = time.time()
        task, att = run_task(self.store, tid, list(zip(aids, adapters, [None, None])), "x", self.home / "runs", 60)
        self.assertLess(time.time() - t0, 15)
        self.assertEqual(att[0]["status"], "succeeded")
        self.assertEqual(att[1]["status"], "cancelled")
        self.assertFalse(pid_alive(att[1]["pid"]))
        self.assertEqual(task["status"], "partial")

    def test_timeout(self):
        task, att = self.run_fakes(["slow"], timeout=1.5)
        self.assertEqual(att[0]["status"], "timeout")
        self.assertEqual(task["status"], "failed")

    def test_reconcile_marks_dead_running_attempts_and_finish_is_idempotent(self):
        tid, (a1, a2) = self.store.create_task("council", "x", [{"provider": "p1"}, {"provider": "p2"}])
        self.store.attempt_running(a1, 999999)    # PID inexistente: simula cierre abrupto
        self.store.attempt_running(a2, os.getpid())
        self.store.attempt_finish(a2, "succeeded", output="valioso")
        fixed = self.store.reconcile(pid_alive)
        self.assertEqual(fixed, [a1])
        self.store.attempt_finish(a2, "failed", error="no debe sobrescribir")
        t, att = self.store.task(tid)
        self.assertEqual([x["status"] for x in att], ["interrupted", "succeeded"])
        self.assertEqual(att[1]["output"], "valioso")
        self.assertEqual(t["status"], "partial")


class TestReviewFindings(Base):
    """Regresiones de las revisiones ORQ-REV-01 (Codex) y ORQ-REV-02 (Antigravity) del 15-12-2026."""

    def test_reconcile_never_touches_queued(self):                      # REV-01 H01
        tid, (aid,) = self.store.create_task("ask", "x", [{"provider": "p"}])
        self.assertEqual(self.store.reconcile(lambda pid: False), [])
        self.assertEqual(self.store.task(tid)[1][0]["status"], "queued")

    def test_claim_is_exclusive_and_respects_prior_cancel(self):         # REV-01 H02, H03
        tid, (a1,) = self.store.create_task("ask", "x", [{"provider": "p"}])
        self.assertTrue(self.store.claim(a1))
        self.assertFalse(self.store.claim(a1))
        tid2, (a2,) = self.store.create_task("ask", "y", [{"provider": "p"}])
        self.store.request_cancel(tid2)
        self.assertFalse(self.store.claim(a2))
        self.assertEqual(self.store.task(tid2)[1][0]["status"], "cancelled")

    def test_adapter_exception_is_persisted_as_failure(self):           # REV-01 H05
        class Boom(ad.Fake):
            def parse(self, *a):
                raise RuntimeError("parser roto")
        tid, (aid,) = self.store.create_task("ask", "x", [{"provider": "boom", "simulated": True}])
        task, att = run_task(self.store, tid, [(aid, Boom("boom"), None)], "x", self.home / "runs", 30)
        self.assertEqual((att[0]["status"], att[0]["error_class"]), ("failed", "internal"))
        self.assertEqual(task["status"], "failed")

    def test_large_prompt_to_process_that_ignores_stdin_still_times_out(self):  # REV-01 H06
        task, att = self.run_fakes(["slow"], timeout=1.5, prompt="x" * 2_000_000)
        self.assertEqual(att[0]["status"], "timeout")

    def test_protected_paths_case_insensitive_by_component(self):        # REV-02 #2
        from synodia.policy import is_protected
        self.assertTrue(is_protected(Path("C:/Windows/System32/a.txt")))
        self.assertTrue(is_protected(Path("C:/WINDOWS/SysWOW64/a.dll")))
        self.assertFalse(is_protected(Path("C:/Windows/NotSystem32/a.txt")))

    def test_installation_policy_applies_with_an_alternate_state_directory(self):
        from unittest.mock import patch
        from synodia.policy import is_protected
        installation = self.home / "installation"
        alternate = self.home / "alternate"
        installation.mkdir()
        alternate.mkdir()
        rules = installation / "protected_paths.json"
        rules.write_text(json.dumps({"components": ["Owner project"], "excluded_local_models": ["private:latest"]}),
                         encoding="utf-8")
        (alternate / rules.name).write_text(json.dumps({"components": ["Local project"]}), encoding="utf-8")
        with patch("synodia.policy.default_state", return_value=installation), override_env("SYNODIA_HOME", str(alternate)):
            self.assertTrue(is_protected(self.home / "OWNER PROJECT" / "example.txt"))
            self.assertTrue(is_protected(self.home / "LOCAL PROJECT" / "example.txt"))
            self.assertFalse(is_protected(self.home / "other owner project" / "example.txt"))
            self.assertNotIn("ollama", ad.registry({"ollama_model": "private:latest"}))
            with self.assertRaises(PolicyError):
                ad.registry({"local_models": LOCAL_MODELS})["ollama"].spec("synthetic example", "PRIVATE:latest")

    def test_config_types_are_validated(self):                           # REV-02 #6
        cfg = json.loads(json.dumps(config_with_local_models(DEFAULT_CONFIG)))
        cfg["providers"]["codex"]["data"] = "not_work"
        (self.home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")
        with self.assertRaises(PolicyError):
            load_config(self.home)

    def test_invalid_ranges_are_rejected(self):                         # REV-02 #7
        f = self.home / "b.txt"
        f.write_text("1\n2\n3\n", encoding="utf-8")
        for r in ("0-2", "3-2", "1-99"):
            with self.assertRaises(PolicyError, msg=r):
                build_context([f"{f}:{r}"], 1000)

    def test_agy_prompt_starting_with_dash_or_slash_is_neutralized(self):  # REV-02 #1
        if not ad.shutil.which("agy"):
            self.skipTest("agy no instalado")
        for p in ("--yolo", "/plan", "  /x"):
            argv = ad.Antigravity().spec(p, None).argv
            self.assertTrue(argv[2].startswith("Solicitud:"), argv[2])

    def test_agy_texto_pide_no_usar_herramientas(self):
        # 11 intentos denied_tool (~166 K tokens) hasta el 17-12-2026: en modo texto se pide responder sin herramientas
        if not ad.shutil.which("agy"):
            self.skipTest("agy no instalado")
        for cls in (ad.Antigravity, ad.AntigravityClaude):
            self.assertTrue(cls().spec("revisa esto", None).argv[2].endswith(ad.AGY_TEXT_ONLY))
        from synodia.agent import AgyAgent        # el agente sí usa herramientas: no lleva la instrucción
        self.assertNotIn("AGY_TEXT_ONLY", Path(__file__).resolve().parents[1].joinpath("synodia", "agent.py").read_text(encoding="utf-8"))
        self.assertIsNot(AgyAgent.spec, ad.Antigravity.spec)

    def test_effort_reaches_both_clis(self):
        if not (ad.shutil.which("agy") and ad.shutil.which("codex")):
            self.skipTest("clientes no instalados")
        self.assertEqual(ad.Antigravity().spec("x", None, effort="low").argv[-2:], ["--effort", "low"])
        self.assertIn("model_reasoning_effort=minimal", ad.Codex().spec("x", None, effort="none").argv)
        self.assertIn("model_reasoning_effort=low", ad.Codex().spec("x", None).argv)   # valor por defecto

    def test_httpcall_rejects_file_scheme(self):                        # REV-02 #3
        p = subprocess.run([sys.executable, "-B", "-m", "synodia.httpcall"], cwd=ROOT, capture_output=True, text=True,
                           input=json.dumps({"url": "file://localhost/C:/x", "style": "ollama", "model": "m",
                                             "prompt": "p"}))
        self.assertEqual(p.returncode, 2)

    def test_codex_without_turn_completed_is_not_success(self):         # REV-02 #8
        out = '{"type":"thread.started","thread_id":"t"}\n{"type":"item.completed","item":{"type":"agent_message","text":"a medias"}}'
        r = ad.Codex().parse(out, "", 0)
        self.assertFalse(r.ok)
        self.assertEqual(r.error_class, "parse_error")


class TestHandoffOfAttempts(Base):
    def test_supersede_keeps_success_and_completes_task(self):
        task, att = self.run_fakes(["ok", "ratelimit"])
        self.assertEqual(task["status"], "partial")
        ok, limited = att
        with self.assertRaises(ValueError):
            self.store.supersede(ok["id"], "otro")               # un éxito nunca se repite
        tid, new = self.store.supersede(limited["id"], "fake-relevo", simulated=True)
        with self.assertRaises(ValueError):
            self.store.supersede(limited["id"], "otro")          # no se releva dos veces
        task, _ = run_task(self.store, tid, [(new, ad.Fake("fake-relevo"), None)], "hola", self.home / "runs", 30)
        t, att = self.store.task(tid)
        self.assertEqual(t["status"], "completed")
        self.assertEqual([x["status"] for x in att], ["succeeded", "rate_limited", "succeeded"])
        self.assertEqual(att[1]["superseded_by"], new)


class TestQuotaReserve(Base):
    def test_provider_below_reserve_is_refused_unless_explicit(self):
        from synodia.cli import reserve_guard
        cfg = {"quota_reserve_pct": 5}
        reserve_guard(self.store, cfg, ad.Codex(), False)                  # sin observación: no bloquea
        self.store.observe_quota("codex", "limited", "usuario", window="plan", unit="%", remaining=1)
        with self.assertRaises(PolicyError):
            reserve_guard(self.store, cfg, ad.Codex(), False)
        reserve_guard(self.store, cfg, ad.Codex(), True)                   # orden explícita
        reserve_guard(self.store, cfg, ad.registry({"local_models": LOCAL_MODELS})["ollama"], False)     # local nunca en reserva
        self.store.observe_quota("codex", "available", "usuario", window="plan", unit="%", remaining=40)
        reserve_guard(self.store, cfg, ad.Codex(), False)                  # manda la última observación
        self.store.observe_quota("agy", "limited", "agy usage", window="w", unit="%", remaining=0,
                                 resets_at="2020-01-01T00:00:00Z")
        reserve_guard(self.store, cfg, ad.Antigravity(), False)            # ventana ya renovada

    def test_latest_window_drives_models_ui_and_reserve(self):
        from synodia.models import overview, render
        from synodia.router import reserve_state
        from synodia.ui import state

        weekly = "Weekly Limit Remaining"
        five_hour = "Five Hour Limit Remaining"
        observe = self.store.observe_quota
        observe("claude", "available", "claude rate_limit_event", window=f"Claude / {weekly}", remaining=32)
        observe("claude", "available", "claude rate_limit_event", window=f"Claude / {five_hour}", remaining=8)
        observe("claude", "available", "observación manual", window=weekly, remaining=17)
        observe("codex", "limited", "observación manual", remaining=1)
        observe("codex", "limited", "observación manual", window=weekly, remaining=1)
        observe("codex", "available", "codex app-server", window=f"Codex / {weekly}", remaining=98)
        observe("codex", "available", "codex app-server", window=f"Codex Extra / {weekly}", remaining=70)
        observe("opencode-free", "available", "observación manual", window=weekly, remaining=90)

        models = render(overview(self.store, {}), {"language": "es"})
        self.assertIn("17%  semana", models)
        self.assertIn("8%  5 h", models)
        self.assertNotIn("32%", models)
        self.assertIn("98%  semana", models)
        self.assertIn("70%  Codex Extra / semana", models)
        self.assertNotIn("opencode-free", models)

        providers = {row["name"]: row for row in state(self.store, {})["providers"]}
        self.assertNotIn("opencode-free", providers)
        for name, expected in {"claude": [17, 8], "codex": [98, 70]}.items():
            self.assertEqual([w["remaining"] for w in providers[name]["windows"]], expected)
        self.assertEqual(reserve_state(self.store, {}, "codex"), (70, f"Codex Extra / {weekly}"))
        self.assertEqual(reserve_state(self.store, {}, "claude"), (8, f"Claude / {five_hour}"))

    def test_localized_manual_window_merges_with_official_window(self):
        from synodia.models import windows
        from synodia.router import reserve_state
        self.store.observe_quota("claude", "available", "manual", window="semanal", remaining=8)
        self.store.observe_quota("claude", "available", "oficial",
                                 window="Claude / Weekly Limit Remaining", remaining=72)
        self.assertEqual([(w["window"], w["remaining"]) for w in windows(self.store, "claude", None)],
                         [("semanal", 72)])
        self.assertEqual(reserve_state(self.store, {}, "claude")[0], 72)
        self.store.observe_quota("claude", "available", "manual", window="5 horas", remaining=30)
        self.store.observe_quota("claude", "available", "oficial",
                                 window="Claude / Five Hour Limit Remaining", remaining=42)
        self.assertEqual([(w["window"], w["remaining"]) for w in windows(self.store, "claude", None)],
                         [("semanal", 72), ("5 horas", 42)])
        self.assertEqual(reserve_state(self.store, {}, "claude")[0], 42)

    def test_window_recency_uses_observation_time_and_does_not_revive_expired_alias(self):
        from unittest.mock import patch
        from synodia.models import windows

        now = time.time()
        label = "Weekly Limit Remaining"
        with patch("synodia.store.time.time", return_value=now - 20):
            self.store.observe_quota("claude", "limited", "oficial", window=f"Claude / {label}", remaining=8)
        with patch("synodia.store.time.time", return_value=now - 10):
            self.store.observe_quota("claude", "limited", "manual", window=label, remaining=2,
                                     resets_at="2000-01-01T00:00:00Z")
        with patch("synodia.store.time.time", return_value=now - 30):
            self.store.observe_quota("claude", "available", "manual", window=label, remaining=80)

        self.assertEqual(windows(self.store, "claude", None, now), [])


class TestContextSelection(Base):
    def test_selects_enclosing_symbol_ranks_by_terms_and_lists_omissions(self):
        from synodia.context import select
        repo = self.home / "repo"
        repo.mkdir()
        (repo / "m.py").write_text("def alfa():\n    return 'clave'\n\n\ndef beta():\n    x = 'clave'\n"
                                   "    return 'otra'\n", encoding="utf-8")
        (repo / "ignorado.py").write_text("clave = 1\n", encoding="utf-8")
        (repo / ".gitignore").write_text("ignorado.py\n", encoding="utf-8")
        for args in (["init", "-q"], ["add", "-A"], ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "b"]):
            subprocess.run(["git", "-C", str(repo), *args], check=True, stdin=subprocess.DEVNULL)
        sel = select(repo, ["clave", "otra"], budget=10_000)
        specs = [c["spec"] for c in sel["chosen"]]
        self.assertEqual(specs, ["m.py:1-2", "m.py:5-7"])                 # símbolos completos, nada ignorado
        tight = select(repo, ["clave", "otra"], budget=130)
        self.assertEqual([c["spec"] for c in tight["chosen"]], ["m.py:5-7"])   # beta tiene ambos términos
        self.assertEqual([c["spec"] for c in tight["omitted"]], ["m.py:1-2"])   # omisión explícita


class TestDerivedTerms(Base):
    def test_quoted_and_code_terms_first_absent_terms_dropped(self):
        from synodia.context import derive_terms
        repo = self.home / "r2"
        repo.mkdir()
        (repo / "a.py").write_text("def waiting_quota():\n    pass\nX = 'comun'\n", encoding="utf-8")
        (repo / "b.py").write_text("Y = 'comun'\n", encoding="utf-8")
        q = "¿Cuándo toma 'waiting_quota' y qué pasa con 'inexistente_xyz'? Revisa comun."
        self.assertEqual(derive_terms(q, repo), ["waiting_quota"])          # fuerte, presente; débiles no hacen falta
        self.assertEqual(derive_terms("explica comun", repo), ["comun"])    # sin fuertes: palabra larga presente


class TestAccountsAndRouting(Base):
    ROWS = [{"family": "Gemini Models", "window": "Weekly Limit Remaining", "remaining": 99.0,
             "resets": "2099-01-01T00:00:00Z", "raw": "x"},
            {"family": "Gemini Models", "window": "Five Hour Limit Remaining", "remaining": 96.0,
             "resets": "2099-01-01T05:00:00Z", "raw": "y"}]

    def test_account_switch_blocks_until_user_declares_it(self):
        from synodia.router import observe_agy, account_guard
        from synodia.policy import PolicyError
        observe_agy(self.store, self.ROWS)
        with self.assertRaises(PolicyError):                       # primera vez: falta declarar
            account_guard(self.store, ad.Antigravity())
        self.store.record_account("agy", "mia", self.store.account("agy")["fingerprint"], True, "usuario")
        observe_agy(self.store, self.ROWS)
        account_guard(self.store, ad.Antigravity())                 # misma huella: pasa
        other = [dict(r, resets="2099-02-02T00:00:00Z") for r in self.ROWS]
        observe_agy(self.store, other)                              # renovación cambió antes de cumplirse
        with self.assertRaises(PolicyError):
            account_guard(self.store, ad.Antigravity())
        self.assertIsNone(self.store.account("agy")["label"])

    def test_families_renew_on_different_dates_without_false_alarm(self):        # REV-03 #8
        from synodia.router import observe_agy, account_guard
        two = [{"family": "A", "window": "Weekly Limit Remaining", "remaining": 50.0, "resets": "2000-01-01T00:00:00Z", "raw": "a"},
               {"family": "B", "window": "Weekly Limit Remaining", "remaining": 50.0, "resets": "2099-01-01T00:00:00Z", "raw": "b"}]
        observe_agy(self.store, two)
        self.store.record_account("agy", "mia", self.store.account("agy")["fingerprint"], True, "usuario")
        renewed_a = [dict(two[0], resets="2099-06-01T00:00:00Z"), two[1]]  # solo A venció y renovó
        observe_agy(self.store, renewed_a)
        account_guard(self.store, ad.Antigravity())
        changed_b = [renewed_a[0], dict(two[1], resets="2099-09-09T00:00:00Z")]  # B cambia sin haber vencido
        observe_agy(self.store, changed_b)
        with self.assertRaises(Exception):
            account_guard(self.store, ad.Antigravity())

    def test_declared_account_without_fingerprint_keeps_label(self):
        from synodia.router import observe_agy, account_guard
        self.store.record_account("agy", "mia", None, True, "usuario")
        observe_agy(self.store, self.ROWS)
        account_guard(self.store, ad.Antigravity())
        self.assertEqual(self.store.account("agy")["label"], "mia")

    def test_null_quota_row_does_not_hide_reserve(self):                      # REV-03 #5
        from synodia.router import reserve_state
        from synodia.policy import DEFAULT_CONFIG
        self.store.observe_quota("codex", "limited", "t", window="w", unit="%", remaining=2)
        self.store.observe_quota("codex", "unknown", "t", window="w")
        self.assertEqual(reserve_state(self.store, DEFAULT_CONFIG, "codex")[0], 2)

    def test_natural_weekly_renewal_keeps_the_account(self):
        from synodia.router import observe_agy, account_guard
        past = [dict(r, resets="2000-01-01T00:00:00Z") for r in self.ROWS]
        observe_agy(self.store, past)
        self.store.record_account("agy", "mia", self.store.account("agy")["fingerprint"], True, "usuario")
        observe_agy(self.store, self.ROWS)                          # la renovación anterior ya pasó
        account_guard(self.store, ad.Antigravity())
        self.assertEqual(self.store.account("agy")["label"], "mia")

    def test_route_respects_auto_commercial_reserve_and_ranks_by_quota(self):
        from synodia.router import route
        from synodia.policy import DEFAULT_CONFIG, PolicyError
        cfg = json.loads(json.dumps(config_with_local_models(DEFAULT_CONFIG)))
        cfg["providers"].update({"c1": {"enabled": True, "data": ["personal"]},
                                 "c2": {"enabled": True, "data": ["personal"]}})
        reg = {"c1": ad.Fake("c1", commercial=True), "c2": ad.Fake("c2", commercial=True)}
        cfg["allow_commercial"] = True
        with self.assertRaises(PolicyError):                        # auto_commercial false: nunca nube sola
            route(self.store, cfg, reg, "personal")
        cfg["auto_commercial"] = True
        self.store.observe_quota("c1", "available", "t", window="w", unit="%", remaining=3)
        self.store.observe_quota("c2", "available", "t", window="w", unit="%", remaining=40)
        chosen, why = route(self.store, cfg, reg, "personal", n=2)
        self.assertEqual([x.name for x in chosen], ["c2"])          # c1 en reserva (3% <= 5%)
        self.assertTrue(any("c1: en reserva" in r for r in why))
        with self.assertRaises(PolicyError):
            route(self.store, cfg, reg, "work")                     # datos laborales: comercial no admitido

    def test_auto_claude_requires_recent_quota_but_manual_reserve_keeps_last_reading(self):
        from unittest.mock import patch
        from synodia.cli import reserve_guard
        from synodia.router import CLAUDE_AUTO_MAX_AGE_S, route
        from synodia.ui import state

        cfg = json.loads(json.dumps(config_with_local_models(DEFAULT_CONFIG)))
        cfg.update(allow_commercial=True, auto_commercial=True)
        cfg["providers"]["claude"] = {"enabled": True, "data": ["personal"]}
        cfg["providers"]["other"] = {"enabled": True, "data": ["personal"]}
        claude = ad.Fake("claude", commercial=True)
        other = ad.Fake("other", commercial=True)
        registry = {"claude": claude, "other": other}
        now = time.time()
        window = "Claude / Weekly Limit Remaining"
        with patch("synodia.store.time.time", return_value=now - CLAUDE_AUTO_MAX_AGE_S - 2):
            self.store.observe_quota("claude", "available", "test", window=window, remaining=68)

        chosen, why = route(self.store, cfg, registry, "personal", n=2)
        self.assertEqual([x.name for x in chosen], ["other"])
        self.assertIn("claude: cuota por confirmar", "\n".join(why))
        reserve_guard(self.store, cfg, claude, False)
        claude_ui = next(p for p in state(self.store, cfg)["providers"] if p["name"] == "claude")
        self.assertTrue(claude_ui["quota_needs_confirmation"])
        self.assertEqual(claude_ui["windows"][0]["remaining"], 68)

        self.store.observe_quota("claude", "available", "manual", window="Weekly Limit Remaining", remaining=61)
        chosen, _ = route(self.store, cfg, registry, "personal", n=2)
        self.assertEqual({x.name for x in chosen}, {"claude", "other"})
        claude_ui = next(p for p in state(self.store, cfg)["providers"] if p["name"] == "claude")
        self.assertFalse(claude_ui["quota_needs_confirmation"])


class TestQualityRouting(Base):
    """D18: con ≥5 veredictos y <50% se excluye del modo auto; con datos, el mejor puntuado va primero."""
    def _judge(self, name, values):
        for v in values:
            task = self.run_fakes(["ok"])[0]["id"]
            with self.store.tx() as c:
                c.execute("UPDATE attempts SET simulated=0, provider=? WHERE task_id=?", (name, task))
                c.execute("UPDATE tasks SET kind='ask' WHERE id=?", (task,))
            self.store.set_meta(task, "task.verdict", verdict=v, verdict_by="claude")

    def test_quality_orders_and_excludes(self):
        from synodia.router import route
        from synodia.policy import DEFAULT_CONFIG
        cfg = json.loads(json.dumps(config_with_local_models(DEFAULT_CONFIG))); cfg["allow_commercial"] = cfg["auto_commercial"] = True
        cfg["providers"].update({n: {"enabled": True, "data": ["personal"]} for n in ("c1", "c2", "c3")})
        reg = {n: ad.Fake(n, commercial=True) for n in ("c1", "c2", "c3")}
        self._judge("c1", ["rechazada"] * 4 + ["aceptada"])       # 1/5: calidad baja demostrada
        self._judge("c2", ["aceptada"] * 2)                       # poca muestra pero buena
        chosen, why = route(self.store, cfg, reg, "personal", n=2)
        self.assertEqual([x.name for x in chosen], ["c2", "c3"])
        self.assertTrue(any("c1: calidad baja medida" in r for r in why))


class TestAttemptVerdicts(Base):
    """D19: en consilio cada respuesta se juzga aparte y cuenta para su proveedor."""
    def test_per_answer_attribution(self):
        from synodia.quality import stats
        task = self.run_fakes(["ok", "ok"])
        tid, atts = task[0]["id"], task[1]
        with self.store.tx() as c:
            c.execute("UPDATE attempts SET simulated=0 WHERE task_id=?", (tid,))
        self.store.set_meta(tid, "attempt.verdict", attempt_verdicts={
            atts[0]["id"]: {"value": "aceptada", "by": "humano"}, atts[1]["id"]: {"value": "rechazada", "by": "humano"}})
        st = stats(self.store, "council")
        self.assertEqual(st[atts[0]["provider"]]["aceptadas"], 1)
        self.assertEqual(st[atts[1]["provider"]]["aceptadas"], 0)

    def test_report_counts_council_judged_per_answer_as_reviewed(self):
        from synodia.report import build
        tid, aids = self.store.create_task("council", "x", [{"provider": p, "simulated": False}
                                                             for p in ("agy", "ollama")])
        for a in aids:
            self.store.attempt_finish(a, "succeeded", output="ok")
        self.assertEqual(build(self.store, 1)["completadas_sin_revisar"], 1)
        self.store.set_meta(tid, "attempt.verdict", attempt_verdicts={aids[0]: {"value": "rechazada", "by": "claude"}})
        rep = build(self.store, 1)                                  # todas las juzgadas fallaron: rechazada
        self.assertEqual((rep["rechazadas"], rep["completadas_sin_revisar"], rep["veredictos_por"]["claude"]), (1, 0, 1))
        self.store.set_meta(tid, "attempt.verdict", attempt_verdicts={
            aids[0]: {"value": "rechazada", "by": "claude"}, aids[1]: {"value": "aceptada", "by": "humano"}})
        rep = build(self.store, 1)                                  # alguna sirvió: aceptada, fuente humana
        self.assertEqual((rep["aceptadas"], rep["rechazadas"], rep["veredictos_por"]["humano"]), (1, 0, 1))


class TestModels(Base):
    """D20: modelo explícito por regla y esfuerzo; agy-claude usa la cuota Claude/GPT de agy."""
    def test_agy_model_names(self):
        from synodia.adapters import agy_model, AntigravityClaude
        self.assertEqual(agy_model("gemini-4-hydrogen", "low"), "gemini-4-hydrogen-low")
        self.assertEqual(agy_model("opus", "max"), "claude-opus-5-5-high")          # Claude no tiene xhigh
        self.assertEqual(agy_model("gemini-4-neon", "max"), "gemini-4-neon-xhigh")
        self.assertEqual(agy_model("claude-sonnet-5-5-medium", "low"), "claude-sonnet-5-5-medium")
        with self.assertRaises(ValueError):
            AntigravityClaude().resolve_model("hydrogen", "low")

    def test_pick_model_precedence(self):
        from synodia.cli import pick_model
        from synodia.policy import load_config
        cfg = load_config(self.home)
        self.assertEqual(pick_model(cfg, ad.Claude(), "ask", None, None), ("sonnet", "regla"))
        self.assertEqual(pick_model(cfg, ad.Claude(), "ask", "opus", None), ("opus", "pedido"))
        self.assertEqual(pick_model(cfg, ad.Antigravity(), "ask", None, "medium"), ("gemini-4-hydrogen-medium", "regla"))
        self.assertEqual(pick_model(cfg, ad.Codex(), "ask", None, None), (None, "cliente"))

    def test_reserve_per_family(self):
        from synodia.router import reserve_state
        self.store.observe_quota("agy", "available", "agy usage", window="Gemini Models / Weekly Limit Remaining",
                                 unit="%", remaining=90, resets_at="2099-01-01T00:00:00Z")
        self.store.observe_quota("agy", "limited", "agy usage", window="Claude and GPT models / Weekly Limit Remaining",
                                 unit="%", remaining=3, resets_at="2099-01-01T00:00:00Z")
        self.assertEqual(reserve_state(self.store, {}, ad.Antigravity())[0], 90)
        self.assertEqual(reserve_state(self.store, {}, ad.AntigravityClaude())[0], 3)


class TestClaudeQuota(Base):
    """D21: stream-json de Claude → respuesta y cuota por ventana; sin utilización no se inventa nada."""
    def test_stream_json_rate_windows(self):
        lines = [
            {"type": "system", "subtype": "init"},
            {"type": "rate_limit_event", "rate_limit_info": {"status": "allowed", "unifiedWindows": {
                "five_hour": {"utilization": 0.25, "resetsAt": 4102444800},
                "seven_day": {"utilization": 0.4, "resetsAt": 4102444800}}}},
            {"type": "rate_limit_event", "rate_limit_info": {"status": "allowed", "resetsAt": 4102444800}},
            {"type": "result", "subtype": "success", "is_error": False, "result": "ok", "session_id": "s",
             "usage": {"input_tokens": 3, "output_tokens": 1}, "modelUsage": {"claude-sonnet-5-5": {}}}]
        res = ad.Claude().parse("\n".join(json.dumps(x) for x in lines), "", 0)
        self.assertTrue(res.ok)
        self.assertEqual(res.output, "ok")
        obs = {q["window"]: q["remaining"] for q in res.usage["quota_obs"]}
        self.assertEqual(obs, {"Claude / Five Hour Limit Remaining": 75.0, "Claude / Weekly Limit Remaining": 60.0})
        self.assertEqual(ad.claude_rate_windows([{"type": "rate_limit_event", "rate_limit_info": {"status": "allowed"}}]), [])

    def test_old_single_json_still_parses(self):
        res = ad.Claude().parse(json.dumps({"type": "result", "subtype": "success", "is_error": False,
                                            "result": "hola", "usage": {}}), "", 0)
        self.assertTrue(res.ok)
        self.assertEqual(res.usage["quota_obs"], [])


class TestCodexQuota(Base):
    """D22: account/rateLimits/read → ventanas; una lectura oficial reemplaza el dato manual anterior."""
    def test_windows_and_supersede(self):
        from synodia.router import codex_windows, reserve_state, CODEX_SOURCE
        resp = {"rateLimits": {"limitId": "codex", "primary": {"usedPercent": 0, "windowDurationMins": 300,
                "resetsAt": 4102444800}, "secondary": {"usedPercent": 100, "windowDurationMins": 10080,
                "resetsAt": 4102444800}}}
        rows = codex_windows(resp)
        self.assertEqual({r["window"]: r["remaining"] for r in rows},
                         {"Codex / Five Hour Limit Remaining": 100.0, "Codex / Weekly Limit Remaining": 0.0})
        self.store.observe_quota("codex", "limited", "observación manual del usuario",
                                 window="cuota del plan (dato del usuario)", unit="%", remaining=40)
        self.assertEqual(reserve_state(self.store, {}, "codex")[0], 40)
        for r in rows:
            self.store.observe_quota("codex", "available", CODEX_SOURCE, window=r["window"], unit="%",
                                     remaining=r["remaining"], resets_at=r["resets_at"])
        rem, win = reserve_state(self.store, {}, "codex")
        self.assertEqual((rem, win), (0.0, "Codex / Weekly Limit Remaining"))


class TestStages(Base):
    def test_compare_is_deterministic_and_review_prompt_anonymizes(self):
        from synodia.stages import compare, review_prompt
        task, att = self.run_fakes(["ok", "ok"])
        rep = compare(task, att)
        self.assertEqual(len(rep["respuestas"]), 2)
        self.assertEqual(len(rep["pares"]), 1)
        prompt = review_prompt("synthesize", task, att)
        self.assertIn("### Respuesta 1", prompt)
        self.assertNotIn("fake0", prompt)                           # sin marca del proveedor

    def test_explicit_audit_runs_after_solution_with_the_same_context(self):
        from contextlib import redirect_stderr, redirect_stdout
        from io import StringIO
        from support_env import override_env
        from synodia.cli import main
        from synodia.ficha import guardar
        from synodia.ui import ask_argv

        guardar(self.home, "casa", "## Decisiones\nLa baliza aprobada es Cobre.")
        argv = ask_argv({"prompt": "Propón el montaje.", "providers": ["fakesolver"],
                         "auditor": "fakeauditor", "project": "casa", "session": "banco"})
        out = StringIO()
        with override_env("SYNODIA_HOME", str(self.home)), redirect_stdout(out), redirect_stderr(StringIO()):
            self.assertEqual(main(argv[4:]), 0)
        result = json.loads(out.getvalue())
        self.assertEqual(result["audit"]["status"], "completed")
        audit, attempts = self.store.task(result["audit"]["task"])
        self.assertEqual(audit["parent_id"], result["task"]["id"])
        meta = json.loads(audit["meta"])
        self.assertEqual((meta["project"], meta["session"]), ("casa", "banco"))
        self.assertIn("La baliza aprobada es Cobre.", meta["prompt"])
        self.assertIn(result["attempts"][0]["output"], meta["prompt"])
        self.assertTrue(all(attempt["simulated"] for attempt in [*result["attempts"], *attempts]))

    def test_audit_failure_preserves_solution_and_solution_failure_skips_audit(self):
        from contextlib import redirect_stderr, redirect_stdout
        from io import StringIO
        from support_env import override_env
        from synodia.cli import main

        for solver, auditor, status in [("fake", "fake:fail", "failed"), ("fake:fail", "fake", "skipped")]:
            out = StringIO()
            with override_env("SYNODIA_HOME", str(self.home)), redirect_stdout(out), redirect_stderr(StringIO()):
                self.assertEqual(main(["ask", "prueba", "-p", solver, "--auditor", auditor, "--json"]), 3)
            result = json.loads(out.getvalue())
            self.assertEqual(result["audit"]["status"], status)
            self.assertEqual(result["task"]["status"], "completed" if status == "failed" else "failed")
            self.assertEqual(bool(result["audit_attempts"]), status == "failed")
            if status == "failed":
                audit, _ = self.store.task(result["audit"]["task"])
                self.assertEqual(audit["objective"], f"Auditoría de {result['task']['id']}")
                self.assertTrue(json.loads(audit["meta"])["automatic_audit"])

    def test_audit_validates_policy_and_estimates_before_running_either_model(self):
        from contextlib import redirect_stderr, redirect_stdout
        from io import StringIO
        from support_env import override_env
        from synodia.cli import main

        (self.home / "config.json").write_text(json.dumps({**DEFAULT_CONFIG, "allow_commercial": True}),
                                               encoding="utf-8")
        with override_env("SYNODIA_HOME", str(self.home)), redirect_stdout(StringIO()), redirect_stderr(StringIO()):
            self.assertEqual(main(["ask", "laboral", "-p", "fake", "--auditor", "codex", "--data", "work"]), 2)
            self.assertEqual(main(["ask", "simulada", "-p", "fake", "--auditor", "fakeauditor", "--estimar"]), 0)
        self.assertEqual(self.store.query("SELECT id FROM tasks"), [])


class TestMapAndReport(Base):
    def test_map_lists_purpose_symbols_and_methods(self):
        from synodia.structure import build_map
        repo = self.home / "r3"
        (repo / "pkg").mkdir(parents=True)
        (repo / "pkg" / "m.py").write_text('"""Módulo de prueba."""\nclass A:\n    def run(self):\n        pass\n'
                                           'def f():\n    pass\n', encoding="utf-8")
        (repo / "README.md").write_text("# Título\n## Uso\n", encoding="utf-8")
        for args in (["init", "-q"], ["add", "-A"], ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "b"]):
            subprocess.run(["git", "-C", str(repo), *args], check=True, stdin=subprocess.DEVNULL)
        text = build_map(repo)
        self.assertIn("m.py (6) — Módulo de prueba. · class A:2-4 [run], f:5-6", text)
        self.assertIn("README.md (2) — Título · Uso:2", text)

    def test_report_counts_only_human_verdicts_as_accepted_and_skips_simulated(self):
        from synodia.report import build
        task, _ = self.run_fakes(["ok"])
        rep = build(self.store, 1)
        self.assertEqual(rep["tareas_reales"], 0)                  # simulada: fuera del informe
        tid, aids = self.store.create_task("ask", "x", [{"provider": "agy", "simulated": False}])
        self.store.attempt_finish(aids[0], "succeeded", output="ok")
        rep = build(self.store, 1)
        self.assertEqual((rep["aceptadas"], rep["completadas_sin_revisar"]), (0, 1))
        self.store.set_meta(tid, "task.verdict", verdict="aceptada")
        self.assertEqual(build(self.store, 1)["aceptadas"], 1)

    def test_audit_cost_counts_without_treating_a_review_as_a_second_deliverable(self):
        from synodia.ficha_cli import elegibles
        from synodia.report import build

        task, aids = self.store.create_task("ask", "Solución", [{"provider": "codex"}],
                                            meta={"project": "synodia", "verdict": "aceptada"})
        self.store.claim(aids[0])
        self.store.attempt_finish(aids[0], "succeeded", output="solución", usage={"input_total": 70})
        _, aids = self.store.create_task("critique", "Auditoría", [{"provider": "agy"}],
                                         meta={"project": "synodia", "verdict": "aceptada", "automatic_audit": True},
                                         parent_id=task)
        self.store.claim(aids[0])
        self.store.attempt_finish(aids[0], "succeeded", output="revisión", usage={"input_total": 30})

        report = build(self.store, 1)
        self.assertEqual((report["tareas_reales"], report["aceptadas"], report["entrada_comercial_por_aceptada"]),
                         (1, 1, 100))
        self.assertEqual(report["auditorias_automaticas"],
                         {"total": 1, "por_estado": {"completed": 1}, "entrada_comercial": 30})
        self.assertEqual([row["id"] for row in elegibles(self.store, "synodia")], [task])


class TestUi(Base):
    def test_project_ficha_and_dry_context(self):
        import urllib.error
        import urllib.request
        from synodia import capas, ficha, ui

        original = "## Objetivo\nLa baliza de pruebas se llama Delta."
        ficha.guardar(self.home, "demo", original)
        for n in range(capas.PRESUPUESTOS["economico"]["literal"] + capas.PRESUPUESTOS["economico"]["cada"]):
            _, aids = self.store.create_task("ask", f"Turno {n}", [{"provider": "fake", "simulated": True}],
                                             meta={"project": "demo", "session": "chat"})
            self.store.attempt_finish(aids[0], "succeeded", output=f"Respuesta {n}")
        server, url = ui.make_server(0, self.home)
        base = url.split("/#", 1)[0]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

        def request(path, body=None):
            raw = None if body is None else json.dumps(body).encode()
            req = urllib.request.Request(base + path, raw, {"X-Synodia-Token": server.token, "Content-Type": "application/json"})
            try:
                with opener.open(req, timeout=5) as res:
                    return res.status, json.load(res)
            except urllib.error.HTTPError as error:
                with error:
                    return error.code, json.load(error)

        try:
            code, preview = request("/api/context", {"project": "demo", "session": "chat", "mode": "chat",
                                                     "budget": "economico", "prompt": "¿Cómo se llama la baliza?"})
            self.assertEqual(code, 200, preview)
            self.assertGreater(preview["capas"]["memoria"], 0)
            self.assertTrue(preview["plegado_estimado"])
            self.assertIsNone(capas.leer_resumen(self.store, "demo", "chat"))

            code, project = request("/api/project?project=demo")
            self.assertEqual(code, 200)
            new = "## Objetivo\nLa baliza ahora se llama Alfa."
            edit = {"project": "demo", "texto": new, "anterior": project["ficha"]}
            code, saved = request("/api/ficha", edit)
            self.assertEqual(code, 200, saved)
            self.assertIn("Alfa", ficha.leer(self.home, "demo"))
            self.assertEqual(request("/api/ficha", edit)[0], 409)
            invalid = {**edit, "texto": "Texto debajo de un encabezado omitido.", "anterior": ficha.leer(self.home, "demo")}
            self.assertEqual(request("/api/ficha", invalid)[0], 400)
            self.assertIn("Alfa", ficha.leer(self.home, "demo"))
            code, version = request(f"/api/ficha?project=demo&version={saved['version']}")
            self.assertEqual(code, 200)
            self.assertIn("Delta", version["texto"])
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)


    def test_ui_rejects_foreign_host_missing_token_and_bad_input(self):
        import threading
        import urllib.request
        import urllib.error
        from http.server import ThreadingHTTPServer
        from synodia import ui
        srv = ThreadingHTTPServer(("127.0.0.1", 0), ui.Handler)
        port = srv.server_address[1]
        srv.home, srv.token, srv.children = self.home, "Zq9x-T0K-unico", []
        srv.allowed_hosts = {f"127.0.0.1:{port}"}
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        def call(path, host=None, token=None, body=None):
            h = {"Content-Type": "application/json"}
            if host: h["Host"] = host
            if token: h["X-Synodia-Token"] = token
            req = urllib.request.Request(f"http://127.0.0.1:{port}{path}", data=body, headers=h)
            try:
                with opener.open(req, timeout=10) as r:
                    return r.status, r.read()
            except urllib.error.HTTPError as e:
                return e.code, e.read()
        try:
            code, page = call("/")
            self.assertEqual(code, 200)
            self.assertFalse(b"Zq9x-T0K-unico" in page)                     # el token nunca se sirve por HTTP
            self.assertEqual(call("/api/state")[0], 403)                      # lectura también exige token
            self.assertEqual(call("/api/state", host="evil.example", token="Zq9x-T0K-unico")[0], 421)  # rebinding DNS
            self.assertEqual(call("/api/ask", body=b"{}")[0], 403)             # sin token
            self.assertEqual(call("/api/ask", token="Zq9x-T0K-unico", body=b'{"prompt":"x","providers":["a b"]}')[0], 400)
            self.assertEqual(call("/api/ask", token="Zq9x-T0K-unico", body=b'{"prompt":"x","providers":"agy"}')[0], 400)
            self.assertEqual(call("/api/ask", token="Zq9x-T0K-unico", body=b'[]')[0], 400)
            self.assertEqual(call("/api/events?since=abc", token="Zq9x-T0K-unico")[0], 400)
            self.assertEqual(call("/api/state", token="Zq9x-T0K-unico")[0], 200)
            code, icon = call("/favicon.svg")                                  # logo: estático, sin token
            self.assertEqual(code, 200)
            self.assertTrue(icon.startswith(b"<svg") and b"Zq9x" not in icon)
        finally:
            srv.shutdown(); srv.server_close()

    def test_state_marks_session_tasks_and_listing_keeps_brief_history(self):
        from synodia.sessions import listing
        from synodia.ui import state
        for i in range(4):
            self.store.create_task("ask", f"turno {i}", [{"provider": "ollama", "simulated": True}],
                                   meta={"project": "casa", "session": "s1"})
            time.sleep(0.01)
        self.store.create_task("ask", "suelta", [{"provider": "ollama", "simulated": True}])
        rows = listing(self.store)
        self.assertEqual((rows[0]["project"], rows[0]["n"], rows[0]["title"]), ("casa", 4, "turno 0"))
        self.assertEqual([r["objective"] for r in rows[0]["recent"]], ["turno 3", "turno 2", "turno 1"])  # breve
        by = {t["objective"]: t for t in state(self.store, load_config(self.home))["tasks"]}
        self.assertEqual((by["turno 1"]["project"], by["turno 1"]["session"]), ("casa", "s1"))
        self.assertIsNone(by["suelta"]["session"])                    # la vista la agrupa como «sin sesión»

    def test_page_is_the_approved_console_and_self_contained(self):
        import re
        from synodia.ui import CLASSIC as PAGE      # D43: la «Consola» sigue en /clasica
        page = PAGE.read_text(encoding="utf-8")
        for pane in ('id="p-proj"', 'id="p-chat"', 'id="p-net"', 'id="p-quota"', 'id="status"'):   # D24: dirección A
            self.assertIn(pane, page)
        self.assertIsNone(re.search(r"https?://|@import|url\(|<script[^>]+src=(?!\"/(?:review|md|palette|messages)\.js\")|<link(?! rel=\"icon\" href=\"/favicon.svg\")", page))
        self.assertNotIn(".innerHTML =", page)                     # los datos entran como texto, nunca como HTML
        self.assertIn('<details id="c-pick">', page)               # selector de modelos plegado en una línea

    def test_page_animates_only_while_something_is_alive(self):
        from synodia.ui import CLASSIC as PAGE      # D43: la «Consola» sigue en /clasica
        page = PAGE.read_text(encoding="utf-8")
        self.assertEqual(page.count("requestAnimationFrame("), 1)    # un único punto que pide cuadros...
        self.assertIn("if (animating && !document.hidden && !anim) anim = requestAnimationFrame", page)  # ...y vigilado
        self.assertEqual(page.count("setInterval("), 1)              # el reloj de «pensando…» se apaga en reposo
        self.assertIn("if (!live.length && tick) { clearInterval(tick)", page)
        self.assertNotIn("@keyframes", page)                        # sin animaciones CSS permanentes

    def test_page_guards_found_in_independent_review(self):
        from synodia.ui import CLASSIC as PAGE      # D43: la «Consola» sigue en /clasica
        page = PAGE.read_text(encoding="utf-8")
        self.assertIn("if (polling) { pollAgain = true; return; }", page)     # una sola cadena de sondeo
        self.assertIn("if (document.hidden && !(notifyOn && busy())) return;", page)  # oculta: sin sondeo salvo aviso en curso (V5c)
        self.assertIn("if (my !== refreshSeq || c1 !== 200) return;", page)   # respuesta vieja no pisa estado
        self.assertIn('sessionStorage.removeItem("orqToken")', page)          # token de otra ejecución
        self.assertIn("function keepFocus(", page)                             # el teclado no pierde el foco

    def test_page_script_parses(self):
        import re
        import shutil
        from synodia.ui import CLASSIC as PAGE      # D43: la «Consola» sigue en /clasica
        node = shutil.which("node")
        if not node:
            self.skipTest("node no está instalado: la sintaxis se verifica en el navegador")
        script = re.search(r"<script>(.*?)</script>", PAGE.read_text(encoding="utf-8"), re.S).group(1)
        f = self.home / "page.js"
        f.write_text(script, encoding="utf-8")
        r = subprocess.run([node, "--check", str(f)], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_ask_argv_is_validated_and_never_uses_a_shell(self):
        from synodia.ui import ask_argv
        argv = ask_argv({"prompt": "hola; rm -rf /", "providers": ["ollama"], "data": "public", "effort": "low"})
        self.assertEqual(argv[-2:], ["--", "hola; rm -rf /"])               # un solo argumento, sin shell
        self.assertEqual(ask_argv({"prompt": "--use-reserve", "providers": ["ollama"]})[-2:], ["--", "--use-reserve"])
        blank = {"prompt": "hola", "providers": ["ollama"], "auditor": "", "auditor_model": ""}
        self.assertNotIn("--auditor", ask_argv(blank))
        self.assertNotIn("--auditor-model", ask_argv({**blank, "auditor": "agy"}))
        with self.assertRaises(ValueError):
            ask_argv({**blank, "auditor": False})
        for bad in ({"prompt": "", "providers": ["ollama"]}, {"prompt": "x", "providers": []},
                    {"prompt": "x", "providers": ["ollama"], "data": "secreto"}):
            with self.assertRaises(ValueError):
                ask_argv(bad)


class TestGuards(Base):
    def test_child_env_strips_session_secrets_and_marks_depth(self):
        from synodia.guard import child_env
        env = child_env({"CLAUDE_CODE_MESSAGING_TOKEN": "s", "CLAUDECODE": "1", "ANTHROPIC_BASE_URL": "u",
                         "SYNODIA_HOME": "h", "PATH": "p"}, "T-1", "A-1")
        self.assertEqual(env["PATH"], "p")
        self.assertFalse(any(k.startswith(("CLAUDE", "ANTHROPIC")) for k in env))
        self.assertEqual((env["SYNODIA_DEPTH"], env["SYNODIA_TASK"]), ("1", "T-1"))

    def test_agent_inside_an_attempt_cannot_launch_orq(self):
        task, att = self.run_fakes(["nest"])
        self.assertEqual(att[0]["status"], "succeeded")
        self.assertIn("rc=2", att[0]["output"])                    # PolicyError -> código 2
        self.assertIn("anidamiento", att[0]["output"])

    def test_nesting_detected_by_ancestor_even_without_env(self):
        from synodia.guard import check_nesting
        from synodia.policy import PolicyError
        tid, aids = self.store.create_task("ask", "x", [{"provider": "agy", "simulated": False}])
        self.store.claim(aids[0]); self.store.attempt_running(aids[0], 4242)
        with self.assertRaises(PolicyError):
            check_nesting(self.store, chain=[(999, "python.exe"), (4242, "agy.exe")])
        check_nesting(self.store, chain=[(999, "python.exe")])        # sin intento antecesor: pasa

    def test_self_call_requires_explicit_flag(self):
        from synodia.guard import running_inside, check_self_call
        from synodia.policy import PolicyError
        inside = running_inside(environ={"CLAUDECODE": "1"}, chain=[(1, "codex.exe")])
        self.assertEqual(inside, {"claude", "codex"})
        self.assertEqual(running_inside(environ={}, chain=[(1, "claude.exe")]), set())  # app de escritorio
        with self.assertRaises(PolicyError):
            check_self_call(ad.Claude(), False, inside)
        with self.assertRaises(PolicyError):                        # sin terminal: ni con la bandera
            check_self_call(ad.Claude(), True, inside, interactive=False)
        with self.assertRaises(PolicyError):                        # terminal sin confirmación escrita
            check_self_call(ad.Claude(), True, inside, interactive=True, ask=lambda _: "no")
        check_self_call(ad.Claude(), True, inside, interactive=True, ask=lambda _: "si")
        check_self_call(ad.Antigravity(), False, inside)

    def test_manipulated_depth_is_treated_as_nested(self):
        from synodia.guard import check_nesting, child_env
        from synodia.policy import PolicyError
        for raw in ("-10", "x", "2"):
            os.environ["SYNODIA_DEPTH"] = raw
            try:
                with self.assertRaises(PolicyError):
                    check_nesting(self.store, chain=[])
                self.assertGreaterEqual(int(child_env({}, "T", "A")["SYNODIA_DEPTH"]), 1)
            finally:
                del os.environ["SYNODIA_DEPTH"]

    def test_child_env_strips_other_clients_and_secret_like_names(self):
        from synodia.guard import child_env
        env = child_env({"CODEX_THREAD_ID": "t", "CODEX_HOME": "h", "GH_TOKEN": "g", "MY_SERVICE_SECRET": "x",
                         "AWS_PROFILE": "p", "SystemRoot": "C:/Windows"}, "T", "A")
        self.assertEqual({k for k in env if not k.startswith("SYNODIA_")}, {"CODEX_HOME", "SystemRoot"})

    @unittest.skipUnless(os.name == "nt", "Job Objects solo en Windows")
    def test_orphaned_orq_launch_is_caught_by_the_attempt_job(self):
        task, att = self.run_fakes(["nest-orphan"], timeout=60)
        self.assertIn("anidamiento", att[0]["output"])           # el padre murió: lo detecta el Job Object

    def test_burst_brake_and_daily_budget(self):
        from synodia.guard import check_spend
        from synodia.policy import PolicyError
        cfg = {"burst_window_s": 600, "burst_max_commercial": 2, "daily_input_budget": {"agy": 1000}}
        for _ in range(2):
            tid, aids = self.store.create_task("ask", "x", [{"provider": "agy", "simulated": False}])
            self.store.claim(aids[0]); self.store.attempt_running(aids[0], 1)
            self.store.attempt_finish(aids[0], "succeeded", output="ok", usage={"input_total": 600})
        with self.assertRaises(PolicyError):                        # ráfaga
            check_spend(self.store, cfg, ad.Antigravity())
        cfg["burst_max_commercial"] = 99
        with self.assertRaises(PolicyError):                        # presupuesto: 1.200 >= 1.000
            check_spend(self.store, cfg, ad.Antigravity())
        check_spend(self.store, cfg, ad.registry({"local_models": LOCAL_MODELS})["ollama"])        # local: sin freno


class TestMemory(Base):
    def seed(self):
        st = self.store
        st.add_note("objective", "Ser más eficiente que A y B contando tokens")
        st.add_note("rule", "Preserve protected folders", project="global")
        st.add_note("rule", "Regla de otro proyecto", project="otro")
        st.add_note("next", "Medir edición pequeña con Qwen")
        st.add_note("decision", "Reanudar agy descartado por coste de caché")
        st.add_note("evidence", "Qwen corrigió normalizar_espacios con 342 tokens locales")
        st.add_note("evidence", "Claude turno nuevo 5,4K de entrada")

    def test_brief_always_has_objective_rules_and_filters_by_task(self):
        from synodia.memory import brief
        self.seed()
        b = brief(self.store, "synodia", "¿cuánto costó la corrección con Qwen?")
        self.assertIn("Ser más eficiente", b["text"]); self.assertIn("Preserve protected folders", b["text"])  # global
        self.assertNotIn("otro proyecto", b["text"])
        self.assertIn("normalizar_espacios", b["text"])
        self.assertNotIn("Claude turno nuevo", b["text"])                 # evidencia ajena a la tarea
        self.assertTrue(b["omitted"])                                      # omisiones explícitas por id
        self.assertIn("No incluidas", b["text"])

    def test_brief_respects_budget_but_keeps_objective_and_rules(self):
        from synodia.memory import brief
        self.seed()
        for i in range(40):
            self.store.add_note("next", f"Acción pendiente número {i} con bastante texto para ocupar espacio")
        b = brief(self.store, "synodia", None, budget=700)
        self.assertLessEqual(b["chars"], 700 + 400)                         # objetivo/reglas pueden exceder
        self.assertIn("Ser más eficiente", b["text"])
        self.assertGreater(len(b["omitted"]), 30)

    def test_agent_proposals_stay_pending_until_accepted(self):
        from synodia.memory import record_proposals, brief, proposals_from
        out = "Respuesta.\nMEMORIA(next): Probar Strata IQ4 en el puerto 48182\nMEMORIA(foo): ignorada\n"
        self.assertEqual(proposals_from(out), [("next", "Probar Strata IQ4 en el puerto 48182")])
        att = [{"status": "succeeded", "simulated": 0, "output": out, "task_id": "T-1", "id": "A-1"},
               {"status": "failed", "simulated": 0, "output": out, "task_id": "T-1", "id": "A-2"}]
        ids = record_proposals(self.store, att)
        self.assertEqual(len(ids), 1)
        self.assertEqual(record_proposals(self.store, att), [])            # sin duplicados
        self.assertNotIn("Strata", brief(self.store)["text"])               # propuesta: no entra
        from synodia.handoff import render
        self.assertNotIn("Strata IQ4", render(self.store, Path(".")))
        with self.store.tx() as c:
            c.execute("UPDATE notes SET state='active' WHERE id=?", (ids[0],))
        self.assertIn("Strata", brief(self.store)["text"])

    def test_rev05_rules_whole_short_codes_and_kinds_in_omissions(self):
        from synodia.memory import brief, terms
        regla = "No hacer X. " * 40                                          # > 240 caracteres
        self.store.add_note("rule", regla.strip())
        self.store.add_note("decision", "D15 fija la memoria por paquetes")
        self.store.add_note("decision", "Otra cosa sin relación")
        self.store.add_note("next", "pendiente", project="synodia", state="proposed")
        self.assertIn("d15", terms("¿Qué dice D15?")); self.assertIn("agy", terms("usar agy"))
        b = brief(self.store, "synodia", "¿Qué dice D15?")
        self.assertIn(regla.strip(), b["text"])                               # regla íntegra
        self.assertIn("D15 fija", b["text"])
        self.assertRegex(b["text"], r"decision \d+")                          # omisión con tipo
        self.assertIn("Propuestas de agentes sin aceptar: 1", b["text"])

    def test_old_database_is_migrated(self):
        import sqlite3
        db = self.home / "vieja.db"
        c = sqlite3.connect(db)
        c.execute("CREATE TABLE notes (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, text TEXT NOT NULL,"
                  " ref TEXT, created_at REAL NOT NULL, closed_at REAL)")
        c.execute("INSERT INTO notes(kind,text,created_at) VALUES('next','antigua',0)"); c.commit(); c.close()
        st = Store(db)
        self.assertEqual(st.query("SELECT project, state FROM notes")[0]["state"], "active")


class TestHealthAndReport(Base):
    def test_report_counts_claude_as_commercial_and_quality_by_mode(self):
        from synodia.report import build
        tid, aids = self.store.create_task("council", "x", [{"provider": "claude", "simulated": False},
                                                            {"provider": "ollama", "simulated": False}])
        for aid, n in zip(aids, (5000, 300)):
            self.store.claim(aid); self.store.attempt_running(aid, 1)
            self.store.attempt_finish(aid, "succeeded", output="ok", usage={"input_total": n})
        self.store.set_meta(tid, "task.verdict", verdict="aceptada")
        rep = build(self.store, 7)
        self.assertEqual(rep["entrada_comercial_total"], 5000)          # claude sí; ollama no
        self.assertEqual(rep["por_modo"]["council"]["aceptadas"], 1)
        self.assertEqual(rep["por_modo"]["council"]["entrada_comercial"], 5000)

    def test_check_flags_orphans_relevables_and_dismiss(self):
        from synodia.health import checks
        from synodia.policy import DEFAULT_CONFIG
        tid, aids = self.store.create_task("ask", "x", [{"provider": "agy", "simulated": False}])
        self.store.claim(aids[0]); self.store.attempt_running(aids[0], 4)
        self.store.attempt_finish(aids[0], "rate_limited", error_class="rate_limited")
        rows = {w: d for s, w, d in checks(self.store, DEFAULT_CONFIG) if w == "relevo"}
        self.assertIn("1 tarea", rows["relevo"])
        self.store.set_meta(tid, "task.dismissed", dismissed="resuelto")
        rows = {w: d for s, w, d in checks(self.store, DEFAULT_CONFIG) if w == "relevo"}
        self.assertIn("0 tarea", rows["relevo"])
        tid2, aids2 = self.store.create_task("ask", "y", [{"provider": "agy", "simulated": False}])
        self.store.claim(aids2[0]); self.store.attempt_running(aids2[0], 999999)   # PID inexistente
        st = [(s, d) for s, w, d in checks(self.store, DEFAULT_CONFIG) if "reconcile" in d]
        self.assertTrue(st)
        self.assertEqual(checks(self.store, DEFAULT_CONFIG)[0][0], "ok")      # integridad


class TestLocalAndFree(Base):
    def test_local_profiles_and_ollama_discovery(self):
        from unittest.mock import patch
        from synodia.local_models import discover_ollama, profiles
        self.assertEqual(profiles(DEFAULT_CONFIG), [])
        self.assertEqual(profiles({"local_models": LOCAL_MODELS})[1]["url"],
                         "http://127.0.0.1:12345/v1/chat/completions")
        for bad_url in ("https://example.test", "http://guest@localhost:11434", "http://localhost:8080"):
            with self.assertRaises(PolicyError):
                profiles({"local_models": [{**LOCAL_MODELS[0], "url": bad_url}]})
        with patch("synodia.local_models.urllib.request.build_opener") as opener:
            response = opener.return_value.open.return_value.__enter__.return_value
            response.read.return_value = b'{"models":[{"name":"example:latest"},{"model":"excluded:latest"}]}'
            with patch("synodia.local_models.owner_restrictions", return_value={"excluded:latest"}):
                self.assertEqual(discover_ollama(), ["example:latest"])
                opener.return_value.open.assert_called_once_with("http://127.0.0.1:11434/api/tags", timeout=3)

    def test_ensure_up_skips_non_strata_and_running_servers(self):
        from synodia.localserve import ensure_up
        reg = ad.registry({"local_models": LOCAL_MODELS})
        self.assertIsNone(ensure_up(reg["ollama"], {}, up=lambda x: False))     # Ollama carga solo
        self.assertIsNone(ensure_up(reg["qwen-iq4"], {}, up=lambda x: True))    # ya levantado: no se toca

    def test_ensure_up_reports_missing_launcher(self):
        from synodia.localserve import ensure_up
        from synodia.policy import PolicyError
        with self.assertRaises(PolicyError):
            ensure_up(ad.registry({"local_models": LOCAL_MODELS})["qwen-iq4"], {"strata_launcher": str(self.home / "no.py")}, up=lambda x: False)


class TestVerdictSources(unittest.TestCase):
    """D17: veredicto de Claude con nota obligatoria; el humano prevalece; el informe mide la coincidencia."""
    def test_claude_then_human(self):
        from synodia.report import build
        with tempfile.TemporaryDirectory() as d:
            env = {**os.environ, "SYNODIA_HOME": d, "PYTHONPATH": str(ROOT)}
            run = lambda *a: subprocess.run([sys.executable, "-B", "-m", "synodia", *a], cwd=ROOT, env=env,
                                            capture_output=True, text=True, encoding="utf-8", stdin=subprocess.DEVNULL)
            run("ask", "hola", "-p", "fake", "--data", "synthetic")
            st = Store(Path(d) / "synodia.db")
            tid = st.query("SELECT id FROM tasks")[0]["id"]
            self.assertNotEqual(run("verdict", tid, "aceptada", "--por", "claude").returncode, 0)   # sin nota
            self.assertEqual(run("verdict", tid, "aceptada", "--por", "claude", "--note", "ok").returncode, 0)
            self.assertEqual(run("verdict", tid, "rechazada").returncode, 0)
            self.assertEqual(run("verdict", tid, "aceptada", "--por", "claude", "--note", "x").returncode, 0)
            meta = json.loads(st.task(tid)[0]["meta"])
            self.assertEqual((meta["verdict"], meta["verdict_by"]), ("rechazada", "humano"))
            with st.tx() as c:
                c.execute("UPDATE attempts SET simulated=0")
            rep = build(st, 1)
            self.assertEqual(rep["calibracion"], {"ambos": 1, "coinciden": 0})


class TestFindExe(unittest.TestCase):
    """Claude instalado fuera del PATH heredado (app abierta antes de instalarlo) se encuentra igual."""
    def test_known_location_when_path_is_stale(self):
        import synodia.adapters as A
        with tempfile.TemporaryDirectory() as d:
            exe = os.path.join(d, "claude.exe"); open(exe, "w").close()
            old_which, old_known = A.shutil.which, dict(A.KNOWN_EXE)
            A.shutil.which = lambda n: None; A.KNOWN_EXE["claude"] = [exe]
            try:
                self.assertEqual(A.find_exe("claude"), exe)
                A.KNOWN_EXE["claude"] = [os.path.join(d, "no.exe")]
                self.assertIsNone(A.find_exe("claude"))
            finally:
                A.shutil.which = old_which; A.KNOWN_EXE.clear(); A.KNOWN_EXE.update(old_known)


class TestSpanishSymbols(unittest.TestCase):
    """[32] Preguntas en español sin identificadores llegan a los símbolos reales de este repo, sin modelo."""
    def test_questions_reach_real_symbols(self):
        from synodia.context import symbol_terms
        cases = {"¿Dónde se bloquea el anidamiento de agentes?": "check_nesting",
                 "¿Qué arma el paquete de memoria para un agente?": "brief",
                 "¿Cómo se levanta Strata bajo demanda?": "ensure_up",
                 "¿Cómo se relevan los intentos fallidos por cuota?": "cmd_reassign"}
        for q, want in cases.items():
            names = [n for n, _ in symbol_terms(q, ROOT)]
            self.assertEqual(names[0], want, (q, names))

    def test_unrelated_question_stays_below_threshold(self):
        from synodia.context import symbol_terms
        from synodia.context import pick_symbols
        self.assertEqual(pick_symbols(symbol_terms("¿Qué tiempo hace hoy en Santiago?", ROOT)), [])
        self.assertEqual(pick_symbols(symbol_terms("¿Dónde se bloquea el anidamiento de agentes?", ROOT))[0],
                         "check_nesting")
        self.assertEqual(pick_symbols([("a", 2), ("b", 2)]), [])                # empate débil: al mapa

    def test_context_auto_prints_symbol_scores_to_stderr(self):
        import contextlib
        import io
        from unittest import mock
        from synodia.cli import main

        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / "home"
            repo = Path(tmp) / "repo"
            repo.mkdir()
            (repo / "mod.py").write_text(
                'def reserva_cuota():\n    """Reserva."""\n    return 1\n\n\n'
                'def evento_uso():\n    """Evento."""\n    return 2\n',
                encoding="utf-8",
            )
            for args in (["init", "-q"], ["add", "-A"], ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "b"]):
                subprocess.run(["git", "-C", str(repo), *args], check=True, stdin=subprocess.DEVNULL)
            out, err = io.StringIO(), io.StringIO()
            with override_env("SYNODIA_HOME", str(home)), \
                    contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                rc = main(["context", "auto", "--question", "¿Cuándo reserva cuota y guarda evento?", "--repo", str(repo)])
            self.assertEqual(rc, 0, err.getvalue())
            self.assertIn("símbolos elegidos por la pregunta (sin modelo): reserva_cuota=5, evento_uso=3",
                          err.getvalue())
            self.assertIn("términos ['reserva_cuota', 'evento_uso']", out.getvalue())


class TestProviderParserFixtures(unittest.TestCase):
    def test_codex_usage_from_event_fixture(self):
        r = ad.Codex().parse((FIXTURES / "codex-events.jsonl").read_text(encoding="utf-8"), "", 0)
        self.assertTrue(r.ok)
        self.assertEqual(r.output, "OK")
        self.assertEqual((r.usage["input_total"], r.usage["input_cached"], r.usage["input_uncached"]),
                         (12465, 9728, 2737))

    def test_agy_usage_from_response_fixture(self):
        r = ad.Antigravity().parse((FIXTURES / "gemini-success.json").read_text(encoding="utf-8"), "", 0)
        self.assertTrue(r.ok)
        self.assertEqual(r.output, "OK")
        self.assertEqual(r.usage["input_total"], 9460)
        self.assertEqual(r.usage["input_uncached"], 9460)   # calibrado con gen_metadata: input excluye caché

    def test_agy_cached_input_is_added_not_contained(self):
        r = ad.Antigravity().parse((FIXTURES / "gemini-denied.json").read_text(encoding="utf-8"), "", 0)
        self.assertEqual((r.usage["input_uncached"], r.usage["input_cached"], r.usage["input_total"]),
                         (22293, 12100, 34393))
        self.assertFalse(r.ok)                               # sin respuesta: herramienta denegada

    def test_claude_not_logged_in_is_auth_failure(self):
        r = ad.Claude().parse((FIXTURES / "claude-signed-out.json").read_text(encoding="utf-8"), "", 1)
        self.assertFalse(r.ok)                       # subtype "success" con is_error true: no es éxito
        self.assertEqual(r.error_class, "auth")

    def test_claude_usage_mapping_on_documented_shape(self):   # forma del JSON real, valores sintéticos
        out = json.dumps({"type": "result", "subtype": "success", "is_error": False, "result": "OK",
                          "session_id": "s1", "total_cost_usd": 0.01,
                          "usage": {"input_tokens": 10, "cache_read_input_tokens": 900,
                                    "cache_creation_input_tokens": 90, "output_tokens": 5,
                                    "output_tokens_details": {"thinking_tokens": 2}}})
        r = ad.Claude().parse(out, "", 0)
        self.assertTrue(r.ok)
        self.assertEqual((r.usage["input_total"], r.usage["input_cached"], r.usage["input_uncached"],
                          r.usage["reasoning"], r.native_id), (1000, 900, 100, 2, "s1"))

    def test_claude_spec_has_no_tools_no_mcp_and_no_api_key(self):
        if not ad.shutil.which("claude"):
            self.skipTest("claude no está en PATH")
        os.environ["ANTHROPIC_API_KEY"] = "x"
        try:
            sp = ad.Claude().spec("hola", None, effort="low")
        finally:
            del os.environ["ANTHROPIC_API_KEY"]
        self.assertIn("--tools", sp.argv)
        self.assertEqual(sp.argv[sp.argv.index("--tools") + 1], "")
        self.assertIn("--strict-mcp-config", sp.argv)
        self.assertNotIn("ANTHROPIC_API_KEY", sp.env)
        self.assertEqual(sp.stdin, "hola")

    def test_agy_success_with_empty_response_is_a_failure(self):
        out = ('{"conversation_id":"c","status":"SUCCESS","response":"","usage":{"input_tokens":13884},'
               '"denied_actions":[{"action":"read_file"}]}')
        r = ad.Antigravity().parse(out, "", 0)
        self.assertFalse(r.ok)
        self.assertEqual(r.error_class, "denied_tool")
        self.assertEqual(r.usage["input_total"], 13884)   # el consumo se registra aunque falle

    def test_codex_failure_with_429_is_rate_limited(self):
        out = '{"type":"turn.failed","error":{"message":"You have hit your usage limit (429)"}}'
        r = ad.Codex().parse(out, "", 1)
        self.assertFalse(r.ok)
        self.assertEqual(r.error_class, "rate_limited")

    def test_httpcall_refuses_non_loopback(self):
        p = subprocess.run([sys.executable, "-B", "-m", "synodia.httpcall"], cwd=ROOT, capture_output=True, text=True,
                           input=json.dumps({"url": "http://example.com/x", "style": "ollama", "model": "m",
                                             "prompt": "p"}))
        self.assertEqual(p.returncode, 2)
        self.assertIn("policy", p.stdout)


class TestIndependenceAndHandoff(Base):
    def test_product_source_never_references_claw(self):
        import re
        invocation = re.compile(r"clawo|claw[-_]orchestrator|open(?:claw)|18796", re.I)
        for f in (ROOT / "synodia").glob("*.py"):
            self.assertIsNone(invocation.search(f.read_text(encoding="utf-8")), f.name)

    def test_cli_runs_without_claw_on_path(self):
        env = {k: v for k, v in os.environ.items()}
        env["PATH"] = os.pathsep.join(p for p in env.get("PATH", "").split(os.pathsep) if "npm" not in p.lower())
        env["SYNODIA_HOME"] = str(self.home / "cli")
        p = subprocess.run([sys.executable, "-B", "-m", "synodia", "ask", "hola", "-p", "fake"], cwd=ROOT, env=env,
                           capture_output=True, text=True, encoding="utf-8")
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertIn("eco:hola", p.stdout)

    def test_handoff_excludes_simulated_usage_and_lists_notes(self):
        self.run_fakes(["ok"])
        self.store.add_note("next", "Probar relevo con Codex")
        self.assertEqual(usage_by_provider(self.store), {})
        text = render(self.store, ROOT)
        self.assertIn("Probar relevo con Codex", text)


if __name__ == "__main__":
    unittest.main()
