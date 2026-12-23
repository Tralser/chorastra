"""HTTP tests for text attachments (and dropping as project knowledge), project settings, and the classic page."""
from __future__ import annotations

import json
import re
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from pathlib import Path
from urllib.parse import quote

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from chorastra import permissions, projects, ui  # noqa: E402


def _req(url, method="GET", token=None, body=None, raw=None, headers=None):
    h = dict(headers or {})
    if token is not None:
        h["X-Chorastra-Token"] = token
    data = raw
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        h["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, method=method, headers=h)
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            return resp.status, json.loads(resp.read() or b"null")
    except urllib.error.HTTPError as e:
        try:
            return e.code, json.loads(e.read() or b"null")
        finally:
            e.close()


class TestUiV5c(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name) / "home"
        self.home.mkdir()
        srv, url = ui.make_server(0, self.home)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)
        self.base, self.token = url.split("/#")[0], srv.token

    def _attach(self, name, raw, project=None, token=True):
        q = "?project=" + quote(project) if project else ""
        return _req(self.base + "/api/attach" + q, "POST", self.token if token else None, raw=raw,
                    headers={"Content-Type": "application/octet-stream", "X-Nombre": quote(name)})

    def test_adjunto_de_texto_va_como_archivo_de_la_consulta(self):
        self.assertEqual(self._attach("notas.md", b"# hola", token=False)[0], 403)
        code, r = self._attach("notas ñ.md", "# hola ñ".encode())
        self.assertEqual(code, 200, r)
        self.assertEqual(r["nombre"], "notas ñ.md")
        argv = ui.ask_argv({"prompt": "resume", "providers": ["fake"], "files": [r["sha256_16"]]}, self.home)
        i = argv.index("-f")
        self.assertEqual(Path(argv[i + 1]).read_text(encoding="utf-8"), "# hola ñ")
        self.assertLess(i, argv.index("--"))
        with self.assertRaises(ValueError):            # fabricated hash or invalid list: nothing is attached
            ui.ask_argv({"prompt": "x", "providers": ["fake"], "files": ["zz"]}, self.home)
        with self.assertRaises(LookupError):
            ui.ask_argv({"prompt": "x", "providers": ["fake"], "files": ["0" * 16]}, self.home)

    def test_a_refused_message_always_gets_its_answer(self):
        self.assertEqual([self._attach("notes.md", b"x" * 60_000, token=False)[0] for _ in range(40)], [403] * 40)

    def test_adjunto_rechaza_credenciales_y_secretos(self):
        self.assertEqual(self._attach(".env", b"A=1")[0], 400)
        self.assertEqual(self._attach("token.txt", b"abc")[0], 400)
        code, r = self._attach("x.md", b"clave AKIAABCDEFGHIJKLMNOP aqui")
        self.assertEqual(code, 400)
        self.assertNotIn("AKIA", r["error"])
        self.assertEqual(self._attach("x.exe", b"MZ")[0], 400)
        self.assertEqual(self._attach("x.md", b"a" * 200_001)[0], 413)
        self.assertFalse(any((self.home / "adjuntos").glob("*/*")) if (self.home / "adjuntos").exists() else False)

    def test_soltar_en_el_proyecto_lo_agrega_al_conocimiento(self):
        code, r = self._attach("guia.md", b"# Guia\nusar cache local", project="alpha")
        self.assertEqual(code, 200, r)
        nombres = [f["nombre"] for f in projects.listar_conocimiento(self.home, "alpha")]
        self.assertEqual(nombres, ["guia.md"])

    def test_ajustes_del_proyecto(self):
        url = self.base + "/api/settings"
        self.assertEqual(_req(url + "?project=alpha")[0], 403)
        code, d = _req(url + "?project=alpha", token=self.token)
        self.assertEqual(code, 200, d)
        self.assertEqual(d["permisos"]["modo"], permissions.get(self.home, "alpha")["modo"])
        self.assertEqual(set(d["modos"]), set(permissions.MODES))
        code, d = _req(url, "POST", self.token, {"project": "alpha", "modo": "plan", "umbral_tokens": 5000})
        self.assertEqual(code, 200, d)
        self.assertEqual(permissions.get(self.home, "alpha")["modo"], "plan")
        self.assertEqual(permissions.get(self.home, "alpha")["umbral_tokens"], 5000)
        code, d = _req(url, "POST", self.token, {"project": "alpha", "modo": "root"})
        self.assertEqual(code, 400)
        code, d = _req(url, "POST", self.token, {"project": "alpha", "cadena": ["no-existe"]})
        self.assertEqual(code, 400, d)
        self.assertEqual(_req(url, "POST", self.token, {"project": "alpha"})[0], 400)
        self.assertEqual(permissions.get(self.home, "alpha")["modo"], "plan")     # invalid input did not overwrite existing values

    def test_presupuesto_y_pagina(self):
        argv = ui.ask_argv({"prompt": "x", "providers": ["fake"], "project": "p", "session": "s",
                            "presupuesto": "economico"}, self.home)
        self.assertIn("economico", argv)
        page = ui.CLASSIC.read_text(encoding="utf-8")      # classic view
        for needle in ('id="side"', 'id="c-budget"', 'id="keys"', "/api/attach", "/api/settings", "Notification",
                       'view.kind === "project") { view = { kind: "session"'):
            self.assertIn(needle, page)
        self.assertNotIn("@keyframes", page)
        self.assertIsNone(re.search(r"\.innerHTML\s*=", page))


if __name__ == "__main__":
    unittest.main()
