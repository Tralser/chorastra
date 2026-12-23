"""Providers without a session or a plan are skipped by themselves and come back by themselves."""
import json
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from chorastra import access, adapters as ad, orchestrator, provider_setup, router, ui_state
from chorastra.cli_common import pre_send_checks
from chorastra.policy import PolicyError, load_config
from chorastra.quota_refresh import LectorCuotas
from chorastra.store import Store


def paid(name):
    return SimpleNamespace(name=name, account_key=name, family=None, commercial=True, simulated=False, vision=False,
                           cloud_free=False, available=lambda: True)


class TestAccess(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.home = Path(self.tmp.name)
        self.store = Store(self.home / "chorastra.db")
        self.cfg = {**load_config(self.home), "allow_commercial": True, "auto_commercial": True, "language": "en"}
        self.answers = {"codex": "signed_out", "claude": "ready", "agy": "ready"}
        self.asked = []
        for target in ("_states", "_without_windows"):
            cache = patch.dict(getattr(access, target), clear=True)
            cache.start()
            self.addCleanup(cache.stop)
        probe = patch.object(access, "_probe", side_effect=lambda n: self.asked.append(n) or self.answers[n])
        probe.start()
        self.addCleanup(probe.stop)

    def attempt(self, name, status, error_class=None, ago=0):
        _, (aid,) = self.store.create_task("ask", "q", [{"provider": name, "model": None, "simulated": False}], meta={})
        self.store.attempt_finish(aid, status, error_class=error_class)
        with self.store.tx() as c:
            c.execute("UPDATE attempts SET ended_at=? WHERE id=?", (time.time() - ago, aid))

    def test_signing_in_brings_the_provider_back(self):
        codex = paid("codex")
        self.assertEqual(access.blocked(self.store, codex), "signed_out")
        self.assertEqual(access.blocked(self.store, codex), "signed_out")
        self.assertEqual(self.asked, ["codex"])                      # asked once, not on every message
        self.answers["codex"] = "ready"
        access._states["codex"] = ("signed_out", time.time() - 6)
        self.assertIsNone(access.blocked(self.store, codex))

    def test_an_unclear_answer_never_blocks(self):
        self.answers["codex"] = "unknown"
        self.assertIsNone(access.blocked(self.store, paid("codex")))

    def test_a_plan_refusal_lasts_an_hour_or_until_an_answer(self):
        claude = paid("claude")
        self.attempt("claude", "failed", "no_plan", ago=access.NO_PLAN_S + 60)
        self.assertIsNone(access.blocked(self.store, claude))
        self.attempt("claude", "failed", "no_plan", ago=30)
        self.assertEqual(access.blocked(self.store, claude), "no_plan")
        self.attempt("claude", "succeeded")
        self.assertIsNone(access.blocked(self.store, claude))

    def test_a_codex_account_without_limits_has_no_plan(self):
        self.answers["codex"] = "ready"
        with patch.object(router, "read_codex_limits", return_value={"rateLimits": {"primary": None}}):
            with self.assertRaises(router.ObservationError):
                router.refresh_codex(self.store)
        self.assertEqual(access.blocked(self.store, paid("codex")), "no_plan")
        window = {"usedPercent": 10, "windowDurationMins": 300, "resetsAt": time.time() + 900}
        with patch.object(router, "read_codex_limits", return_value={"rateLimits": {"primary": window}}):
            router.refresh_codex(self.store)
        self.assertIsNone(access.blocked(self.store, paid("codex")))

    def test_auto_and_the_orchestrator_chain_skip_it(self):
        registry = {n: paid(n) for n in ("codex", "agy")}
        with patch.object(router, "admit"), patch.object(orchestrator, "admit"):
            chosen, reasons = router.route(self.store, self.cfg, registry, "personal")
            state, _ = orchestrator.estado_de(self.store, self.cfg, registry, ["codex", "agy"], "personal")
        self.assertEqual([x.name for x in chosen], ["agy"])
        self.assertIn("codex: signed out", "\n".join(reasons))
        usable, skipped = orchestrator.orchestration.disponibles(["codex", "agy"], state, time.time(), cfg=self.cfg)
        self.assertEqual((usable, skipped), (["agy"], [("codex", "signed out")]))
        said = []
        self.assertEqual(orchestrator._con_acceso(self.store, self.cfg, registry, ["codex", "agy"], said.append), ["agy"])
        self.assertEqual(len(said), 1)
        with self.assertRaises(PolicyError):
            orchestrator._con_acceso(self.store, self.cfg, registry, ["codex"], said.append)

    def test_choosing_it_by_hand_explains_how_to_sign_in(self):
        with self.assertRaisesRegex(PolicyError, "codex login"):
            pre_send_checks(self.store, self.cfg, paid("codex"), False, allow_self=True)

    def test_an_old_quota_is_not_shown_and_not_read(self):
        self.store.observe_quota("codex", "available", "test", window="Codex / Weekly Limit Remaining", unit="%", remaining=29)
        with patch.object(ad.Codex, "available", return_value=True):
            access.blocked(self.store, ad.registry(self.cfg)["codex"])
            row = next(p for p in ui_state.state(self.store, self.cfg)["providers"] if p["name"] == "codex")
        self.assertEqual((row["access"], row["windows"], row["remaining"]), ("signed_out", [], None))
        reads = []
        reader = LectorCuotas(lambda: self.store, {"codex": reads.append})
        reader.latir()
        self.assertEqual((reader.ciclo(), reads), ([], []))
        self.answers["codex"] = "ready"
        access._states.clear()
        self.assertEqual(reader.ciclo(), ["codex"])                  # read at once after signing in

    def test_claude_without_a_subscription(self):
        def status(**data):
            done = SimpleNamespace(returncode=0, stdout=json.dumps({"loggedIn": True, **data}))
            with patch.object(provider_setup.adapters, "native_exe", return_value="claude"), \
                    patch.object(provider_setup.subprocess, "run", return_value=done):
                return provider_setup._client_status("claude", ("auth", "status"))
        self.assertEqual(status(authMethod="claude.ai", subscriptionType="pro"), "ready")
        self.assertEqual(status(authMethod="claude.ai", subscriptionType=None), "no_plan")
        self.assertEqual(status(authMethod="api_key", subscriptionType=None), "ready")
        self.assertEqual(status(authMethod="claude.ai"), "ready")     # an older client that does not tell the plan

    def test_failures_pass_the_turn_to_the_next_model(self):
        for text, expected in (("To use Codex with your ChatGPT plan, upgrade to Plus", "no_plan"),
                               ("You've hit your usage limit. Upgrade to Pro", "rate_limited"),
                               ("unexpected status 401 Unauthorized", "auth"), ("boom", "provider_error")):
            with self.subTest(text=text):
                self.assertEqual(ad.classify_failure(text), expected)
                self.assertTrue(orchestrator.orchestration.relevable("failed", expected))


if __name__ == "__main__":
    unittest.main()
