"""Exercise the public CLI and HTTP app with isolated, simulated providers."""
from __future__ import annotations

import http.client
import json
import os
from dataclasses import replace
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
HELPER = Path(__file__).resolve()
CLI = [sys.executable, "-B", "-m", "chorastra"]


def simulated_registry(_config=None):
    from chorastra.adapters import Fake

    return {
        "quota-demo": Fake("quota-demo", "ratelimit"),
        "refusal-demo": Fake("refusal-demo", "refusal"),
        "plan-demo": Fake("plan-demo", "plan"),
        "fake": Fake(),
    }


def simulated_edit():
    """Use the fake provider's response after making edits in its temporary work copy."""
    work_root = (Path(os.environ["CHORASTRA_HOME"]) / "work").resolve()
    cwd = Path.cwd().resolve()
    if cwd == work_root or not cwd.is_relative_to(work_root):
        raise RuntimeError("The edit fixture needs a Chorastra work copy.")
    for name in ("restore.txt", "keep.txt"):
        (cwd / name).write_bytes(b"Simulated edit\n")
    sys.path.insert(0, str(ROOT))
    from chorastra import fake

    return fake.main("ok")


def simulated_cli(argv):
    """Replace only provider selection, leaving the public entry point and runner intact."""
    sys.path.insert(0, str(ROOT))
    from chorastra import adapters, agent, cli, permissions

    class SimulatedAgent(adapters.Fake):
        def __init__(self):
            super().__init__("codex")

        def spec(self, prompt, model, *, cwd, effort=None, modo, herramientas=None):
            self.behavior = "ok" if permissions.writes(modo) else "plan"
            spec = super().spec(prompt, model)
            if permissions.writes(modo):
                spec = replace(spec, argv=[sys.executable, "-B", str(HELPER), "--simulated-edit"])
            return replace(spec, cwd=cwd)

    with (
        patch.object(adapters, "registry", simulated_registry),
        patch.object(agent, "AGENTS", {"codex": SimulatedAgent}),
    ):
        return cli.main(argv)


