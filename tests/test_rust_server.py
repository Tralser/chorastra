"""The Rust server of the window: the same answers as the Python one, the same locks on the door, and a worker behind it.

Built and skipped like `test_rust_parity`.
"""
from __future__ import annotations

import http.client
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest.mock import patch
from urllib.parse import parse_qs, urlencode, urlsplit

from chorastra import workcopy
from chorastra.keeper import close_lost
from chorastra.sessions import turns
from chorastra.store import Store

from tests.blackbox._harness import base_env, free_port, http_json, http_request, start_ui_server
from tests.test_rust_parity import ROOT, RUST, fill, fill_details

NO_ENGINE = "no-such-python"
IGNORED = {"server", "date", "connection"}


def add_unusual_chats(home: Path) -> None:
    """Plans with and without step types, a branch of a branch, choices of context, odd numbers and quota names."""
    now, copies = time.time(), []
    for name, edited in (("edited", True), ("untouched", False)):
        folder = home.parent / name
        folder.mkdir()
        (folder / "notes.txt").write_text("one\n", encoding="utf-8")
        copies.append(workcopy.prepare(folder, home, name))
        if edited:
            (Path(copies[-1]["work"]) / "notes.txt").write_text("two\n", encoding="utf-8")
    with Store(home / "chorastra.db").tx() as c:
        plan = {"pasos": [{"n": 1, "tipo": "edit", "valido": True}, {"n": 2, "valido": False}, "loose"], "steps": [{"number": 1}, {"number": 2, "type": "text"}]}
        metas = ({"plan": plan, "selection": {"terms": ["a"], "chosen": [1, 2], "omitted": []}, "duel": "x"}, {"plan": {"pasos": [{"n": 1, "tarea": "fix it"}]}},
                 {"plan": "text", "selection": {}, "models": [0.019156899999999998, 1e22, -0.0]}, {"workcopy": copies[0], "pruebas": {"copia": {"rc": 0}}, "mode": "edit"}, {"workcopy": copies[1]},
                 {"workcopy": copies[0], "modo": "lectura"})
        for n, meta in enumerate(metas):
            c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,?,'completed',?,?,?)",
                      (f"U-{n}", "agent" if "workcopy" in meta else "ask", f"unusual {n}\x7f\x01 🎵", now - 100 + n, now, json.dumps({"project": "odd ñ", "session": f"s{min(n, 2)}", **meta})))
        c.execute("INSERT INTO attempts(id,task_id,provider,status,started_at,ended_at,prompt_chars,usage) VALUES('U-A','U-0','claude','succeeded',?,?,401,?)",
                  (now, now, json.dumps({"input_total": 900, "raw": {"x": 1}, "raw_cumulative": 2, "cost": 0.012710899999999999})))
        c.execute("INSERT INTO attempts(id,task_id,provider,status,error_class,started_at,ended_at) VALUES('U-B','U-1','agy-claude','failed','no_plan',?,?)", (now, now))
        for session, parent, upto in (("b1", "s0", now), ("b2", "b1", now), ("loop", "loop", now), ("early", "s0", 5.0)):
            c.execute("INSERT INTO session_fork(project,session,parent,upto,include,created_at) VALUES('odd ñ',?,?,?,1,?)", (session, parent, upto, now))
        c.execute("INSERT INTO session_meta(project,session,title,pinned,updated_at) VALUES('odd ñ','s1','Pinned',1,?)", (now,))
        c.execute("INSERT INTO accounts(provider,label,confirmed,source,observed_at) VALUES('claude','mine',1,'test',5)")
        c.execute("INSERT INTO project_templates VALUES('web','a','A','body')")
        week, hours = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now + 86400)), time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now + 7200))
        for provider, window, left, resets, source, ago in (
                ("claude", "Claude / Weekly Limit Remaining", 60, week, "claude /usage", 5), ("claude", "Claude / Weekly Opus Limit Remaining", 1, week, "claude /usage", 5),
                ("claude", "", 3, None, "manual", 50), ("agy", "Claude and GPT models / Five Hour Limit Remaining", 20, hours, "agy usage", 30),
                ("codex", "Codex / Weekly Limit Remaining", 10.5, week, "codex", 1200), ("codex", "Codex Extra / 60 min", 70, None, "codex", 8 * 86400)):
            c.execute("INSERT INTO quota_obs(provider,window,unit,remaining,resets_at,state,source,observed_at) VALUES(?,?,'%',?,?,'available',?,?)", (provider, window, left, resets, source, now - ago))


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class RustServerCase(unittest.TestCase):
    def start(self, home: Path, rust: bool = True, engine: str = sys.executable, program: Path = RUST):
        env = {"CHORASTRA_BIN": str(program) if rust else "", "CHORASTRA_PYTHON": engine, "CHORASTRA_ENGINE": str(ROOT)}
        with patch.dict(os.environ, env):
            proc, url, _, token = start_ui_server(home)
        self.addCleanup(self.stop, proc)
        return proc, url, token

    @staticmethod
    def stop(proc):
        proc.kill()
        proc.wait(timeout=10)
        proc.stdout.close()
        proc.stderr.close()

    def wait_until_ready(self, server):
        deadline = time.monotonic() + 20
        while not http_json(server[1], "/api/app-status", token=server[2])[1]["ready"]:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.05)

    def home(self, **config) -> Path:
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        home = Path(folder.name) / "home"
        home.mkdir()
        (home / "config.json").write_text(json.dumps({"language": "en", **config}), encoding="utf-8")
        return home


