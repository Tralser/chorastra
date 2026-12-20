"""Exercise approved compaction, policy checks and later context with simulated providers."""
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

from chorastra import adapters, chat_compaction, cli, messages, sessions, ui
from chorastra.policy import PolicyError, load_config
from chorastra.store import Store


class ChatCompaction(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.store = Store(self.home / "chorastra.db")
        self.config_path = self.home / "config.json"
        self.config_path.write_text('{"language":"en"}', encoding="utf-8")
        self.project = "demo"
        self.session = "Compaction sample"
        self.cfg = load_config(self.home)

    def seed(self, *, data="synthetic", n=3, label="ARCHIVED DETAIL"):
        for i in range(n):
            tid, (aid,) = self.store.create_task(
                "ask", f"{label} question {i} " + "word " * 120,
                [{"provider": "fake", "simulated": True}],
                meta={"project": self.project, "session": self.session, "data": data},
            )
            self.store.claim(aid)
            self.store.attempt_finish(aid, "succeeded", output=f"{label} answer {i} " + "examples " * 90)

    def api(self):
        server, _ = ui.make_server(0, self.home)
        thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.02}, daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        port = server.server_address[1]

        def request(action, **options):
            body = {"project": self.project, "session": self.session, "action": action, **options}
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=15)
            try:
                conn.request("POST", "/api/compaction", json.dumps(body),
                             {"X-Chorastra-Token": server.token, "Origin": f"http://127.0.0.1:{port}",
                              "Content-Type": "application/json"})
                response = conn.getresponse()
                return response.status, json.loads(response.read())
            finally:
                conn.close()

        return request

    def ask(self, prompt):
        with patch.dict(os.environ, {"CHORASTRA_HOME": str(self.home)}), redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            status = cli.main(["ask", "-p", "fake-a", "--project", self.project, "--session", self.session, prompt])
        self.assertEqual(status, 0)
        row = self.store.query("SELECT meta FROM tasks WHERE objective = ? ORDER BY created_at DESC LIMIT 1", (prompt,))[0]
        return json.loads(row["meta"])

    def test_preview_generate_apply_next_question_and_restore(self):
        self.seed()
        request = self.api()
        fake = adapters.Fake("fake-summary")
        with patch("chorastra.adapters.registry", return_value={fake.name: fake}):
            code, preview = request("preview")
            self.assertEqual(code, 200, preview)
            self.assertIsNone(preview["active"])
            self.assertEqual(self.store.query("SELECT id FROM tasks WHERE kind='compaction'"), [])
            option = preview["options"][0]
            self.assertGreater(option["savings"]["saved"], 0)
            self.assertFalse(option["cost"]["commercial"])
            self.assertEqual(request("generate", ticket=option["ticket"])[0], 400)
            self.assertEqual(self.store.query("SELECT id FROM tasks WHERE kind='compaction'"), [])
            code, draft = request("generate", ticket=option["ticket"], confirm=True)
            self.assertEqual(code, 200, draft)
            self.assertGreater(draft["savings"]["saved"], 0)
            self.assertEqual(request("generate", ticket=option["ticket"], confirm=True)[0], 400)
            self.assertIsNone(chat_compaction.active(
                self.store, self.project, self.session, sessions.turnos_capas(self.store, self.project, self.session)))
            self.assertEqual(request("preview")[1]["draft"]["text"], draft["text"])
            self.assertEqual(request("apply", task=draft["task"], confirm=True)[0], 200)

        self.seed(n=1, label="FRESH TURN")
        follow = self.ask("Next sample question")
        self.assertIn(draft["text"], follow["prompt"])
        self.assertIn("FRESH TURN", follow["prompt"])
        self.assertNotIn("ARCHIVED DETAIL", follow["prompt"])
        self.assertGreater(follow["session_history"]["compaction"]["saved"], 0)
        self.assertEqual(self.store.query("SELECT simulated FROM attempts WHERE provider='fake-summary'"), [{"simulated": 1}])
        self.assertEqual(request("restore", confirm=True)[0], 200)
        original = self.ask("Question after restoring")
        self.assertIn("ARCHIVED DETAIL", original["prompt"])
        self.assertNotIn(draft["text"], original["prompt"])
        self.assertEqual(len(sessions.turns(self.store, self.project, self.session)), 6)

    def test_paid_preview_requires_confirmation_and_does_not_retry(self):
        self.seed()
        request = self.api()
        fake = adapters.Fake("fake-paid", "refusal", commercial=True)
        for language in ("en", "es"):
            with self.subTest(language=language), patch("chorastra.adapters.registry", return_value={fake.name: fake}):
                self.config_path.write_text(json.dumps({"language": language}), encoding="utf-8")
                code, preview = request("preview")
                self.assertEqual(code, 200, preview)
                self.assertEqual(len(preview["options"]), 1)
                option = preview["options"][0]
                self.assertTrue(option["cost"]["commercial"])
                self.assertGreater(option["cost"]["prompt"], 0)
                self.assertGreater(option["output"], 0)
                code, err = request("generate", ticket=option["ticket"], confirm="true")
                self.assertEqual(code, 400)
                self.assertEqual(err["error"], messages.catalog(language)["compact_confirm"])
                code, err = request("generate", ticket=option["ticket"], confirm=True)
                self.assertEqual(code, 400)
                self.assertEqual(err["error"], messages.catalog(language)["compact_failed"])
        self.assertEqual(self.store.query("SELECT simulated, status FROM attempts WHERE provider='fake-paid'"),
                         [{"simulated": 1, "status": "failed"}] * 2)
        self.assertEqual(self.store.query("SELECT task_id FROM chat_compaction"), [])

    def test_history_changes_invalidate_preview_and_paid_policy_checks_data(self):
        self.seed(data="work")
        request = self.api()
        fake = adapters.Fake("fake-summary")
        with patch("chorastra.adapters.registry", return_value={fake.name: fake}):
            preview = request("preview")[1]
            self.seed(n=1)
            code, err = request("generate", ticket=preview["options"][0]["ticket"], confirm=True)
        self.assertEqual(code, 400)
        self.assertEqual(err["error"], messages.catalog("en")["compact_stale"])
        self.assertEqual(self.store.query("SELECT id FROM tasks WHERE kind='compaction'"), [])
        cfg = {**self.cfg, "allow_commercial": True, "providers": {"codex": {"enabled": True, "data": ["synthetic"]}}}
        with self.assertRaises(PolicyError):
            chat_compaction.check_destination(cfg, adapters.Codex(), ["synthetic", "work"])

    def test_ordinary_history_no_longer_calls_a_model(self):
        self.seed(n=9)
        with patch("chorastra.sessions.resumidor_local", side_effect=AssertionError("implicit call")) as summarizer:
            package = sessions.paquete_sesion(self.store, self.cfg, self.home, self.project, self.session, "Example")
        summarizer.assert_not_called()
        self.assertTrue(package["resumen"])
        self.assertEqual(package["resumen"]["source"], "extractivo")
