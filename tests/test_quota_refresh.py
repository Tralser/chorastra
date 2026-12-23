"""Automatic quota reading, only while the app is open and without spending tokens."""
import datetime as dt
import json
import subprocess
import sys
import tempfile
import unittest
import urllib.request
from pathlib import Path
from threading import Thread
from unittest.mock import patch

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from chorastra import access, router, ui                            # noqa: E402
from chorastra.quota_refresh import LectorCuotas             # noqa: E402
from chorastra.router import ObservationError              # noqa: E402
from chorastra.store import Store                          # noqa: E402


def setUpModule():
    """Every client is signed in: these tests do not depend on the accounts of this computer."""
    for patcher in (patch.object(access, "_probe", return_value="ready"), patch.dict(access._states, clear=True)):
        patcher.start()
        unittest.addModuleCleanup(patcher.stop)


class Reloj:
    def __init__(self):
        self.t = 1000.0

    def __call__(self):
        return self.t


class TestLector(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.db = Path(self.tmp.name) / "chorastra.db"
        self.reloj = Reloj()
        self.llamadas = []

        def codex(store):
            self.llamadas.append("codex")
            store.observe_quota("codex", "available", "prueba", window="Codex / Weekly Limit Remaining", unit="%",
                                remaining=40)

        def agy(store):
            self.llamadas.append("agy")
            raise ObservationError("agy usage rc=1")

        self.lector = LectorCuotas(lambda: Store(self.db), {"codex": codex, "agy": agy}, intervalo=300,
                                   latido=90, reloj=self.reloj)

    def tearDown(self):
        self.tmp.cleanup()

    def test_sin_latido_no_lee_nada(self):
        self.assertEqual(self.lector.ciclo(), [])
        self.assertEqual(self.llamadas, [])

    def test_con_latido_lee_cada_cliente_y_un_fallo_no_corta(self):
        self.lector.latir()
        self.assertEqual(self.lector.ciclo(), ["codex", "agy"])
        est = self.lector.estado()
        self.assertTrue(est["abierta"])
        self.assertTrue(est["lecturas"]["codex"]["ok"])
        self.assertFalse(est["lecturas"]["agy"]["ok"])
        self.assertIn("agy usage rc=1", est["lecturas"]["agy"]["error"])
        rows = Store(self.db).query("SELECT remaining FROM quota_obs WHERE provider='codex'")
        self.assertEqual(rows[0]["remaining"], 40)
        self.assertEqual(self.lector.ciclo(), [])
        self.lector.reintentar_fallos()                    # after a language change
        self.assertEqual(self.lector.ciclo(), ["agy"])

    def test_app_cerrada_o_pestana_olvidada_deja_de_leer(self):
        self.lector.latir()
        self.reloj.t += 91                       # 91 s without polling: window closed or hidden
        self.assertEqual(self.lector.ciclo(), [])
        self.assertEqual(self.llamadas, [])


class TestServidor(unittest.TestCase):
    def test_sondeo_de_la_pagina_late_y_el_estado_informa(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            srv, url = ui.make_server(0, home)
            token = srv.token
            srv.cuotas = LectorCuotas(lambda: Store(home / "chorastra.db"), {}, intervalo=300)   # no background thread
            Thread(target=srv.serve_forever, daemon=True).start()
            try:
                self.assertFalse(srv.cuotas.abierta())
                base = url.split("/#")[0]
                req = urllib.request.Request(base + "/api/events?since=0", headers={"X-Chorastra-Token": token})
                urllib.request.urlopen(req, timeout=10).read()
                self.assertTrue(srv.cuotas.abierta())
                # without a token it does not count as an open app
                srv.cuotas.visto = 0
                try:
                    urllib.request.urlopen(base + "/api/events?since=0", timeout=10)
                except urllib.error.HTTPError as e:
                    e.close()
                self.assertFalse(srv.cuotas.abierta())
                req = urllib.request.Request(base + "/api/state", headers={"X-Chorastra-Token": token})
                body = json.loads(urllib.request.urlopen(req, timeout=10).read())
                self.assertEqual(body["cuotas_auto"]["intervalo_s"], 300)
            finally:
                srv.shutdown()
                srv.server_close()

    def test_intervalo_cero_apaga_el_lector(self):
        with tempfile.TemporaryDirectory() as tmp:
            srv, _ = ui.make_server(0, Path(tmp))
            try:
                with patch.object(ui, "load_config", return_value={"quota_auto_s": 0}):
                    self.assertIsNone(ui.start_quota_reader(srv))
            finally:
                for worker in (srv.later, srv.keeper):       # they write in the folder that is about to go away
                    worker.stop.set()
                    worker.join(30)
                srv.server_close()


class TestClaudeUsage(unittest.TestCase):
    """The official client answers `/usage` by itself; its text becomes quota windows."""

    TEXT = ("You are currently using your subscription to power your Claude Code usage\n\n"
            "Current session: 25% used · 2h 12m of 5h · resets Dec 23, 4am (UTC)\n"
            "Current week (all models): 4% used · day 1 of 7 · resets Jan 2, 11:59pm (UTC)\n"
            "Current week (Opus only): 100% used\n\n"
            "  94%  Start fresh when you switch tasks · run /clear\n")
    NOW = dt.datetime(2026, 12, 23, 1, tzinfo=dt.timezone.utc).timestamp()

    def setUp(self):
        self.addCleanup(setattr, router, "_claude_usage_off", False)
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.store = Store(Path(tmp.name) / "chorastra.db")

    def answer(self, **changes):
        body = {"num_turns": 0, "usage": {"output_tokens": 0}, "result": self.TEXT, **changes}
        done = subprocess.CompletedProcess([], 0, json.dumps(body), "")
        return patch.object(router.subprocess, "run", return_value=done)

    def test_text_becomes_windows(self):
        self.assertEqual(router.claude_usage_windows(self.TEXT, self.NOW), [
            {"window": "Claude / Five Hour Limit Remaining", "remaining": 75.0, "resets_at": "2026-12-23T04:00:00Z"},
            {"window": "Claude / Weekly Limit Remaining", "remaining": 96.0, "resets_at": "2027-01-02T23:59:00Z"},
            {"window": "Claude / Weekly Opus Limit Remaining", "remaining": 0.0, "resets_at": None}])
        self.assertEqual(router.claude_usage_windows("Not signed in"), [])

    @patch("chorastra.adapters.native_exe", return_value="claude")
    def test_reading_updates_auto_and_ignores_limits_of_single_models(self, _exe):
        with self.answer() as run:
            router.refresh_claude(self.store)
        argv = run.call_args.args[0]
        self.assertEqual(argv[1:3], ["-p", "/usage"])
        self.assertIn("--safe-mode", argv)
        self.assertNotIn("CLAUDECODE", run.call_args.kwargs["env"])
        self.assertFalse(router.claude_quota_needs_confirmation(self.store))
        self.assertEqual(router.reserve_state(self.store, {}, "claude", self.NOW)[0], 75.0)

    @patch("chorastra.adapters.native_exe", return_value="claude")
    def test_a_client_that_spends_a_turn_is_never_asked_again(self, _exe):
        with self.answer(num_turns=1) as run:
            for _ in range(3):
                self.assertRaises(ObservationError, router.refresh_claude, self.store)
        self.assertEqual(run.call_count, 1)
        self.assertEqual(self.store.query("SELECT 1 FROM quota_obs"), [])


class TestIntervals(unittest.TestCase):
    def test_claude_is_read_every_minute_and_the_rest_every_five(self):
        clock, calls = Reloj(), []
        reader = LectorCuotas(lambda: None, {n: lambda _s, n=n: calls.append(n) for n in ("claude", "codex")},
                              latido=10_000, reloj=clock)
        reader.latir()
        for _ in range(6):
            reader.ciclo()
            clock.t += 60
        self.assertEqual((calls.count("claude"), calls.count("codex")), (6, 2))


if __name__ == "__main__":
    unittest.main()