class TestSameAnswers(RustServerCase):
    def setting(self, language: str, seed: int, **config) -> tuple[Path, list[str]]:
        home = self.home(language=language, quota_auto_s=0, **config)
        fill(home, seed, 12)
        ids = fill_details(home, seed)
        add_unusual_chats(home)
        # Every server closes lost attempts when it starts. Done before, the data does not change while it is compared.
        close_lost(Store(home / "chorastra.db"))
        return home, ids

    def compare(self, home: Path, routes: list[str], native: set[str]):
        servers = [self.start(home, rust=False), self.start(home), self.start(home, engine=NO_ENGINE)]
        self.wait_until_ready(servers[1])

        def ask(route):
            return [http_request(url, route, token=token, timeout=30) for _, url, token in servers]
        with ThreadPoolExecutor(4) as pool:
            for route, (python, rust, alone) in zip(routes, pool.map(ask, routes)):
                with self.subTest(route=route):
                    known = route.split("?")[0] == "/api/state"
                    self.assertEqual(self.plain(python, known), self.plain(rust, known))
                    self.assertEqual(alone[0] != 503, route in native, "who answers has changed")

    @staticmethod
    def plain(answer, moving: bool):
        """The whole answer, without the readings that change between two requests."""
        status, body, headers = answer
        headers = {name: value for name, value in headers.items() if name not in IGNORED}
        if moving:
            del headers["content-length"]
            body = json.loads(body)
            body.pop("cuotas_auto", None)
            for provider in body["providers"]:
                for window in provider["windows"]:
                    del window["left"], window["age_min"]
            return status, json.dumps(body), headers            # the order of the fields counts too
        return status, body, headers

    def test_every_consultation_is_the_same(self):
        local = [{"name": "mine", "model": " M ", "style": "ollama", "vision": True, "url": "http://127.0.0.1:9/api/chat"},
                 {"name": "hidden", "model": "Secret:1b", "style": "openai", "vision": False, "url": "http://127.0.0.1:9"}]
        settings = ({"allow_commercial": True, "local_models": local, "local_launchers": {"mine": {"script": str(ROOT / "run.py"), "profile": "p"}}},
                    {"quota_reserve_pct": 60.5, "providers": {"claude": {"enabled": True, "data": ["public"], "auto": False}, "codex": {"enabled": False, "data": []}}, "model_defaults": {"claude": {"*": "opus"}, "agy": None}})
        for (language, seed), config in zip((("en", 3), ("es", 4)), settings):
            home, ids = self.setting(language, seed, **config)
            (home / "protected_paths.json").write_text('{"excluded_local_models": ["SECRET:1b"]}', encoding="utf-8")
            chats = [("web", s) for s in ("one", "two", "three", "hidden", "nothing")] + [("odd ñ", s) for s in ("s0", "s1", "s2", "b1", "b2", "loop", "early")] + [("", "")]
            sessions = ["/api/session?" + urlencode({"project": p, "session": s}) for p, s in chats]
            tasks = [f"/api/task/{tid}" for tid in (*ids[:25], "U-0", "U-1", "U-2")]
            searches = ["/api/search?" + urlencode(q) for q in ({"q": "garden"}, {"q": '"two spaces" X'}, {"q": "ANO luz"}, {"q": "arbol", "project": "web"}, {"q": "none of this"})]
            native = ["/api/sessions", "/api/events", "/api/events?since=20", "/api/events?since=", "/api/state", "/api/today", *sessions, *tasks, *searches,
                      *(f"/api/compare?task={tid}" for tid in ids[:6])]
            guessed = {tid for tid in (r.rsplit("/", 1)[-1] for r in tasks) if self.untyped(self.meta(home, tid))}
            by_engine = {f"/api/task/{tid}" for tid in guessed} | {r for r in sessions if self.has_untyped_step(home, r)}
            self.assertTrue(by_engine < set(native))
            handed = ["/api/search?q=a", "/api/search?q=garden&project=a%2Fb", "/api/events?since=x", "/api/task/nothing", "/api/compare?task=nothing", "/api/nothing", "/nothing"]
            self.compare(home, native + handed, set(native + handed) - by_engine)

    @staticmethod
    def meta(home, tid):
        return Store(home / "chorastra.db").task(tid)[0]["meta"]

    @staticmethod
    def untyped(meta: str) -> bool:
        plan = json.loads(meta).get("plan")
        steps = plan.get("pasos") if isinstance(plan, dict) else None
        return any(isinstance(step, dict) and step.get("valido", True) and "tipo" not in step for step in steps or [])

    def has_untyped_step(self, home, route):
        """Whether the engine has to work out the type of a step in this chat."""
        chat = {name: values[0] for name, values in parse_qs(urlsplit(route).query).items()}
        found = turns(Store(home / "chorastra.db"), chat.get("project", ""), chat.get("session", ""))
        return any(self.untyped(turn["meta"]) for turn in found)

    def test_state_and_today_work_without_the_engine_even_with_agent_copies(self):
        home = self.home(quota_auto_s=0)
        fill_details(home, 5)
        _, url, token = self.start(home, engine=NO_ENGINE)
        for route in ("/api/state", "/api/today"):
            self.assertEqual(http_request(url, route, token=token)[0], 200)
        add_unusual_chats(home)
        for route in ("/api/state", "/api/today"):
            self.assertEqual(http_request(url, route, token=token)[0], 200)
        today = json.loads(http_request(url, "/api/today", token=token)[1])
        self.assertIn("U-3", [item["task"] for item in today["waiting"] if item["kind"] == "changes"])
        self.assertNotIn("U-4", [item["task"] for item in today["waiting"] if item["kind"] == "changes"])

    def test_pages_and_scripts_are_the_same_and_need_no_engine(self):
        from chorastra.ui import STATIC_ASSETS
        for language in ("en", "es"):
            home = self.home(language=language)
            servers = [self.start(home, rust=False), self.start(home, engine=NO_ENGINE)]
            for route in ("/", "/messages.js", *STATIC_ASSETS):
                with self.subTest(route=route, language=language):
                    python, rust = (self.plain(http_request(url, route), False) for _, url, _ in servers)
                    self.assertEqual(python, rust)
            classic = [http_request(url, "/clasica") for _, url, _ in servers]
            nonces = [answer[2]["content-security-policy"].split("'nonce-")[1].split("'")[0] for answer in classic]
            self.assertNotEqual(*nonces)
            self.assertEqual(*(answer[1].replace(nonce.encode(), b"") for answer, nonce in zip(classic, nonces)))
            self.assertIn(b'<script nonce="' + nonces[1].encode(), classic[1][1])


