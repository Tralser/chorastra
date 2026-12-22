"""Live streaming responses, branches (edit, retry, fork), and markdown rendering served in the UI."""
from __future__ import annotations

import io
import json
import sys
import tempfile
import threading
import time
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))
sys.path.insert(0, str(ROOT / "tests"))

from chorastra import adapters as ad, httpcall, projects, branches, sessions, ui  # noqa: E402
from chorastra.policy import PolicyError  # noqa: E402
from chorastra.runner import run_task  # noqa: E402
from chorastra.store import Store  # noqa: E402
from test_ui_projects import _req  # noqa: E402


class Base(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.home = Path(self._tmp.name)
        self.store = Store(self.home / "chorastra.db")

    def turno(self, session, q, a, project="p"):
        tid, [aid] = self.store.create_task("ask", q, [{"provider": "claude"}],
                                            meta={"project": project, "session": session})
        self.store.attempt_finish(aid, "succeeded", output=a)
        time.sleep(0.01)            # distinct, ordered created_at timestamps
        return tid


class TestRamas(Base):
    def test_editar_hereda_hasta_el_anterior_y_bifurcar_incluye_el_turno(self):
        t1 = self.turno("s", "uno", "r1")
        t2 = self.turno("s", "dos", "r2")
        self.turno("s", "tres", "r3")
        r = branches.bifurcar(self.store, "p", "s", t2, incluir=False)
        self.assertEqual(r["session"], "s-r2")
        self.assertEqual(r["heredados"], 1)
        self.assertEqual([t["id"] for t in sessions.turns(self.store, "p", "s-r2")], [t1])
        self.assertEqual(sessions.turns(self.store, "p", "s-r2")[0]["from_session"], "s")
        b = branches.bifurcar(self.store, "p", "s", t2, incluir=True)
        self.assertEqual(b["session"], "s-r3")
        self.assertEqual([t["objective"] for t in sessions.turns(self.store, "p", "s-r3")], ["uno", "dos"])
        # the original session stays intact (append-only)
        self.assertEqual(len(sessions.turns(self.store, "p", "s")), 3)

    def test_rama_de_rama_y_turnos_propios_despues(self):
        t1 = self.turno("s", "uno", "r1")
        self.turno("s", "dos", "r2")
        r = branches.bifurcar(self.store, "p", "s", t1, incluir=True)
        t_b = self.turno(r["session"], "dos bis", "r2b")
        self.turno(r["session"], "tres bis", "r3b")
        r2 = branches.bifurcar(self.store, "p", r["session"], t_b, incluir=True)
        self.assertEqual(r2["session"], "s-r3")          # branch numbering follows the root session, not s-r2-r2
        objs = [t["objective"] for t in sessions.turns(self.store, "p", r2["session"])]
        self.assertEqual(objs, ["uno", "dos bis"])
        # layered context and export see the branch's entire conversation
        self.assertEqual([x["q"] for x in sessions.turnos_capas(self.store, "p", r2["session"])], ["uno", "dos bis"])
        md = projects.exportar(self.store, "p", r2["session"])
        self.assertIn("uno", md)
        self.assertIn("dos bis", md)
        self.assertNotIn("tres bis", md)

    def test_titulo_listado_y_evento(self):
        t1 = self.turno("s", "uno", "r1")
        projects.renombrar(self.store, "p", "s", "Caché")
        r = branches.bifurcar(self.store, "p", "s", t1, incluir=True)
        self.assertEqual(r["title"], "Caché · rama 2")
        self.turno("s-r2", "propio", "r")
        r3 = branches.bifurcar(self.store, "p", "s-r2", t1, incluir=True)
        self.assertEqual(r3["title"], "Caché · rama 3")
        rows = {(x["project"], x["session"]): x for x in sessions.listing(self.store)}
        self.assertIn(("p", "s-r2"), rows)                 # visible even before it has its own turns
        self.assertEqual(rows[("p", "s-r2")]["parent"], "s")
        self.assertIsNone(rows[("p", "s")]["parent"])
        ev = self.store.query("SELECT type, task_id FROM events WHERE type='chat.rama'")
        self.assertEqual(ev, [{"type": "chat.rama", "task_id": t1}] * 2)

    def test_rechaza_turno_ajeno_o_invalido(self):
        self.turno("s", "uno", "r1")
        otro = self.turno("x", "ajeno", "r")
        with self.assertRaises(PolicyError):
            branches.bifurcar(self.store, "p", "s", otro, incluir=True)
        with self.assertRaises(PolicyError):
            branches.bifurcar(self.store, "p", "s", "DROP TABLE", incluir=True)
        with self.assertRaises(PolicyError):
            branches.bifurcar(self.store, "p", "../s", otro, incluir=True)

    def test_editar_el_primer_turno_no_hereda_nada(self):
        t1 = self.turno("s", "uno", "r1")
        r = branches.bifurcar(self.store, "p", "s", t1, incluir=False)
        self.assertEqual(r["heredados"], 0)
        self.assertEqual(sessions.turns(self.store, "p", r["session"]), [])


class TestParciales(unittest.TestCase):
    def test_claude_deltas_y_respaldo_de_mensajes(self):
        lines = [{"type": "system"},
                 {"type": "stream_event", "event": {"type": "content_block_delta",
                                                    "delta": {"type": "text_delta", "text": "Ho"}}},
                 {"type": "stream_event", "event": {"type": "content_block_delta",
                                                    "delta": {"type": "text_delta", "text": "la"}}}]
        raw = "\n".join(json.dumps(x) for x in lines) + '\n{"type": "stream_ev'    # truncated mid-line
        self.assertEqual(ad.Claude().partial(raw), "Hola")
        sin = json.dumps({"type": "assistant", "message": {"content": [{"type": "text", "text": "Entero"}]}})
        self.assertEqual(ad.Claude().partial(sin), "Entero")
        with mock.patch.object(ad, "native_exe", side_effect=lambda name: name):
            self.assertIn("--include-partial-messages", ad.Claude().spec("x", None).argv)

    def test_codex_agy_y_local(self):
        raw = json.dumps({"type": "item.completed", "item": {"type": "agent_message", "text": "uno"}})
        self.assertEqual(ad.Codex().partial(raw), "uno")
        self.assertEqual(ad.Antigravity().partial('{"status": "SUC'), "")      # agy does not emit deltas
        loc = ad.HttpLocal("x", "http://127.0.0.1:1/api/chat", "m", "ollama")
        self.assertTrue(json.loads(loc.spec("hola", None).stdin)["stream"])
        out = '{"delta": "a"}\n{"delta": "b"}\n{"output": "ab", "usage": {"output": 2}}\n'
        self.assertEqual(loc.partial(out), "ab")
        res = loc.parse(out, "", 0)
        self.assertTrue(res.ok)
        self.assertEqual(res.output, "ab")
        self.assertTrue(loc.parse('{"output": "viejo", "usage": {}}', "", 0).ok)   # non-streaming output


class TestHttpcallStream(unittest.TestCase):
    def test_ollama_ndjson(self):
        body = [b'{"message": {"content": "Ho"}, "done": false}\n', b'{"message": {"content": "la"}, "done": false}\n',
                b'{"message": {"content": ""}, "done": true, "prompt_eval_count": 7, "eval_count": 2}\n']
        buf = io.StringIO()
        with redirect_stdout(buf):
            out, last = httpcall.leer_stream(iter(body), "ollama")
        self.assertEqual(out, "Hola")
        self.assertEqual(last["eval_count"], 2)
        self.assertEqual(ad.delta_text(buf.getvalue()), "Hola")

    def test_openai_sse_y_error(self):
        body = [b'data: {"choices": [{"delta": {"content": "Hi"}}]}\n', b"\n",
                b'data: {"choices": [], "usage": {"prompt_tokens": 3, "completion_tokens": 1}}\n', b"data: [DONE]\n"]
        with redirect_stdout(io.StringIO()):
            out, last = httpcall.leer_stream(iter(body), "openai")
        self.assertEqual(out, "Hi")
        self.assertEqual(last["usage"]["prompt_tokens"], 3)
        with redirect_stdout(io.StringIO()), self.assertRaises(Exception):
            httpcall.leer_stream(iter([b'{"error": "modelo no encontrado"}\n']), "ollama")


class TestEnVivo(Base):
    def test_stream_de_un_intento_en_curso_y_final(self):
        adapter = ad.Fake("fake:stream", "stream")
        tid, [aid] = self.store.create_task("ask", "hola", [{"provider": adapter.name, "simulated": True}])
        th = threading.Thread(target=run_task, args=(self.store, tid, [(aid, adapter, None)], "hola",
                                                     self.home / "runs"), kwargs={"timeout_s": 30})
        th.start()
        visto = ""
        fin = time.time() + 15
        while time.time() < fin:
            r = ui.ask_stream(self.store, self.home, {}, tid)
            a = r["attempts"][0]
            if a["live"] and a["text"]:
                visto = a["text"]
                break
            time.sleep(0.1)
        th.join(30)
        self.assertTrue(visto and "Hola desde el stream".startswith(visto), visto)
        self.assertTrue((self.home / "runs" / aid / "stream.jsonl").is_file())
        final = ui.ask_stream(self.store, self.home, {}, tid)["attempts"][0]
        self.assertFalse(final["live"])
        self.assertEqual(final["text"], "Hola desde el stream")
        with self.assertRaises(ValueError):
            ui.ask_stream(self.store, self.home, {}, "../x")
        with self.assertRaises(LookupError):
            ui.ask_stream(self.store, self.home, {}, "T-no-existe")


class TestRutasV5b(Base):
    def test_md_js_fork_y_stream_por_http(self):
        t1 = self.turno("s", "uno", "r1")
        srv, url = ui.make_server(0, self.home)
        th = threading.Thread(target=srv.serve_forever, daemon=True)
        th.start()
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)
        base, token = url.split("/#")[0], srv.token
        code, body, hdr = _req(base + "/md.js")
        self.assertEqual(code, 200)
        self.assertIn(b"root.Md = { parse: parse, render: render }", body)
        self.assertTrue(hdr["content-type"].startswith("text/javascript"))
        self.assertEqual(_req(base + "/api/fork", "POST", None,
                              {"project": "p", "session": "s", "task": t1, "include": True})[0], 403)
        code, body, _ = _req(base + "/api/fork", "POST", token,
                             {"project": "p", "session": "s", "task": t1, "include": "sí"})
        self.assertEqual(code, 400)
        code, body, _ = _req(base + "/api/fork", "POST", token,
                             {"project": "p", "session": "s", "task": t1, "include": True})
        self.assertEqual(code, 200, body)
        self.assertEqual(json.loads(body)["session"], "s-r2")
        code, body, _ = _req(base + "/api/session?project=p&session=s-r2", token=token)
        turns = json.loads(body)
        self.assertEqual([(t["objective"], t["from_session"]) for t in turns], [("uno", "s")])
        code, body, _ = _req(base + f"/api/ask/stream?task={t1}", token=token)
        self.assertEqual(code, 200)
        self.assertEqual(json.loads(body)["attempts"][0]["text"], "r1")
        self.assertEqual(_req(base + "/api/ask/stream?task=nada", token=token)[0], 400)


if __name__ == "__main__":
    unittest.main()
