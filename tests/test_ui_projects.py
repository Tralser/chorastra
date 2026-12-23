"""HTTP tests for projects, chats, search, and export in the UI."""
from __future__ import annotations

import json
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from chorastra import projects, sessions, ui  # noqa: E402
from chorastra.store import Store  # noqa: E402


def _req(
    url: str,
    method: str = "GET",
    token: str | None = None,
    body: dict | None = None,
) -> tuple[int, bytes, dict[str, str]]:
    headers: dict[str, str] = {}
    if token is not None:
        headers["X-Chorastra-Token"] = token
    data = None
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            return resp.status, resp.read(), {k.lower(): v for k, v in resp.headers.items()}
    except urllib.error.HTTPError as e:
        try:
            return e.code, e.read(), {k.lower(): v for k, v in e.headers.items()}
        finally:
            e.close()


class TestUiProyectos(unittest.TestCase):
    def _start_server(self, home: Path):
        srv, url = ui.make_server(0, home)
        th = threading.Thread(target=srv.serve_forever, daemon=True)
        th.start()
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)
        base, token = url.split("/#")[0], srv.token
        return base, token

    def test_rutas_proyectos_chats_busqueda_y_exportacion(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / "home"
            home.mkdir()
            store = Store(home / "chorastra.db")

            t1, [a1] = store.create_task(
                "ask",
                "Cómo configurar caché local",
                [{"provider": "claude"}],
                meta={"project": "alpha", "session": "s1"},
            )
            store.attempt_finish(a1, "succeeded", output="Usa LRU en memoria.")
            t2, [a2] = store.create_task(
                "ask",
                "Otra consulta distinta",
                [{"provider": "claude"}],
                meta={"project": "alpha", "session": "s2"},
            )
            store.attempt_finish(a2, "succeeded", output="Sin relación.")

            base, token = self._start_server(home)

            # Token required (403)
            for method, path, body in [
                ("GET", "/api/project?project=alpha", None),
                ("POST", "/api/project", {"project": "alpha", "instrucciones": "hola"}),
                ("POST", "/api/chat", {"project": "alpha", "session": "s1", "title": "Uno"}),
                ("GET", "/api/search?q=cach%C3%A9", None),
                ("GET", "/api/export?project=alpha&session=s1", None),
            ]:
                code, _, _ = _req(base + path, method=method, body=body)
                self.assertEqual(code, 403, f"Esperado 403 en {method} {path}")

            # 400 on invalid input
            code, raw, _ = _req(f"{base}/api/project?project=../malo", token=token)
            self.assertEqual(code, 400)
            self.assertIn("error", json.loads(raw))

            code, raw, _ = _req(
                f"{base}/api/project",
                method="POST",
                token=token,
                body={"project": "../malo", "instrucciones": "x"},
            )
            self.assertEqual(code, 400)
            self.assertIn("error", json.loads(raw))

            code, raw, _ = _req(
                f"{base}/api/chat",
                method="POST",
                token=token,
                body={"project": "alpha", "session": "s1"},
            )
            self.assertEqual(code, 400)
            self.assertIn("error", json.loads(raw))

            code, raw, _ = _req(f"{base}/api/search?q=a", token=token)
            self.assertEqual(code, 400)
            self.assertIn("error", json.loads(raw))

            code, raw, _ = _req(f"{base}/api/export?project=../malo&session=s1", token=token)
            self.assertEqual(code, 400)
            self.assertIn("error", json.loads(raw))

            # POST /api/project and GET /api/project
            code, raw, _ = _req(
                f"{base}/api/project",
                method="POST",
                token=token,
                body={"project": "alpha", "instrucciones": "Responde breve."},
            )
            self.assertEqual(code, 200)
            self.assertEqual(json.loads(raw), {"ok": True, "chars": len("Responde breve.")})

            doc = Path(tmp) / "notas.md"
            doc.write_text("contenido de prueba", encoding="utf-8")
            projects.agregar_conocimiento(home, "alpha", doc)

            code, raw, _ = _req(f"{base}/api/project?project=alpha", token=token)
            self.assertEqual(code, 200)
            pdata = json.loads(raw)
            self.assertEqual(pdata["project"], "alpha")
            self.assertEqual(pdata["instrucciones"], "Responde breve.")
            self.assertEqual(len(pdata["conocimiento"]), 1)
            self.assertEqual(pdata["conocimiento"][0]["nombre"], "notas.md")

            # POST /api/chat (rename + pin) and ordering in /api/sessions
            code, raw, _ = _req(
                f"{base}/api/chat",
                method="POST",
                token=token,
                body={"project": "alpha", "session": "s1", "title": "Caché local", "pinned": True},
            )
            self.assertEqual(code, 200)
            cmeta = json.loads(raw)
            self.assertEqual(cmeta["title"], "Caché local")
            self.assertTrue(cmeta["pinned"])

            code, raw, _ = _req(f"{base}/api/sessions", token=token)
            self.assertEqual(code, 200)
            sess_rows = json.loads(raw)
            self.assertEqual(sess_rows[0]["session"], "s1")
            self.assertTrue(sess_rows[0]["pinned"])
            self.assertEqual(sess_rows[0]["title"], "Caché local")
            self.assertFalse(sess_rows[1]["pinned"])
            first = store.query("SELECT objective FROM tasks WHERE json_extract(meta,'$.session')=? ORDER BY created_at",
                                (sess_rows[1]["session"],))[0]["objective"]
            self.assertEqual(sess_rows[1]["title"], sessions.auto_title(first))
            for message, title in (("# Fix the login\n\nDetails", "Fix the login"), ("\n\n- one\n- two", "one"), ("", ""),
                                   ("word " * 30, " ".join(["word"] * 12) + "…")):
                self.assertEqual(sessions.auto_title(message), title)

            # GET /api/search
            code, raw, _ = _req(f"{base}/api/search?q=LRU&project=alpha", token=token)
            self.assertEqual(code, 200)
            hits = json.loads(raw)
            self.assertTrue(any(h["session"] == "s1" and h["campo"] == "respuesta" for h in hits))

            # GET /api/export and headers
            code, raw, hdrs = _req(f"{base}/api/export?project=alpha&session=s1", token=token)
            self.assertEqual(code, 200)
            self.assertEqual(hdrs.get("content-type"), "text/markdown; charset=utf-8")
            disp = hdrs.get("content-disposition", "")
            self.assertIn("attachment", disp)
            self.assertRegex(disp, r'filename="[A-Za-z0-9._-]+\.md"')
            md = raw.decode("utf-8")
            self.assertIn("# Caché local", md)
            self.assertIn("Usa LRU en memoria.", md)


if __name__ == "__main__":
    unittest.main()