class TestDoor(RustServerCase):
    def raw(self, url: str, method: str, path: str, headers: dict, body: bytes = b"") -> tuple[int, dict]:
        conn = http.client.HTTPConnection("127.0.0.1", urlsplit(url).port, timeout=10)
        try:
            conn.putrequest(method, path, skip_host=True)
            for name, value in {"Host": urlsplit(url).netloc, **headers}.items():
                conn.putheader(name, value)
            conn.endheaders(body)
            answer = conn.getresponse()
            return answer.status, json.loads(answer.read())
        finally:
            conn.close()

    def test_strangers_are_refused_the_same_way_by_both(self):
        home = self.home()
        servers = [self.start(home, rust=False), self.start(home)]
        json_body = {"Content-Type": "application/json"}
        cases = [("GET", "/api/state", {}, b""), ("GET", "/api/nothing", {"X-Chorastra-Token": "wrong"}, b""), ("GET", "/nothing", {}, b""),
                 ("GET", "/", {"Host": "evil.example"}, b""), ("GET", "/messages.js", {"Host": ""}, b""), ("GET", "/", {"Origin": "null"}, b""),
                 ("GET", "/", {"Sec-Fetch-Site": "same-site"}, b""), ("GET", "/v2.js", {"Origin": "https://evil.example"}, b""),
                 ("POST", "/api/project", {**json_body, "Content-Length": "2"}, b"{}"), ("POST", "/api/project", {"Origin": "http://evil.example", "Content-Length": "2"}, b"{}"),
                 ("POST", "/api/auth/exchange", {**json_body, "Content-Length": "15"}, b'{"code": "bad"}'), ("POST", "/api/auth/exchange", {"Content-Length": "3"}, b"bad"),
                 ("POST", "/api/auth/exchange", {}, b""), ("POST", "/api/auth/exchange", {"Content-Length": "9000"}, b"")]
        for method, path, headers, body in cases:
            with self.subTest(method=method, path=path, headers=headers):
                python, rust = (self.raw(url, method, path, headers, body) for _, url, _ in servers)
                self.assertGreaterEqual(rust[0], 400)
                self.assertEqual(python, rust)

    def test_requests_with_the_token_have_the_same_limits(self):
        home = self.home()
        servers = [self.start(home, rust=False), self.start(home)]
        cases = [("/api/project", {"Content-Length": "x"}, b""), ("/api/project", {"Content-Length": "150000"}, b"a" * 150_000), ("/api/project", {"Content-Length": "2"}, b"{}"),
                 ("/api/project", {"Content-Type": "application/json", "Content-Length": "2"}, b"[]"), ("/api/project", {"Content-Type": "application/json", "Content-Length": "2"}, b"{]"),
                 ("/api/nothing", {"Content-Type": "application/json", "Content-Length": "2"}, b"{}"), ("/api/attach", {"Content-Length": "300000", "X-Nombre": "a.txt"}, b"a" * 300_000)]
        for path, headers, body in cases:
            with self.subTest(path=path, headers=headers):
                python, rust = (self.raw(url, "POST", path, {"X-Chorastra-Token": token, **headers}, body) for _, url, token in servers)
                self.assertGreaterEqual(rust[0], 400)
                self.assertEqual(python, rust)

    def test_an_unfinished_request_does_not_stop_the_others(self):
        _, url, token = self.start(self.home(), engine=NO_ENGINE)
        with socket.create_connection(("127.0.0.1", urlsplit(url).port)) as quiet, socket.create_connection(("127.0.0.1", urlsplit(url).port)) as broken:
            quiet.sendall(b"GET / HTTP/1.1\r\n")
            broken.sendall(b"what\r\n\r\n")
            self.assertTrue(broken.recv(100).startswith(b"HTTP/1.1 400"))
            self.assertEqual(http_request(url, "/api/app-status", token=token)[0], 200)

    def test_only_one_program_can_have_the_port(self):
        proc, url, _ = self.start(self.home())
        with socket.socket() as other:
            if os.name == "nt":
                other.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            with self.assertRaises(OSError):
                other.bind(("127.0.0.1", urlsplit(url).port))


