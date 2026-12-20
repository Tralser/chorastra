"""Exercise prompt templates through storage, ZIP archives, the CLI, and local HTTP."""
from contextlib import redirect_stderr, redirect_stdout
import http.client
import io
import json
import os
from pathlib import Path
import tempfile
import threading
import unittest
from unittest.mock import patch
import zipfile

from chorastra import bundle, cli, messages, proyectos, templates, ui
from chorastra.policy import PolicyError
from chorastra.store import Store


class ProjectTemplates(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.store = Store(self.home / "chorastra.db")
        environment = patch.dict(os.environ, {"CHORASTRA_HOME": str(self.home)})
        environment.start()
        self.addCleanup(environment.stop)
        (self.home / "config.json").write_text('{"language":"en"}', encoding="utf-8")

    def run_cli(self, *args):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            code = cli.main(["--plain", *args])
        return code, out.getvalue(), err.getvalue()

    def test_edit_rename_duplicate_remove_and_project_isolation(self):
        templates.save(self.store, "demo", "Review this diff", "Review:\n{{diff}}\nAgain: {{ diff }}")
        templates.save(self.store, "elsewhere", "Review this diff", "Explain {{error}}")
        before = templates.list_templates(self.store, "demo")
        self.assertEqual(templates.fields(before[0]["body"]), ["diff"])
        with self.assertRaisesRegex(PolicyError, "already exists"):
            templates.save(self.store, "demo", "REVIEW THIS DIFF", "Unrelated")
        templates.save(self.store, "demo", "Review changes", before[0]["body"], original=before[0]["name"])
        prompt = templates.expand(self.store, "demo", "review changes", {"diff": "+hello\n-{{literal}}"})
        self.assertEqual(prompt, "Review:\n+hello\n-{{literal}}\nAgain: +hello\n-{{literal}}")
        with self.assertRaisesRegex(PolicyError, "Fill these template fields"):
            templates.expand(self.store, "demo", "Review changes", {"diff": "  "})
        with self.assertRaisesRegex(PolicyError, "Unknown template fields"):
            templates.expand(self.store, "demo", "Review changes", {"other": "content"})
        with self.assertRaisesRegex(PolicyError, "was not found"):
            templates.expand(self.store, "demo", "Review this diff", {"diff": "content"})
        self.assertEqual(templates.expand(self.store, "elsewhere", "Review this diff", {"error": "E01"}), "Explain E01")
        templates.remove(self.store, "demo", "Review changes")
        self.assertEqual(templates.list_templates(self.store, "demo"), [])

    def test_cli_expands_into_normal_ask_in_both_languages(self):
        for language in ("en", "es"):
            with self.subTest(language=language):
                (self.home / "config.json").write_text(json.dumps({"language": language}), encoding="utf-8")
                options = ("--project", language)
                self.assertEqual(self.run_cli("template", "add", "Explain", "Explain {{error}}", *options)[0], 0)
                self.assertIn("Explain  (error)", self.run_cli("template", "list", *options)[1])
                rc, _, err = self.run_cli("ask", "--template", "Explain", "--var", "error=sample=42",
                                          "-p", "fake-a", "--session", "Example", *options)
                self.assertEqual(rc, 0, err)
                rows = self.store.query(
                    "SELECT objective, simulated FROM tasks JOIN attempts ON tasks.id = attempts.task_id "
                    "WHERE json_extract(meta, '$.project') = ?", (language,)
                )
                self.assertEqual(rows, [{"objective": "Explain sample=42", "simulated": 1}])
                rc, _, err = self.run_cli("ask", "--template", "Explain", "-p", "fake-a", *options)
                self.assertEqual(rc, 2)
                self.assertIn(messages.catalog(language)["template_missing_fields"].format(fields="error"), err)
                self.assertEqual(self.run_cli("template", "remove", "Explain", *options)[0], 0)
                self.assertEqual(templates.list_templates(self.store, language), [])

    def test_bundle_restores_templates_only_project_without_overwriting(self):
        # A displayed path can have a different spelling from its resolved form.
        fake_home = self.home / "alias" / ".." / "sample"
        templates.save(self.store, "demo", "Review", "Review {{diff}} at " + str(fake_home / "demo"))
        templates.save(self.store, "demo", "Explain", "Explain {{error}}")
        preview, raw = bundle.build_bundle_bytes(self.home / "export", self.store, "demo", user_home=fake_home)
        self.assertEqual(preview["templates"], 2)
        self.assertFalse(preview["empty"])
        with zipfile.ZipFile(io.BytesIO(raw)) as archive:
            content = archive.read("templates.json").decode()
            self.assertNotIn(fake_home.name, content)
            self.assertIn("{{error}}", content)
            self.assertIn("{{diff}}", content)
            self.assertIn("<HOME>", content)

        restored = self.home / "restore"
        dst = Store(restored / "chorastra.db")
        templates.save(dst, "copy", "review", "Existing text")
        import_result = bundle.import_bundle(restored, dst, raw, target_project="copy")
        self.assertEqual((import_result["templates_added"], import_result["templates_skipped"]), (1, 1))
        self.assertEqual(templates.expand(dst, "copy", "Review", {}), "Existing text")
        self.assertEqual(templates.expand(dst, "copy", "Explain", {"error": "E01"}), "Explain E01")
        again = bundle.import_bundle(restored, dst, raw, target_project="copy")
        self.assertEqual((again["templates_added"], again["templates_skipped"]), (0, 2))

    def test_invalid_templates_are_rejected_before_importing_documents(self):
        raw = io.BytesIO()
        with zipfile.ZipFile(raw, "w") as archive:
            archive.writestr("manifest.json", json.dumps({
                "project": "demo", "format": bundle.BUNDLE_FORMAT, "schema_version": bundle.SCHEMA_VERSION,
            }))
            archive.writestr("instructions.md", "Example instructions")
            archive.writestr("templates.json", json.dumps([{"name": "Review", "body": False}]))
        with self.assertRaises(PolicyError):
            bundle.import_bundle(self.home, self.store, raw.getvalue())
        self.assertFalse((proyectos.carpeta(self.home, "demo") / "instrucciones.md").exists())
        self.assertEqual(templates.list_templates(self.store, "demo"), [])

    def test_local_api_saves_edits_fills_and_removes_without_creating_tasks(self):
        server, _ = ui.make_server(0, self.home)
        thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.02}, daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        port = server.server_address[1]

        def request(path="/api/templates", body=None, origin=None):
            connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
            try:
                headers = {"X-Chorastra-Token": server.token, "Content-Type": "application/json",
                           "Origin": origin or f"http://127.0.0.1:{port}"}
                connection.request("GET" if body is None else "POST", path,
                                   json.dumps(body) if body is not None else None, headers)
                response = connection.getresponse()
                return response.status, json.loads(response.read())
            finally:
                connection.close()

        save = {"action": "save", "project": "demo", "name": "Review", "body": "Review {{diff}}"}
        self.assertEqual(request(body=save, origin="https://example.test")[0], 403)
        self.assertEqual(request("/api/templates?project=demo"), (200, []))
        self.assertEqual(request(body=save)[0], 200)
        self.assertEqual(request("/api/templates?project=demo")[1][0]["fields"], ["diff"])
        self.assertEqual(request(body={**save, "original": "Review", "name": "Explain", "body": "Explain {{error}}"})[0], 200)
        expand = {"action": "expand", "project": "demo", "name": "Explain"}
        self.assertEqual(request(body=expand)[0], 400)
        self.assertEqual(request(body={**expand, "values": {"error": "E01"}}), (200, {"prompt": "Explain E01"}))
        self.assertEqual(request(body={**expand, "action": "remove"})[0], 200)
        self.assertEqual(request("/api/templates?project=demo"), (200, []))
        self.assertEqual(self.store.query("SELECT id FROM tasks"), [])
