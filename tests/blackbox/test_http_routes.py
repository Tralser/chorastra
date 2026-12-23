"""Black-box coverage of every HTTP route: each test checks the effect, not only the status code.

`ROUTES` is the public contract. A new implementation of the server passes when this file passes unchanged.
"""
from __future__ import annotations

import base64
import json
import tempfile
import time
import unittest
from pathlib import Path
from urllib.parse import urlencode

from ._harness import MockOllamaServer, http_json, http_request, init_git_repo, start_ui_server

ROUTES = {
    "GET": """/api/changes /api/undo /api/agent/stream /api/ask/stream /api/commands /api/dirs /api/mentions /api/state
        /api/events /api/sessions /api/project /api/templates /api/ficha /api/provider-setup /api/project-init
        /api/settings /api/search /api/project-bundle/preview /api/project-bundle /api/export /api/session /api/health
        /api/metrics /api/compare /api/duel /api/similar /api/today /api/backup /api/task/T-0""".split(),
    "POST": """/api/context /api/ficha /api/compaction /api/project /api/templates /api/chat /api/settings
        /api/model-preference /api/project-init /api/provider-setup /api/fork /api/ask /api/later /api/today /api/backup /api/agent /api/run
        /api/approve-plan /api/plan/edit /api/apply /api/undo /api/pruebas /api/checks /api/app-restart /api/discard
        /api/memory /api/cancel /api/verdict /api/image /api/attach /api/project-bundle/import""".split(),
}
MODEL, RIVAL = "bb-local", "bb-rival"
PNG = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==")
PATCH = "app.py\n<<<<<<< SEARCH\n    return 'hi'\n=======\n    return 'hello'\n>>>>>>> REPLACE\n"


def reply(prompt: str) -> str:
    """Answer like a small local model: a plan, an edit, or plain text."""
    if "Return only a work plan" in prompt:
        return (f"STEP 1 | {MODEL} | edit | Change the greeting in app.py\n"
                f"STEP 2 | {MODEL} | text | Explain the greeting in app.py\nRISKS: none")
    if "<<<<<<< SEARCH" in prompt:
        return PATCH
    return "Plain answer about orbits.\nMEMORIA(decision): Keep greetings short"


class HttpRoutesTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.tmp.cleanup)
        cls.home = Path(cls.tmp.name) / "home"
        cls.home.mkdir()
        cls.ollama = MockOllamaServer(reply).__enter__()
        cls.addClassCleanup(cls.ollama.__exit__)
        (cls.home / "config.json").write_text(json.dumps({
            "language": "en", "allow_commercial": False, "auto_commercial": False,
            "local_models": [{"name": MODEL, "url": cls.ollama.url, "model": "bb-model:1b", "style": "ollama",
                              "vision": False},
                             {"name": RIVAL, "url": cls.ollama.url, "model": "bb-rival:1b", "style": "ollama",
                              "vision": False}],
        }), encoding="utf-8")
        cls.proc, cls.url, _, cls.token = start_ui_server(cls.home)
        cls.addClassCleanup(cls._stop)

    @classmethod
    def _stop(cls):
        cls.proc.terminate()
        cls.proc.wait(timeout=10)
        cls.proc.stdout.close()
        cls.proc.stderr.close()

    def get(self, route: str, expect: int = 200, **query):
        code, body = http_json(self.url, route + ("?" + urlencode(query) if query else ""), token=self.token, timeout=30)
        self.assertEqual(code, expect, (route, body))
        return body

    def post(self, route: str, expect: int = 200, **body):
        code, answer = http_json(self.url, route, method="POST", token=self.token, body=body, timeout=60)
        self.assertEqual(code, expect, (route, answer))
        return answer

    def wait(self, condition, what: str):
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            found = condition()
            if found:
                return found
            time.sleep(0.2)
        self.fail(f"timed out waiting for {what}")

    def finished(self, objective: str, kind: str) -> dict:
        def look():
            rows = [t for t in self.get("/api/state")["tasks"] if t["kind"] == kind and objective in t["objective"]]
            return rows[0] if rows and rows[0]["status"] in ("completed", "failed", "partial") else None
        task = self.wait(look, f"{kind}: {objective}")
        self.assertEqual(task["status"], "completed", task)
        return task

    def ask(self, prompt: str, session: str, project: str = "web", **extra) -> dict:
        self.post("/api/ask", 202, prompt=prompt, project=project, session=session, data="personal",
                  **{"providers": [MODEL], **extra})
        return self.finished(prompt, "council" if len(extra.get("providers", [])) > 1 else "ask")

    def repo(self, name: str) -> Path:
        folder = Path(self.tmp.name) / name
        init_git_repo(folder, {"app.py": "def greet():\n    return 'hi'\n", "README.md": "# Demo\n"})
        return folder

    def agent(self, name: str) -> tuple[Path, str]:
        folder = self.repo(name)
        self.post("/api/settings", project="general", modo="edicion")
        self.post("/api/agent", 202, folder=str(folder), task=f"Change the greeting of {name}", provider=MODEL)
        return folder, self.finished(f"greeting of {name}", "agent")["id"]

    def test_every_route_needs_the_token_and_rejects_bad_input_without_crashing(self):
        for method, paths in ROUTES.items():
            for path in paths:
                with self.subTest(method=method, path=path):
                    body = {} if method == "POST" else None
                    code, _ = http_json(self.url, path, method=method, body=body)
                    self.assertEqual(code, 403)
                    if path in ("/api/provider-setup", "/api/cancel", "/api/health"):
                        continue
                    code, answer = http_json(self.url, path, method=method, body=body, token=self.token, timeout=30)
                    self.assertLess(code, 500, answer)
                    self.assertIsNotNone(answer)
        self.get("/api/nope", 404)
        self.post("/api/nope", 404)

    def test_chat_stream_session_search_export_and_verdict(self):
        task = self.ask("Tell me about orbits", "s1")
        stream = self.get("/api/ask/stream", task=task["id"])
        self.assertIn("orbits", json.dumps(stream))
        detail = self.get(f"/api/task/{task['id']}")
        self.assertIn("Plain answer", detail["attempts"][0]["output"])
        turn = self.get("/api/session", project="web", session="s1")[0]
        self.assertEqual((turn["id"], turn["attempts"][0]["provider"]), (task["id"], MODEL))
        self.assertTrue(any(task["id"] == e["task_id"] for e in self.get("/api/events", since=0)))
        self.assertIn("s1", json.dumps(self.get("/api/search", q="orbits", project="web")))
        code, raw, headers = http_request(self.url, "/api/export?project=web&session=s1", token=self.token)
        self.assertEqual((code, headers["content-type"].split(";")[0]), (200, "text/markdown"))
        self.assertIn(b"Tell me about orbits", raw)
        self.post("/api/verdict", task=task["id"], value="accepted")
        self.assertEqual(self.get(f"/api/task/{task['id']}")["task"]["meta"]["verdict"], "aceptada")
        self.post("/api/verdict", 400, task=task["id"], value="maybe")
        self.assertEqual(self.get("/api/metrics", days=7).keys() >= {"days"}, True)
        self.get("/api/metrics", 400, days="soon")

    def test_council_compare_and_cancel(self):
        self.post("/api/ask", 202, prompt="Compare two views", project="web", session="council", data="personal",
                  providers=["fake-a", "fake-b"])
        task = self.finished("Compare two views", "council")
        self.assertEqual(len(self.get(f"/api/task/{task['id']}")["attempts"]), 2)
        self.assertTrue(self.get("/api/compare", task=task["id"]))
        self.get("/api/compare", 404, task="T-0")
        self.post("/api/cancel", 400, task="nonsense")

    def test_chat_titles_pins_trash_and_forks(self):
        task = self.ask("First question", "s2")
        self.post("/api/chat", project="web", session="s2", title="My chat", pinned=True)
        row = next(r for r in self.get("/api/sessions") if r["session"] == "s2")
        self.assertEqual((row["title"], row["pinned"]), ("My chat", True))
        self.post("/api/chat", 400, project="web", session="s2")
        branch = self.post("/api/fork", project="web", session="s2", task=task["id"], include=True)
        self.assertIn(task["id"], json.dumps(self.get("/api/session", project="web", session=branch["session"])))

    def test_agent_changes_checks_apply_undo_and_discard(self):
        folder, tid = self.agent("one")
        diff = self.get("/api/changes", task=tid)
        self.assertIn("hello", json.dumps(diff))
        self.assertIn("return 'hi'", (folder / "app.py").read_text(encoding="utf-8"))
        self.assertFalse(self.get("/api/agent/stream", task=tid, offset=0)["live"])
        self.post("/api/settings", project="general", pruebas=["git", "--version"], pruebas_timeout_s=30)
        self.assertTrue(self.post("/api/pruebas", task=tid, scope="copia"))
        self.post("/api/pruebas", 400, task=tid, scope="elsewhere")
        self.assertTrue(self.post("/api/checks", project="general", repo=str(folder)))
        self.post("/api/apply", task=tid, selection={"app.py": None})
        self.assertIn("return 'hello'", (folder / "app.py").read_text(encoding="utf-8"))
        self.assertTrue(self.get("/api/undo", task=tid)["task"])
        self.post("/api/undo", 400, task=tid)
        self.post("/api/undo", task=tid, confirm=True)
        self.assertIn("return 'hi'", (folder / "app.py").read_text(encoding="utf-8"))

        _, other = self.agent("two")
        self.assertTrue(self.post("/api/discard", task=other)["discarded"])
        self.get("/api/changes", 404, task="T-0")

    def test_a_safety_copy_can_be_made_and_restored(self):
        name = self.post("/api/backup", action="now")["name"]
        self.assertIn(name, [c["name"] for c in self.get("/api/backup")])
        self.post("/api/backup", 400, action="restore", name=name)                # it has to be confirmed
        undo = self.post("/api/backup", action="restore", name=name, confirm=True)["undo"]
        self.assertIn(undo, [c["name"] for c in self.get("/api/backup")])
        self.post("/api/backup", 400, action="delete")
        self.assertEqual(len(self.get("/api/today")["days"]), 14)
        self.post("/api/today", 400, dismiss="all")

    def test_duel_runs_both_agents_tests_them_and_suggests_one(self):
        folder = self.repo("duel")
        self.post("/api/settings", project="arena", pruebas=["git", "--version"], pruebas_timeout_s=30)
        args = {"folder": str(folder), "task": "Change the greeting in a duel", "provider": [MODEL, RIVAL],
                "project": "arena", "session": "d1"}
        self.assertTrue(self.post("/api/run", id="duel", args=args)["confirm"])
        self.post("/api/run", 202, id="duel", args=args, confirm=True)

        def ended():
            turns = self.get("/api/session", project="arena", session="d1")
            done = [t for t in turns if t["status"] == "completed" and (t["orq"]["pruebas"] or {}).get("copia")]
            return done if len(done) == 2 else None
        turns = self.wait(ended, "both agents")
        duel = turns[0]["orq"]["duel"]
        self.assertEqual({t["orq"]["duel"] for t in turns}, {duel})
        result = self.get("/api/duel", id=duel, project="arena")
        self.assertEqual({r["provider"] for r in result["rows"]}, {MODEL, RIVAL})
        self.assertTrue(all(r["tests"] and r["files"] == 1 for r in result["rows"]), result)
        self.assertIn(result["suggested"], [t["id"] for t in turns])
        self.assertIn("return 'hi'", (folder / "app.py").read_text(encoding="utf-8"))      # only the copies changed
        winner = next(r for r in result["rows"] if r["provider"] == RIVAL)
        self.post("/api/verdict", task=winner["task"], value="accepted")
        self.assertEqual(self.get("/api/duel", id=duel, project="arena")["record"], {RIVAL: 1})
        self.get("/api/duel", 404, id="D-0")

    def test_send_later_waits_sends_once_and_can_be_cancelled(self):
        body = {"prompt": "Say this later", "providers": [MODEL], "data": "personal", "project": "web", "session": "late"}
        later = {"action": "add", "project": "web", "session": "late", "kind": "ask", "body": body}
        kept = self.post("/api/later", **later, when={"at": time.time() + 3600})
        gone = self.post("/api/later", **later, when={"at": time.time() + 7200})
        self.assertEqual([x["id"] for x in self.get("/api/state")["later"]], [kept["id"], gone["id"]])
        self.post("/api/later", action="cancel", id=gone["id"])
        self.post("/api/later", 404, action="cancel", id=gone["id"])
        self.post("/api/later", action="now", id=kept["id"])
        self.finished("Say this later", "ask")
        self.assertEqual(self.get("/api/state")["later"], [])
        self.post("/api/later", 404, action="now", id=kept["id"])
        self.post("/api/later", 400, **later, when={"at": time.time() - 3600})
        self.post("/api/later", 400, **later, when={"provider": MODEL})
        self.post("/api/later", 400, **{**later, "kind": "apply"}, when={"at": time.time() + 60})

    def test_plan_edit_and_approval_run_the_steps(self):
        folder = self.repo("planned")
        self.post("/api/settings", project="plans", modo="edicion")
        args = {"objetivo": "Improve the greeting", "project": "plans", "session": "p1",
                "cadena": [MODEL], "ejecutores": [MODEL]}
        self.assertTrue(self.post("/api/run", id="plan", args=args)["confirm"])
        self.post("/api/run", 202, id="plan", args=args, confirm=True)
        plan = self.finished("Improve the greeting", "plan")
        edited = self.post("/api/plan/edit", task=plan["id"], step=1, text="Change the greeting to hello in app.py")
        self.assertEqual(edited["text"], "Change the greeting to hello in app.py")
        self.post("/api/plan/edit", 404, task=plan["id"], step=7, text="nothing")
        run = {"tarea": plan["id"], "folder": str(folder)}
        self.assertTrue(self.post("/api/run", id="plan-run", args=run)["confirm"])
        self.post("/api/run", 202, id="plan-run", args=run, confirm=True)

        def results():
            turn = next(t for t in self.get("/api/session", project="plans", session="p1") if t["id"] == plan["id"])
            return len(turn["orq"].get("step_results") or []) == 2
        self.wait(results, "both plan steps")
        step = self.finished("Change the greeting to hello", "agent")
        self.assertIn("hello", json.dumps(self.get("/api/changes", task=step["id"])))
        self.post("/api/approve-plan", 400, task="nonsense")
        self.post("/api/plan/edit", 409, task=plan["id"], step=1, text="too late")

    def test_context_preview_and_compaction_guards(self):
        self.ask("Context question", "ctx")
        view = self.post("/api/context", project="web", session="ctx", prompt="hello", mode="chat", providers=[MODEL])
        self.assertEqual({b["key"] for b in view["breakdown"]},
                         {"instructions", "memory", "knowledge", "history", "files", "prompt"})
        less = self.post("/api/context", project="web", session="ctx", prompt="hello", mode="chat", exclude=["history"])
        self.assertLess(less["chars"], view["chars"])
        self.post("/api/context", 400, project="web", prompt="hello", mode="dance")
        self.post("/api/compaction", 400, action="apply", project="web", session="ctx", task="T-0")

    def test_project_brief_settings_and_model_preference(self):
        self.post("/api/project", project="cfg", instrucciones="Be brief.")
        text = "".join(f"## {name}\n{body}\n\n" for name, body in (
            ("Goal", "Ship it"), ("Decisions", ""), ("Done", ""), ("Pending", ""), ("Key files", ""), ("Rules", "")))
        self.post("/api/ficha", project="cfg", texto=text, anterior="")
        self.assertIn("Ship it", self.get("/api/project", project="cfg")["ficha"])
        self.post("/api/ficha", 409, project="cfg", texto=text, anterior="stale content")
        self.get("/api/ficha", 400, project="cfg", version="../escape")
        saved = self.post("/api/settings", project="cfg", modo="plan", cadena=[MODEL], ejecutores=[MODEL])
        self.assertIn(MODEL, json.dumps(saved))
        self.assertEqual(self.get("/api/settings", project="cfg"), saved)
        self.post("/api/settings", 400, project="cfg", modo="anything")
        self.assertTrue(self.post("/api/model-preference", project="cfg", mode="chat",
                                  selection={"providers": [MODEL]})["saved"])
        self.post("/api/model-preference", 400, project="cfg", mode="chat", selection={"providers": ["ghost"]})

    def test_templates(self):
        self.post("/api/templates", action="save", project="tpl", name="review", body="Review {{file}} carefully")
        row = next(t for t in self.get("/api/templates", project="tpl") if t["name"] == "review")
        self.assertEqual(row["fields"], ["file"])
        out = self.post("/api/templates", action="expand", project="tpl", name="review", values={"file": "app.py"})
        self.assertEqual(out["prompt"], "Review app.py carefully")
        self.post("/api/templates", action="remove", project="tpl", name="review")
        self.assertNotIn("review", [t["name"] for t in self.get("/api/templates", project="tpl")])
        self.post("/api/templates", 400, action="dance", project="tpl")

    def test_memory_proposals_notes_and_budget(self):
        self.ask("Something to remember", "mem", project="mem")
        pending = self.wait(lambda: [p for p in self.get("/api/health")["pending"] if p["project"] == "mem"], "a proposal")
        self.post("/api/memory", action="accept", id=pending[0]["id"])
        self.assertFalse([p for p in self.get("/api/health")["pending"] if p["id"] == pending[0]["id"]])
        self.post("/api/memory", action="add", project="mem", kind="decision", text="Use short names")
        view = self.post("/api/context", project="mem", session="mem", prompt="names", mode="chat")
        self.assertGreater(next(b for b in view["breakdown"] if b["key"] == "memory")["chars"], 0)
        self.assertEqual(self.post("/api/memory", action="budget", project="mem", memory_budget=900)["memory_budget"], 900)
        self.post("/api/memory", 400, action="budget", project="mem", memory_budget=5)

    def test_attachments_images_and_mentions(self):
        code, raw, _ = http_request(self.url, "/api/attach?project=files", method="POST", token=self.token,
                                    body=b"alpha beta", headers={"X-Nombre": "notes.txt"})
        self.assertEqual(code, 200, raw)
        self.assertIn("notes.txt", json.dumps(self.get("/api/project", project="files")["conocimiento"]))
        code, raw, _ = http_request(self.url, "/api/image", method="POST", token=self.token, body=PNG)
        self.assertEqual((code, json.loads(raw)["mime"]), (200, "image/png"))
        code, _, _ = http_request(self.url, "/api/image", method="POST", token=self.token, body=b"not an image")
        self.assertEqual(code, 400)
        found = self.get("/api/mentions", repo=str(self.repo("mention")), q="@app")
        self.assertTrue(found["has_repo"])
        self.assertIn("app.py", json.dumps(found["items"]))

    def test_setup_folders_commands_and_project_init(self):
        self.assertTrue(self.get("/api/commands"))
        folder = self.repo("fresh")
        self.assertIn("fresh", json.dumps(self.get("/api/dirs", path=str(folder.parent))))
        self.assertTrue(self.get("/api/project-init", path=str(folder)))
        self.post("/api/project-init", 400, path=str(folder), approved=["nothing-like-this"])
        self.assertEqual(self.get("/api/provider-setup")["language"], "en")
        self.post("/api/provider-setup", action="language", language="es")
        self.assertEqual(self.get("/api/provider-setup")["language"], "es")
        self.post("/api/provider-setup", action="language", language="en")
        self.post("/api/app-restart", 400, confirm=True)
        code, page, _ = http_request(self.url, "/")
        self.assertEqual(code, 200)
        self.assertIn(b"Chorastra", page)


if __name__ == "__main__":
    unittest.main()