class TestQuestions(RustServerCase):
    def program_of(self, pid: int) -> str:
        if os.name != "nt":
            return Path(f"/proc/{pid}/comm").read_text()
        return subprocess.run(["tasklist", "/FI", f"PID eq {pid}", "/NH", "/FO", "CSV"], capture_output=True, text=True, errors="replace").stdout

    def test_the_window_asks_through_the_program_that_serves_it(self):
        silent = socket.create_server(("127.0.0.1", 0))              # a model that takes its time
        self.addCleanup(silent.close)
        model = {"name": "slow", "model": "m", "style": "ollama", "vision": True, "url": f"http://127.0.0.1:{silent.getsockname()[1]}"}
        home = self.home(quota_auto_s=0, local_models=[model])
        proc, url, token = self.start(home)
        self.wait_until_ready((proc, url, token))
        store = Store(home / "chorastra.db")
        sent = {}
        for path, raw in (("/api/attach?project=web", b"lo adjunto"), ("/api/image", b"\x89PNG\r\n\x1a\n" + b"x" * 40)):
            code, answer, _ = http_request(url, path, method="POST", token=token, body=raw, headers={"X-Nombre": "nota.txt"})
            self.assertEqual(code, 200, answer)
            sent[path.split("?")[0]] = json.loads(answer)["sha256_16"]
        body = {"prompt": "--hola", "providers": ["slow"], "project": "web", "session": "s", "presupuesto": "economico",
                "files": [sent["/api/attach"]], "images": [sent["/api/image"]]}
        started = time.monotonic()
        code, answer = http_json(url, "/api/ask", method="POST", token=token, body=body, timeout=30)
        self.assertEqual((code, answer), (202, {"started": True}))
        self.assertLess(time.monotonic() - started, 2.4, "it waited although the question was recorded")
        (owner,) = store.query("SELECT owner_pid, prompt_chars FROM attempts")
        meta = json.loads(store.query("SELECT meta FROM tasks")[0]["meta"])
        self.assertIn("lo adjunto", meta["prompt"])
        self.assertEqual([meta["context_refs"][0]["sha256_16"], meta["images"][0]["sha256_16"]], list(sent.values()))
        self.assertIn("chorastra", self.program_of(owner["owner_pid"]))
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        shop = Path(folder.name)
        (shop / "a.py").write_text("x = 1\n", encoding="utf-8")
        code, answer = http_json(url, "/api/agent", method="POST", token=token, body={"folder": str(shop), "task": "Fix a.py", "provider": "slow", "data": "personal"}, timeout=30)
        self.assertEqual((code, answer), (202, {"started": True}))
        deadline = time.monotonic() + 20                             # the copy of the folder may take longer than the answer
        while not (owners := store.query("SELECT owner_pid FROM attempts a JOIN tasks t ON t.id=a.task_id WHERE kind='agent'")):
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.05)
        (owner,) = owners
        self.assertIn("chorastra", self.program_of(owner["owner_pid"]))
        with store.tx() as c:
            c.execute("UPDATE tasks SET cancel_requested=1")
        code, answer = http_json(url, "/api/ask", method="POST", token=token, body={**body, "providers": ["nobody"]}, timeout=30)
        self.assertEqual((code, "nobody" in answer["error"]), (400, True), answer)
        deadline = time.monotonic() + 20
        while {row["status"] for row in store.query("SELECT status FROM tasks")} != {"cancelled"}:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.1)


