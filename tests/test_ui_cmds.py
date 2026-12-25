"""UI action catalog. Every argv it builds must be accepted by the real CLI parser,
unsafe values are rejected, and commercial or irreversible actions require confirmation before adding --si."""
import argparse
import json
import os
import tempfile
import threading
import unittest
import urllib.request
from pathlib import Path

from chorastra import cli, memory, ui, ui_cmds

PROVS = {"codex", "claude", "agy", "ollama"}


def parser():
    cap = {}
    orig = argparse.ArgumentParser.parse_args

    def fake(self, *a, **k):
        cap["p"] = self
        raise SystemExit(0)
    argparse.ArgumentParser.parse_args = fake
    try:
        cli.main(["check"])
    except SystemExit:
        pass
    finally:
        argparse.ArgumentParser.parse_args = orig
    return cap["p"]


class Catalogo(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.p = parser()

    def parse(self, cid, args, confirmed=False):
        return vars(self.p.parse_args(ui_cmds.build(cid, args, PROVS, confirmed)[4:]))

    def test_cubre_todos_los_subcomandos(self):
        sub_action = next(a for a in self.p._actions if isinstance(a, argparse._SubParsersAction))
        subs = {a.dest for a in sub_action._choices_actions}
        cubiertos = {c["argv"][0] for c in ui_cmds.CATALOG} | set(ui_cmds.EXCLUDED)
        self.assertEqual(subs - cubiertos, set())

    def test_argv_lo_entiende_la_cli(self):
        ns = self.parse("plan-run", {"tarea": "T-1", "paso": ["2"]}, True)
        self.assertEqual((ns["args"], ns["paso"], ns["si"]), (["run", "T-1"], [2], True))
        ns = self.parse("note-add", {"kind": "decision", "text": "-x hola"})
        self.assertEqual((ns["action"], ns["kind"], ns["text"]), ("add", "decision", "-x hola"))
        ns = self.parse("ask", {"prompt": "--help", "provider": ["codex"], "y": "a\nb", "effort": "xhigh"})
        self.assertEqual((ns["prompt"], ns["more"], ns["effort"]), ("--help", ["a", "b"], "xhigh"))
        ns = self.parse("orchestrator", {"cadena": ["claude", "codex"], "ejecutores": ["agy"]})
        self.assertEqual((ns["cadena"], ns["ejecutores"]), ("claude,codex", "agy"))
        ns = self.parse("quota-set", {"provider": "codex", "remaining": "5"})
        self.assertEqual((ns["action"], ns["provider"], ns["remaining"]), ("set", "codex", 5.0))
        ns = self.parse("ask", {"prompt": "revisar", "provider": ["codex"], "auditor": "ollama",
                                "auditor_model": "qwen3.5:9b"})
        self.assertEqual((ns["provider"], ns["auditor"], ns["auditor_model"]),
                         (["codex"], "ollama", "qwen3.5:9b"))

    def test_the_kinds_of_a_note_are_the_known_ones(self):
        fields = {command["id"]: command["fields"] for command in ui_cmds.CATALOG}
        self.assertEqual([field["choices"] for field in fields["note-add"] if field["n"] == "kind"], [list(memory.KINDS)])

    def test_rechaza_valores_invalidos(self):
        malos = [("show", {"tarea": "T-1; rm"}), ("ask", {"prompt": "x", "provider": ["nadie"]}),
                 ("ask", {"prompt": "x", "model": "m"}), ("list", {"n": "-1"}), ("show", {}),
                 ("show", {"tarea": "T-1", "extra": 1}), ("search", {"texto": "a\nb"}),
                 ("plan", {"objetivo": "run T-1"}), ("plan", {"objetivo": "ejecutar T-1"}),
                 ("agent", {"carpeta": "/no/existe", "tarea_txt": "x"}),
                 ("nada", {})]
        for cid, args in malos:
            with self.subTest(cid=cid, args=args), self.assertRaises(ValueError):
                ui_cmds.build(cid, args, PROVS)

    def test_confirmacion_solo_al_confirmar(self):
        self.assertNotIn("--yes", ui_cmds.build("apply", {"tarea": "T-1"}, PROVS))
        self.assertIn("--yes", ui_cmds.build("apply", {"tarea": "T-1"}, PROVS, True))
        f = ui_cmds.BY_ID["follow"]
        self.assertFalse(ui_cmds.needs_confirm(f, {"op": "compare"}))
        self.assertTrue(ui_cmds.needs_confirm(f, {"op": "critique"}))
        self.assertFalse(ui_cmds.needs_confirm(ui_cmds.BY_ID["init"], {"carpeta": "."}))
        self.assertTrue(ui_cmds.needs_confirm(ui_cmds.BY_ID["init"], {"carpeta": ".", "aprobar": "1"}))

    def test_selector_de_carpeta(self):
        with tempfile.TemporaryDirectory() as d:
            (Path(d) / "b").mkdir(); (Path(d) / "a").mkdir(); (Path(d) / ".git").mkdir()
            r = ui_cmds.list_dirs(d)
            self.assertEqual(r["dirs"], ["a", "b"])
            with self.assertRaises(ValueError):
                ui_cmds.list_dirs(os.path.join(d, "no"))


class Endpoints(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.srv, url = ui.make_server(0, Path(self.tmp.name))
        self.base = url.split("/#")[0]
        self.tok = self.srv.token
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def tearDown(self):
        self.srv.shutdown(); self.srv.server_close(); self.tmp.cleanup()

    def call(self, path, body=None):
        req = urllib.request.Request(self.base + path, data=json.dumps(body).encode() if body is not None else None,
                                     headers={"X-Chorastra-Token": self.tok, "Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                return r.status, json.loads(r.read())
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read())

    def test_project_add_filters_secret_content_through_http(self):
        from chorastra.projects import listar_conocimiento

        home = Path(self.tmp.name)
        safe = home / "sample.md"
        safe.write_text("Synthetic project notes.", encoding="utf-8")
        blocked = home / "blocked.md"
        blocked.write_text("-----BEGIN " + "PRIVATE KEY-----\nSynthetic fixture\n", encoding="utf-8")
        for source, result in ((safe, True), (blocked, False)):
            with self.subTest(source=source.name):
                code, response = self.call("/api/run", {"id": "project", "args": {
                    "proyecto": "demo", "agregar": [str(source)],
                }})
                self.assertEqual(code, 200, response)
                self.assertEqual(response["ok"], result, response)
        self.assertEqual([item["nombre"] for item in listar_conocimiento(home, "demo")], ["sample.md"])

    def test_catalogo_y_ejecucion(self):
        st, cat = self.call("/api/commands")
        self.assertEqual(st, 200)
        self.assertIn("models", {c["id"] for c in cat["commands"]})
        self.assertNotIn("argv", cat["commands"][0])
        st, r = self.call("/api/run", {"id": "show", "args": {"tarea": "T-noexiste"}})
        self.assertEqual(st, 200); self.assertFalse(r["ok"])
        st, r = self.call("/api/run", {"id": "show", "args": {"tarea": "x"}})
        self.assertEqual(st, 400)
        st, r = self.call("/api/run", {"id": "descartar", "args": {"tarea": "T-noexiste"}})
        self.assertEqual((st, r["confirm"], r["risk"]), (200, True, "irreversible"))
        with urllib.request.urlopen(self.base + "/palette.js", timeout=10) as r:   # palette served without injected HTML
            js = r.read().decode()
        self.assertIn("window.Palette", js); self.assertNotIn("innerHTML", js)
        page = urllib.request.urlopen(self.base + "/", timeout=10).read().decode()
        self.assertIn('<script src="/palette.js">', page)
        st, r = self.call("/api/dirs?path=" + urllib.request.quote(self.tmp.name))
        self.assertEqual(st, 200)


if __name__ == "__main__":
    unittest.main()