class WorkflowChecks:
    """The same assertions run against both interfaces."""

    def setUp(self):
        tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.home = tmp / "state"
        self.home.mkdir()
        self.folder = tmp / "project with spaces"
        self.folder.mkdir()
        (self.home / "config.json").write_text(json.dumps({
            "language": "en",
            "timeout_s": 5,
            "allow_commercial": False,
            "providers": {"codex": {"enabled": True, "data": ["synthetic"]}},
        }), encoding="utf-8")
        from chorastra.store import Store

        self.store = Store(self.home / "chorastra.db")

        native_popen = subprocess.Popen

        def launch(argv, *args, **kwargs):
            # Let the real HTTP launcher and sync commands spawn the test CLI,
            # which in turn runs the real runner and chorastra.fake subprocesses.
            if isinstance(argv, list) and argv[:4] == CLI:
                argv = [sys.executable, "-B", str(HELPER), "--simulated-cli", *argv[4:]]
            return native_popen(argv, *args, **kwargs)

        self.enterContext(patch.object(subprocess, "Popen", launch))

    def cli(self, *args, code=0):
        result = subprocess.run(
            [*CLI, "--plain", *args], cwd=ROOT, capture_output=True,
            encoding="utf-8", timeout=30,
            env={**os.environ, "CHORASTRA_HOME": str(self.home), "PYTHONUTF8": "1"},
        )
        self.assertEqual(result.returncode, code, result.stdout + result.stderr)
        return result.stdout

    def tasks(self, kind):
        return self.store.query("SELECT id FROM tasks WHERE kind = ? ORDER BY rowid", (kind,))

    def task(self, kind):
        rows = self.tasks(kind)
        self.assertEqual(len(rows), 1, rows)
        task, attempts = self.store.task(rows[0]["id"])
        self.assertTrue(attempts)
        self.assertTrue(all(row["simulated"] for row in attempts))
        return task["id"], json.loads(task["meta"]), attempts

    def test_edit_review_apply_and_safe_undo(self):
        for name in ("restore.txt", "keep.txt"):
            (self.folder / name).write_bytes(b"Original\n")
        self.run_agent("edit")
        tid, _, attempts = self.task("agent")
        self.assertEqual(attempts[0]["status"], "succeeded")
        self.assertTrue(all((self.folder / name).read_bytes() == b"Original\n"
                            for name in ("restore.txt", "keep.txt")))

        files = self.changes(tid)
        self.assertEqual({(item["path"], item["plus"], item["minus"]) for item in files},
                         {("restore.txt", 1, 1), ("keep.txt", 1, 1)})
        self.apply(tid)
        for name in ("restore.txt", "keep.txt"):
            self.assertEqual((self.folder / name).read_bytes(), b"Simulated edit\n")

        (self.folder / "keep.txt").write_bytes(b"User revision after apply\n")
        self.assertEqual(self.undo_preview(tid)["conflicts"][0]["path"], "keep.txt")
        undone = self.undo(tid)
        self.assertEqual(undone["reverted"], ["restore.txt"])
        self.assertEqual([item["path"] for item in undone["conflicts"]], ["keep.txt"])
        self.assertEqual((self.folder / "restore.txt").read_bytes(), b"Original\n")
        self.assertEqual((self.folder / "keep.txt").read_bytes(), b"User revision after apply\n")

    def test_council_compare_and_verdict(self):
        self.ask_council()
        tid, _, attempts = self.task("council")
        self.assertEqual({row["provider"] for row in attempts}, {"fake-left", "fake-right"})
        self.assertTrue(all(row["status"] == "succeeded" and row["output"] for row in attempts))
        compare = self.compare(tid)
        self.assertEqual(compare["task"], tid)
        self.assertEqual({item["attempt"] for item in compare["respuestas"]}, {row["id"] for row in attempts})
        self.assertEqual(len(compare["pares"]), 1)
        self.verdict(tid)
        _, meta, after = self.task("council")
        self.assertEqual((meta["verdict"], meta["verdict_by"]), ("aceptada", "humano"))
        self.assertEqual(after, attempts)
        self.assertEqual(self.store.query("SELECT COUNT(*) AS count FROM tasks")[0]["count"], 1)

    def test_plan_hands_off_after_limit_and_waits_for_approval(self):
        self.make_plan("quota-demo")
        tid, meta, attempts = self.task("plan")
        self.assertEqual([(a["provider"], a["status"]) for a in attempts],
                         [("quota-demo", "rate_limited"), ("plan-demo", "succeeded")])
        first, second = attempts
        self.assertEqual(first["superseded_by"], second["id"])
        self.assertEqual(first["prompt_sha"], second["prompt_sha"])
        self.assertEqual(meta["orquestacion"]["relevos"][0]["a"], "plan-demo")
        self.assertEqual(meta["plan"]["steps"][0]["task"], meta["plan"]["pasos"][0]["tarea"])
        self.assertEqual(meta["plan"]["steps"][0]["executor"], "fake")
        self.preview_plan(tid)
        self.assertEqual(self.tasks("ask"), [])

        self.approve_plan(tid)
        _, _, run = self.task("ask")
        self.assertEqual((run[0]["provider"], run[0]["status"]), ("fake", "succeeded"))
        self.assertIs(self.task("plan")[1]["ejecutado"], True)

    def test_plan_does_not_handoff_after_policy_refusal(self):
        self.make_plan("refusal-demo")
        _, meta, attempts = self.task("plan")
        self.assertEqual(len(attempts), 1)
        self.assertEqual(attempts[0]["error_class"], "policy_refusal")
        self.assertEqual(meta["orquestacion"]["relevos"], [])
        self.assertNotIn("plan", meta)
        self.assertEqual(self.tasks("ask"), [])

    def test_agent_plan_approval_starts_a_separate_edit(self):
        self.run_agent("plan")
        tid, meta, attempts = self.task("agent")
        self.assertTrue(attempts[0]["output"])
        self.assertEqual(self.changes(tid), [])
        self.approve_agent_plan(tid)
        new_ids = [row["id"] for row in self.tasks("agent") if row["id"] != tid]
        self.assertEqual(len(new_ids), 1)
        edited, runs = self.store.task(new_ids[0])
        self.assertEqual((runs[0]["status"], runs[0]["simulated"]), ("succeeded", 1))
        self.assertEqual(meta["mode"], "plan")
        self.assertEqual(json.loads(edited["meta"])["mode"], "edit")
        self.assertIn(attempts[0]["output"], edited["objective"])
        self.assertTrue(json.loads(self.store.task(tid)[0]["meta"])["discarded"])
        self.assertFalse(Path(meta["workcopy"]["work"]).exists())
        self.assertEqual({item["path"] for item in self.changes(edited["id"])}, {"restore.txt", "keep.txt"})
        self.assertEqual(list(self.folder.iterdir()), [])


class TestCliWorkflows(WorkflowChecks, unittest.TestCase):
    def run_agent(self, mode):
        self.cli("agent", str(self.folder), "Update the sample project.", "-p", "codex",
                 "--mode", mode, "--data", "synthetic")

    def changes(self, tid):
        return json.loads(self.cli("changes", tid, "--json"))

    def apply(self, tid):
        self.cli("apply", tid, "--yes")

    def undo_preview(self, tid):
        return json.loads(self.cli("undo", tid, "--json", code=3))

    def undo(self, tid):
        return json.loads(self.cli("undo", tid, "--json", "--yes", code=1))

    def ask_council(self):
        self.cli("ask", "Describe the sample workflow.", "-p", "fake-left", "-p", "fake-right",
                 "--data", "synthetic")

    def compare(self, tid):
        return json.loads(self.cli("follow", tid, "--op", "compare", "--json"))

    def verdict(self, tid):
        self.cli("verdict", tid, "accepted")

    def make_plan(self, first):
        self.cli("plan", "Plan the sample workflow.", "--chain", f"{first},plan-demo",
                 "--executors", "fake", "--data", "synthetic", code=2 if first == "refusal-demo" else 0)

    def preview_plan(self, tid):
        self.cli("plan", "run", tid, code=3)

    def approve_plan(self, tid):
        self.cli("plan", "run", tid, "--yes", "--skip-invalid")

    def approve_agent_plan(self, tid):
        self.cli("approve-plan", tid)


