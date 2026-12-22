"""Automatic quota reading, only while the app is open and without spending tokens."""
import json
import sys
import tempfile
import unittest
import urllib.request
from pathlib import Path
from threading import Thread

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from chorastra import ui                                   # noqa: E402
from chorastra.quota_refresh import LectorCuotas             # noqa: E402
from chorastra.router import ObservationError              # noqa: E402
from chorastra.store import Store                          # noqa: E402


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
        self.assertIn("ObservationError", est["lecturas"]["agy"]["error"])
        rows = Store(self.db).query("SELECT remaining FROM quota_obs WHERE provider='codex'")
        self.assertEqual(rows[0]["remaining"], 40)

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
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as tmp:
            srv, _ = ui.make_server(0, Path(tmp))
            try:
                with patch.object(ui, "load_config", return_value={"quota_auto_s": 0}):
                    self.assertIsNone(ui.start_quota_reader(srv))
            finally:
                srv.server_close()


if __name__ == "__main__":
    unittest.main()
