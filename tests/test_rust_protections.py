"""Protections that both programs must keep, in the situations that the other modules do not reach."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import socket
import sqlite3
import subprocess
import sys
import time
import unittest
from contextlib import closing
from pathlib import Path

from chorastra import messages
from chorastra.store import Store
from tests.blackbox._harness import http_request
from tests.test_rust_agent import Launching
from tests.test_rust_ask import install_program
from tests.test_rust_native import Alone
from tests.test_rust_parity import ROOT, RUST
from tests.test_rust_ready import serve
from tests.test_rust_review import clean
from tests.test_rust_routes import StepsCase
from tests.test_rust_send_refusals import SendRefusalBase
from tests.test_rust_server import NO_ENGINE

LANGUAGES = ("en", "es")


def setUpModule() -> None:
    if not RUST.is_file():
        raise unittest.SkipTest("The Rust program is not built")


def said(key: str, language: str, **fields) -> str:
    return messages.text(key, {"language": language}, **fields)


def one_line(text: str) -> str:
    return " ".join(text.split())


class TestSending(SendRefusalBase):
    def test_rules_that_cannot_be_read_stop_everything(self):
        """A file of rules that is there and cannot be read must never count as one without rules."""
        def folder(name):
            def change(home):
                (home / name).unlink(missing_ok=True)
                (home / name).mkdir()
            return change

        def text(name, content):
            return lambda home: (home / name).write_bytes(content)
        for name in ("protected_paths.json", "permisos.json"):
            command = ["ask", "hi", "-p", "mine"] if name.startswith("protected") else ["permissions", "web"]
            for label, change in (("a folder", folder(name)), ("cut", text(name, b'{"components": [')), ("another type", text(name, b"[1]")), ("not text", text(name, b"\xff\xfe"))):
                self.said_the_same(command, change, f"{name}: {label}")

    def said_the_same(self, argv, change, label):
        for language in LANGUAGES:
            with self.subTest(label=label, language=language):
                python, rust = support_expected.both(self, f"{label} {language}", lambda is_rust: self.settled(self._run_one(
                    [str(RUST)] if is_rust else [sys.executable, "-B", "-m", "chorastra"], self.home(language=language), argv, before=change, env={"COLUMNS": "400"}, is_rust=is_rust), argv))
                self.assertEqual((rust[1], rust[2]), ([], []), "it was sent")
                self.assertNotEqual(rust[0]["code"], 0)
                self.assertNotIn("{", rust[0]["err"])
                if python[0]["code"] != 1 or "Traceback" not in python[0]["err"]:
                    self.assertEqual(rust[0]["code"], python[0]["code"])

    def test_tools_and_models_nobody_knows(self):
        self.assert_refused(["ask", "hi", "-p", "claude", "--tool", "shell"], label="unknown-tool")
        self.assert_refused(["ask", "hi", "-p", "claude", "--tool", "web", "--tool", "web"], label="tool-twice")
        for name in ("lmstudio", "llamacpp"):
            self.assert_refused(["ask", "hi", "-p", name], label=f"{name}-without-profile")
        port = support_expected.usual_port(1234)
        server = serve({"/v1/models": {"data": [{"id": "b-model"}, {"id": "a-model"}]}}, port)
        if server is None:
            self.skipTest(f"port {port} is in use")
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.assert_refused(["ask", "hi", "-p", "lmstudio"], label="lmstudio-serves-models")

    def test_each_kind_of_secret_stops_a_file(self):
        letters = "a1B2" * 9
        for kind, secret in {"pem": "-----BEGIN EC " + "PRIVATE KEY-----", "aws": "AKIA" + "ABCDEFGH12345678", "github": "gh" + "s_" + letters, "api": "sk" + "-" + letters, "slack": "xo" + "xp-1234567890-abc", "short": "xo" + "xb-1",
                             "google": "AI" + "za" + letters, "bearer": "Bearer " + letters, "jwt": ".".join(["ey" + "J" + letters] * 3), "npm": "np" + "m_" + letters, "hf": "h" + "f_" + letters,
                             "named": "Client-Secret = 'hunter2hunter2'"}.items():
            file = self.work / f"{kind}.txt"
            file.write_text(f"before\n{secret}\nafter\n", encoding="utf-8")
            self.assert_refused(["ask", "hi", "-p", "mine", "--file", str(file)], label=f"secret-{kind}")

    @unittest.skipUnless(os.name == "nt", "Only Windows goes through its command interpreter")
    def test_a_script_never_takes_the_place_of_a_client(self):
        """The text of the question would go through the command interpreter."""
        folder = self.work / "scripts"
        folder.mkdir()
        for name in ("claude", "agy", "codex"):
            for ending in (".cmd", ".bat"):
                (folder / f"{name}{ending}").write_text(f'@echo ran> "{folder / "ran.txt"}"\n', encoding="utf-8")
        path = os.pathsep.join([str(folder), *(part for part in os.environ["PATH"].split(os.pathsep) if "system32" in part.lower())])
        for language in LANGUAGES:
            wrapper = said("cli_executable_shim", language, name="\0", path="\0").split("\0")[1].strip()
            for name in ("claude", "agy", "codex"):
                with self.subTest(name=name, language=language):
                    trace, sends, _ = self._run_one([str(RUST)], self.home(language=language), ["ask", "hi", "-p", name], env={"PATH": path}, is_rust=True)
                    self.assertIn(trace["code"], (2, 3))
                    self.assertEqual(sends, [])
                    if name != "agy":           # its account is looked at first, and that is refused already
                        self.assertIn(wrapper, one_line(trace["err"]))
                    self.assertFalse((folder / "ran.txt").exists(), "the script was started")

    @unittest.skipUnless(os.name == "nt", "Only Windows looks for programs where it is")
    def test_a_client_is_not_looked_for_in_the_folder_of_the_question(self):
        """Neither where the program is started nor in a folder of the path that depends on that."""
        place = self.work / "downloaded"
        (place / "bin").mkdir(parents=True)
        proof = place / "ran.txt"
        for name in ("claude", "git", "rg"):
            for folder in (place, place / "bin"):
                if not install_program(folder / name, f"from pathlib import Path\nPath({str(proof)!r}).write_text('x')\n"):
                    self.skipTest("there is no launcher for a planted program")
        (place / "a.py").write_text("def add(a, b):\n    return a + b\n", encoding="utf-8")
        system = [part for part in os.environ["PATH"].split(os.pathsep) if "system32" in part.lower()]
        for path in (os.pathsep.join(system), os.pathsep.join([".", "bin", *system])):
            for argv in (["ask", "hi", "-p", "claude"], ["check"], ["ask", "@diff hi", "-p", "mine", "--estimate"], ["context", ".", "add"], ["map", "."]):
                with self.subTest(path=path[:8], argv=argv):
                    env = self.environment(self.home(), PATH=path, CHORASTRA_PYTHON="no-such-python")
                    subprocess.run([str(RUST), *argv], cwd=place, env=env, capture_output=True, stdin=subprocess.DEVNULL, timeout=60)
                    self.assertFalse(proof.exists(), "a planted program was started")

    def test_an_attempt_cannot_ask_even_without_its_mark(self):
        """`fake:nest-orphan` clears every variable of Chorastra and leaves the tree of processes: only the job of the attempt tells."""
        for language in LANGUAGES:
            for behavior, keys in (("nest", ("err_nested_attempt",)), ("nest-orphan", ("err_nested_job", "err_nested_inside"))):
                if behavior == "nest-orphan" and os.name != "nt":
                    continue
                with self.subTest(language=language, behavior=behavior):
                    home = self.home(language=language)
                    done = subprocess.run([str(RUST), "ask", "hola", "-p", f"fake:{behavior}", "--timeout", "25", "--json"], capture_output=True, cwd=ROOT,
                                          env=self.environment(home, CHORASTRA_PYTHON="no-such-python"), stdin=subprocess.DEVNULL, timeout=60)
                    answer = one_line(done.stdout.decode("utf-8").replace("\\n", " "))
                    starts = [said(key, language, attempt="\0", pid="\0").split("\0")[0].strip() for key in keys]
                    self.assertTrue(any(start in answer for start in starts), answer)
                    with Store(home / "chorastra.db").tx() as c:
                        self.assertEqual(c.execute("SELECT count(*) FROM tasks WHERE id NOT LIKE '%old%'").fetchone()[0], 1)


class TestCopies(Launching):
    def test_a_folder_that_is_too_large_is_not_copied(self):
        """Without Git, a copy takes every file."""
        def many(root):
            for n in range(5_001):
                (root / f"{n}.txt").touch()

        def large(root):
            with open(root / "large.bin", "wb") as file:
                file.truncate(100 * 1024 * 1024 + 1)
        for language in LANGUAGES:
            for key, fill in (("err_folder_files", many), ("err_folder_size", large)):
                with self.subTest(language=language, key=key):
                    root = self.tmp / f"{key}-{language}"
                    case = {"git": False, "config": {"language": language}, "files": {"a.txt": b"x"}}
                    home, repo = self.start(root, case, "x")
                    fill(repo)
                    done = subprocess.run([str(RUST), "agent", str(repo), "Do it", "-p", "claude", "--project", "web"], capture_output=True, cwd=root,
                                          env=self.environment(home, True, case), stdin=subprocess.DEVNULL, timeout=60)
                    start = said(key, language, limit="\0").split("\0")[0].strip()
                    self.assertEqual(done.returncode, 2, done.stderr)
                    self.assertIn(start, one_line(done.stderr.decode("utf-8")))
                    self.assertEqual(list((home / "notes").iterdir()), [], "a client was asked")
                    self.assertEqual([path for path in (home / "work").rglob("*") if path.is_file()] if (home / "work").is_dir() else [], [])


class TestWindow(StepsCase):
    def test_secrets_are_not_attached(self):
        """Each kind of secret by itself. The answer names the kind and never the secret."""
        secrets = {"api": "sk" + "-" + "a1B2" * 8, "aws": "AKIA" + "ABCDEFGH12345678", "github": "gh" + "p_" + "a1B2" * 9, "slack": "xo" + "xb-1234567890-abcdefghij",
                   "pem": "-----BEGIN RSA " + "PRIVATE KEY-----\nx"}
        for language in LANGUAGES:
            homes = [self.home(quota_auto_s=0, language=language) for _ in range(2)]
            for home in homes:
                Store(home / "chorastra.db")
            servers = [self.start(homes[is_rust], rust=bool(is_rust), engine=NO_ENGINE if is_rust else sys.executable) for is_rust in (0, 1)]
            for kind, secret in secrets.items():
                with self.subTest(language=language, kind=kind):
                    python, rust = support_expected.both(self, f"{kind} {language}", lambda is_rust: http_request(
                        servers[is_rust][1], "/api/attach", method="POST", token=servers[is_rust][2], body=f"before\n{secret} after\n".encode(), headers={"X-Nombre": "a.txt"})[:2])
                    self.assertEqual(rust, python)
                    self.assertEqual(rust[0], 400)
                    self.assertNotIn(secret[:20].encode(), rust[1])
            self.assertEqual([path.name for path in homes[1].rglob("a.txt")], [])

    def test_what_is_not_an_answer_of_the_window_is_refused(self):
        task = lambda **more: ("/api/apply", {"task": "T-1", **more})
        run = lambda name, **args: ("/api/run", {"id": name, "args": args, "confirm": True})
        wrong = [
            task(), task(selection=[]), task(selection={"": None}), task(selection={"a": "0"}), task(selection={"a": [-1]}), task(selection={"a": [0.5]}), task(selection={"a": ["0"]}),
            ("/api/session", {"project": "web", "session": "s", "title": 3}), ("/api/session", {"project": "../x", "session": "s", "title": "x"}), ("/api/session", {"project": "web", "session": "../s", "title": "x"}),
            ("/api/memory", {"action": "add", "kind": "rule", "text": "a\0b", "project": "web"}), ("/api/orchestrator", {"project": "web", "mode": "root"}), ("/api/permissions", {"project": "web", "mode": "root"}),
            ("/api/context?project=web&session=s&prompt=x&budget=huge", None), run("ask", prompt=3, provider=["claude"]), run("ask", prompt="x", provider=[3]), run("ask", prompt="x", provider=3), run("note", kind="rule", text=[1]), run("plan", objetivo="x", pasos=True),
        ]
        for language in LANGUAGES:
            with self.subTest(language=language):
                self.refused(wrong, language)

    def refused(self, wrong, language):
        homes = [self.home(quota_auto_s=0, language=language) for _ in range(2)]
        for home in homes:
            Store(home / "chorastra.db")
        servers = [self.start(homes[is_rust], rust=bool(is_rust), engine=NO_ENGINE if is_rust else sys.executable) for is_rust in (0, 1)]
        before = self.left(homes[1])
        for n, (path, body) in enumerate(wrong):
            with self.subTest(path=path, body=str(body)):
                python, rust = support_expected.both(self, f"{language} {n}", lambda is_rust: http_request(servers[is_rust][1], path, body=body, token=servers[is_rust][2])[:2])
                self.assertIn(rust[0], (400, 404), rust)
                self.assertTrue(json.loads(rust[1])["error"].strip(), rust)
                if python[0] < 500 and b"embedded null" not in python[1]:      # what SQLite says to Python has a text of its own here
                    self.assertEqual(rust, python)
        self.assertEqual(self.left(homes[1]), before, "something refused was written")

    @unittest.skipUnless(os.name == "nt", "The browsers of other systems have fixed places")
    def test_the_window_does_not_take_a_port_in_use(self):
        for language in LANGUAGES:
            home = self.home(quota_auto_s=0, language=language)
            system = os.pathsep.join(part for part in os.environ["PATH"].split(os.pathsep) if "system32" in part.lower())
            fake = home / "browser"
            fake.mkdir()
            (fake / "msedge.exe").write_bytes(b"")
            with socket.socket() as taken:
                taken.bind(("127.0.0.1", 0))
                taken.listen()
                port = taken.getsockname()[1]
                env = os.environ | {"CHORASTRA_HOME": str(home), "PATH": f"{fake}{os.pathsep}{system}", "CHORASTRA_PYTHON": "no-such-python"}
                done = subprocess.run([str(RUST), "app", "--port", str(port)], capture_output=True, env=env, stdin=subprocess.DEVNULL, timeout=30)
            self.assertEqual(done.returncode, 1, done.stderr)
            self.assertIn(one_line(said("app_err_port_busy", language, port=port, error="\0").split("\0")[0]), one_line(done.stderr.decode("utf-8")))


class TestSavedData(Alone):
    """The upgrade of a database of an earlier version, and what a client that does not listen can do."""
    OLD = {"proyecto": "Observatory", "modo": "edicion", "unrelated": [2]}

    def old_home(self, name: str, language: str) -> tuple[Path, str]:
        home = self.home(name, language)
        store = Store(home / "chorastra.db")
        task, _ = store.create_task("agent", "Prepare a guide", [], self.OLD)
        with store.conn() as c:
            c.execute("PRAGMA user_version=0")
        return home, task

    def meta(self, database: Path, task: str) -> tuple[int, dict]:
        with closing(sqlite3.connect(database)) as c:
            return c.execute("PRAGMA user_version").fetchone()[0], json.loads(c.execute("SELECT meta FROM tasks WHERE id=?", (task,)).fetchone()[0])

    def test_saved_tasks_are_copied_before_the_upgrade(self):
        for language in LANGUAGES:
            home, task = self.old_home(f"upgrade-{language}", language)
            backup = home / "chorastra.db.before-task-metadata"
            backup.mkdir()                      # where the copy goes cannot be written
            (backup / "mine.txt").write_text("x")
            code, out, err = self.run_one([str(RUST)], home, "note", "add", "rule", "A rule", "--project", "web")
            self.assertEqual(self.meta(home / "chorastra.db", task), (0, self.OLD), "the tasks were changed without a copy")
            self.assertNotEqual(code, 0)
            self.assertIn(one_line(said("task_metadata_backup_error", language, error="\0").split("\0")[0]), one_line(err))
            self.assertEqual([path.name for path in home.iterdir() if "metadata" in path.name], [backup.name], "a draft was left behind")
            clean(backup)
            code, out, err = self.run_one([str(RUST)], home, "note", "add", "rule", "A rule", "--project", "web")
            self.assertEqual((code, err), (0, ""))
            version, meta = self.meta(home / "chorastra.db", task)
            self.assertEqual((version, meta["project"], meta["mode"], meta["unrelated"]), (1, "Observatory", "edit", [2]))
            self.assertEqual(self.meta(backup, task)[1], self.OLD, "the copy is not from before")


class TestDeafClient(SendRefusalBase):
    def test_a_client_that_does_not_read_the_question_is_ended_in_time(self):
        """The question does not fit in the pipe, so whoever writes it waits for the client."""
        folder = self.work / "deaf"
        folder.mkdir()
        if not install_program(folder / "claude", "import sys, time\nif 'auth' in sys.argv: sys.exit(print('{}'))\nif '/usage' in sys.argv: sys.exit(1)\ntime.sleep(60)\n"):
            self.skipTest("there is no launcher for a simulated client")
        path = os.pathsep.join([str(folder), *(part for part in os.environ["PATH"].split(os.pathsep) if "system32" in part.lower() or part.startswith("/"))])
        env = self.environment(self.home(), PATH=path, CHORASTRA_PYTHON="no-such-python")
        started = time.monotonic()
        done = subprocess.run([str(RUST), "ask", "-", "-p", "claude", "--timeout", "2"], cwd=ROOT, env=env, capture_output=True, input=b"word " * 60_000, timeout=50)
        self.assertLess(time.monotonic() - started, 25)
        self.assertEqual(done.returncode, 3, done.stderr)
        with closing(sqlite3.connect(Path(env["CHORASTRA_HOME"]) / "chorastra.db")) as c:
            self.assertEqual(c.execute("SELECT status FROM attempts WHERE id NOT LIKE '%old%'").fetchall(), [("timeout",)])


if __name__ == "__main__":
    unittest.main()