class TestHttpWorkflows(WorkflowChecks, unittest.TestCase):
    def setUp(self):
        super().setUp()
        from chorastra import adapters, ui

        self.enterContext(patch.object(adapters, "registry", simulated_registry))
        self.server, _ = ui.make_server(0, self.home)
        self.port = self.server.server_address[1]
        self.origin = f"http://127.0.0.1:{self.port}"
        thread = threading.Thread(target=self.server.serve_forever, kwargs={"poll_interval": 0.02}, daemon=True)
        thread.start()

        def close_server():
            self.server.shutdown()
            self.server.server_close()
            thread.join()
            for child in self.server.children:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=2)

        self.addCleanup(close_server)

    def request(self, path, body=None, *, status=200, foreign=False):
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=8)
        try:
            headers = {"X-Chorastra-Token": self.server.token,
                       "Origin": "https://example.invalid" if foreign else self.origin}
            if body is not None:
                headers["Content-Type"] = "application/json"
            connection.request("POST" if body is not None else "GET", path,
                                    None if body is None else json.dumps(body), headers)
            response = connection.getresponse()
            data = json.loads(response.read())
            self.assertIn(response.status, status if isinstance(status, tuple) else (status,), data)
            return data
        finally:
            connection.close()

    def launch(self, path, body, *, rejected=False):
        data = self.request(path, body, status=(400, 202) if rejected else 202)
        self.assertEqual(len(self.server.children), 1, data)
        for child in self.server.children:
            try:
                rc = child.wait(timeout=8)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait(timeout=2)
                raise
            if rc != (2 if rejected else 0):
                parts = []
                for path in sorted(self.home.glob("ui-ask*.log")):
                    if path.is_file():
                        parts.append(f"--- {path.name} ---\n{path.read_text(encoding='utf-8', errors='replace')}")
                log = "\n".join(parts)
                self.fail(f"Unexpected child exit {rc}: {data}\n{log}")
        self.server.children.clear()

    def run_agent(self, mode):
        from chorastra import permissions

        permissions.set_(self.home, "general", modo="edicion" if mode == "edit" else "plan")
        body = {"folder": str(self.folder), "task": "Update the sample project.",
                "provider": "codex", "data": "synthetic"}
        self.request("/api/agent", body, status=403, foreign=True)
        self.assertEqual(self.tasks("agent"), [])
        self.launch("/api/agent", body)

    def changes(self, tid):
        return self.request(f"/api/changes?task={tid}")["files"]

    def apply(self, tid):
        self.request("/api/apply", {"task": tid, "selection": {"restore.txt": None, "keep.txt": None}})

    def undo_preview(self, tid):
        return self.request(f"/api/undo?task={tid}")

    def undo(self, tid):
        body = {"task": tid, "confirm": True}
        self.request("/api/undo", body, status=403, foreign=True)
        self.assertEqual((self.folder / "restore.txt").read_bytes(), b"Simulated edit\n")
        return self.request("/api/undo", body)

    def ask_council(self):
        body = {"prompt": "Describe the sample workflow.", "providers": ["fake-left", "fake-right"],
                "data": "synthetic"}
        self.request("/api/ask", body, status=403, foreign=True)
        self.assertEqual(self.tasks("council"), [])
        self.launch("/api/ask", body)

    def compare(self, tid):
        path = f"/api/compare?task={tid}"
        self.request(path, status=403, foreign=True)
        return self.request(path)

    def verdict(self, tid):
        self.request("/api/verdict", {"task": tid, "value": "accepted"})

    def make_plan(self, first):
        body = {"id": "plan", "args": {"objetivo": "Plan the sample workflow.",
                                       "cadena": [first, "plan-demo"], "ejecutores": ["fake"],
                                       "data": "synthetic"}, "confirm": True}
        self.request("/api/run", body, status=403, foreign=True)
        self.assertEqual(self.tasks("plan"), [])
        self.launch("/api/run", body, rejected=first == "refusal-demo")

    def preview_plan(self, tid):
        data = self.request("/api/run", {"id": "plan-run", "args": {"tarea": tid}})
        self.assertIs(data["confirm"], True)
        self.assertIs(data.get("skip_invalid_required"), True)

    def approve_plan(self, tid):
        self.launch("/api/run", {"id": "plan-run", "args": {"tarea": tid, "skip_invalid": True}, "confirm": True})

    def approve_agent_plan(self, tid):
        self.launch("/api/approve-plan", {"task": tid})


if __name__ == "__main__":
    if sys.argv[1:2] == ["--simulated-cli"]:
        sys.exit(simulated_cli(sys.argv[2:]))
    if sys.argv[1:] == ["--simulated-edit"]:
        sys.exit(simulated_edit())
    unittest.main()