class TestWorker(RustServerCase):
    def ready(self, url, token):
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            status = http_json(url, "/api/app-status", token=token)[1]
            if status["ready"] or status["error"]:
                return status
            time.sleep(0.05)
        self.fail("the worker did not start")

    def workers(self, home: Path) -> set[int]:
        """The workers of one data folder announce themselves in it (see `sitecustomize` below)."""
        return {int(p.name) for p in (home / "pids").iterdir()}

    def watched(self, home: Path) -> str:
        """A folder that makes every Python process of a server write down its number."""
        (home / "pids").mkdir()
        (home / "sitecustomize.py").write_text(f"import os, sys\nif 'app_worker' in ' '.join(sys.orig_argv): open(os.path.join({str(home / 'pids')!r}, str(os.getpid())), 'w').close()\n", encoding="utf-8")
        return str(home)

    @staticmethod
    def alive(pid: int) -> bool:
        if os.name == "nt":
            out = subprocess.run(["tasklist", "/FI", f"PID eq {pid}", "/NH", "/FO", "CSV"], capture_output=True, text=True, errors="replace").stdout
            return f'"{pid}"' in out
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return False
        return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0] != "Z" if Path(f"/proc/{pid}/stat").exists() else False

    def gone(self, pid: int):
        deadline = time.monotonic() + 15
        while self.alive(pid):
            self.assertLess(time.monotonic(), deadline, "the worker outlived the server")
            time.sleep(0.1)

    @staticmethod
    def of_the_engine(url, token):
        """What a mention brings along is only read by the engine."""
        return http_json(url, "/api/context", method="POST", token=token, body={"project": "web", "mode": "plan", "prompt": "@diff"})

    def test_it_leaves_with_the_server_and_can_be_started_again(self):
        home = self.home(quota_auto_s=0)
        with patch.dict(os.environ, {"PYTHONPATH": self.watched(home)}):
            proc, url, token = self.start(home)
        self.assertTrue(self.ready(url, token)["ready"])
        self.assertEqual(http_request(url, "/api/state", token=token)[0], 200)
        self.assertEqual(self.workers(home), set(), "the worker must stay stopped until a request needs it")
        self.assertEqual(self.of_the_engine(url, token)[0], 200)
        (first,) = self.workers(home)
        os.kill(first, 9)
        self.gone(first)
        code, answer = self.of_the_engine(url, token)
        self.assertEqual((code, answer["error"]), (503, "The Chorastra process closed."))
        self.assertEqual(http_request(url, "/api/state", token=token)[0], 200)          # what is ported goes on
        self.assertEqual(http_json(url, "/api/app-retry", method="POST", token=token, body={})[1], {"ready": True, "error": ""})
        self.assertEqual(self.of_the_engine(url, token)[0], 200)
        (second,) = self.workers(home) - {first}
        proc.kill()
        self.gone(second)

    def test_a_worker_that_cannot_start_says_why(self):
        _, url, token = self.start(self.home(), engine=NO_ENGINE)
        self.assertEqual(http_json(url, "/api/app-status", token=token), (200, {"ready": True, "error": ""}))
        self.assertEqual(http_json(url, "/api/commands", token=token)[0], 200)
        code, answer = self.of_the_engine(url, token)
        self.assertEqual(code, 503)
        self.assertTrue(answer["error"])
        status = http_json(url, "/api/app-status", token=token)[1]
        self.assertEqual(status, {"ready": False, "error": answer["error"]})
        self.assertEqual(self.of_the_engine(url, token), (503, {"error": status["error"]}))

    def test_it_is_replaced_only_after_changes_to_the_app_itself(self):
        home = self.home(quota_auto_s=0)
        store = Store(home / "chorastra.db")
        tid, _ = store.create_task("agent", "restart", [], meta={"project": "general", "applied": {"applied": ["chorastra/app.py"]}, "pruebas": {"real": {"rc": 1}},
                                                                 "workcopy": {"work": str(home / "work" / "copy"), "folder": str(ROOT), "rel": ""}})
        store.set_task_status(tid, "completed")
        with patch.dict(os.environ, {"PYTHONPATH": self.watched(home)}):
            _, url, token = self.start(home)
        self.ready(url, token)
        self.assertEqual(len(self.workers(home)), 0)
        self.assertEqual(self.of_the_engine(url, token)[0], 200)
        self.assertEqual(len(self.workers(home)), 1)

        def restart(**extra):
            return http_json(url, "/api/app-restart", method="POST", token=token, body={"task": tid, "confirm": True, **extra}, timeout=30)
        self.assertNotIn("ready", restart()[1])
        self.assertEqual(len(self.workers(home)), 1)
        self.assertEqual(restart(force=True), (200, {"ready": True, "error": ""}))
        self.assertEqual(len(self.workers(home)), 2)
        self.assertEqual(self.of_the_engine(url, token)[0], 200)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestOwnWindow(unittest.TestCase):
    def test_both_open_the_same_window_and_end_with_it(self):
        """A pretended browser writes down how it was called."""
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            tools = Path(tmp) / "tools"
            tools.mkdir()
            script = tools / "browser.py"
            script.write_text("import json, sys, pathlib\npathlib.Path(sys.argv[1]).write_text(json.dumps(sys.argv[2:]))\n", encoding="utf-8")
            calls, printed = [], []
            for name, command in (("python", [sys.executable, "-B", "-m", "chorastra"]), ("rust", [str(RUST)])):
                home, note = Path(tmp) / name, Path(tmp) / f"{name}.json"
                home.mkdir()
                (home / "config.json").write_text('{"language": "en"}', encoding="utf-8")
                if os.name == "nt":
                    (tools / "msedge.bat").write_text(f'@"{sys.executable}" "{script}" "{note}" %*\n', encoding="utf-8")
                else:
                    (tools / "msedge").write_text(f'#!/bin/sh\nexec "{sys.executable}" "{script}" "{note}" "$@"\n', encoding="utf-8")
                    (tools / "msedge").chmod(0o755)
                port = free_port()
                env = base_env(home) | {"PATH": f"{tools}{os.pathsep}{os.environ['PATH']}", "CHORASTRA_PYTHON": sys.executable, "PYTHONPATH": str(ROOT)}
                done = subprocess.run([*command, "app", "--port", str(port)], env=env, cwd=ROOT, capture_output=True, text=True, timeout=60)
                self.assertEqual((done.returncode, done.stderr), (0, ""))
                words = json.loads(note.read_text())
                self.assertRegex(words[0], rf"^--app=http://127\.0\.0\.1:{port}/#code=[\w-]{{32}}$")
                calls.append([word.replace(str(home), "HOME") for word in words[1:]])
                printed.append(done.stdout.replace(str(home), "HOME"))
            self.assertEqual(*calls)
            self.assertEqual(*printed)


if __name__ == "__main__":
    unittest.main()
