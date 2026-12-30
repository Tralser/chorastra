"""What is ready to work must be told the same by the Rust program: the diagnosis, the first setup and the models of this computer."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import socket
import subprocess
import sys
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from chorastra import messages
from chorastra.store import Store
from tests.test_rust_ask import Sending
from tests.test_rust_parity import ROOT, RUST, fill

DAY = 86_400
LIVE: list = []         # a process that the tests can take for a client


class ModelServer(BaseHTTPRequestHandler):
    """One that answers what each address of it says: its models, and one question."""
    protocol_version = "HTTP/1.1"
    models: dict = {}
    asked: list = []

    def log_message(self, *_args):
        pass

    def say(self, value, status=200):
        body = value if isinstance(value, bytes) else json.dumps(value, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        known = type(self).models.get(self.path)
        self.say(known) if known is not None else self.say(b"nothing here", 404)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        type(self).asked.append((self.path, body))
        if body["model"] == "broken":
            return self.say(" no such ñ model\n".encode(), 500)
        text = "" if body["model"] == "silent" else "  OK,\n ready ñ " + "x" * 90
        self.say({"message": {"content": text}} if self.path == "/api/chat" else {"choices": [{"message": {"content": text}}]})


class Alone(ThreadingHTTPServer):
    allow_reuse_address = False


def serve(models: dict, port: int = 0):
    """A server at a port. Nothing when another program uses it."""
    try:
        server = Alone(("127.0.0.1", port), type("Server", (ModelServer,), {"models": models, "asked": []}))
    except OSError:
        return None
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class Readiness(Sending):
    TRIES = 3               # a model server of this computer may answer late

    def take_turn(self):
        """What is served at the usual addresses must not change halfway, so only one test at a time looks at them."""
        turn, until = socket.socket(), time.monotonic() + 100
        self.addCleanup(turn.close)
        while True:
            try:
                return turn.bind(("127.0.0.1", 47_811))
            except OSError:
                self.assertLess(time.monotonic(), until, "another test does not end")
                time.sleep(0.2)

    @staticmethod
    def case(*command, **rest):
        return {"command": [*command], "args": [], "owned": False, **rest}


def readings(*rows):
    """What the clients said about their plans: provider, window, what is left, days until it renews."""
    now = time.time()

    def before(home):
        with Store(home / "chorastra.db").tx() as c:
            for provider, window, left, days in rows:
                resets = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now + days * DAY)) if days else None
                c.execute("INSERT INTO quota_obs(provider,window,remaining,unit,resets_at,state,source,observed_at) VALUES(?,?,?,'%',?,'available','x',?)", (provider, window, left, resets, now - 60))
    return before


def troubles(home):
    """Work without a live process, work to give to another, proposals and blockers."""
    now, alive = time.time(), LIVE[0].pid
    fill(home, 5, 14)
    with Store(home / "chorastra.db").tx() as c:
        for n, (status, state, pid, owner, age, meta) in enumerate([("running", "running", alive, None, 0, "{}"), ("running", "running", 2 ** 22 + 1, alive, 0, "{}"), ("running", "starting", None, alive, 0, "{}"),
                                                                    ("running", "starting", alive, None, 0, "{}"), ("failed", "failed", 1, 1, 0, "{}"), ("partial", "timeout", 1, 1, 6, "{}"), ("failed", "failed", 1, 1, 8, "{}"),
                                                                    ("failed", "failed", 1, 1, 0, '{"dismissed": "x"}'), ("completed", "succeeded", 1, 1, 0, "{}"), ("completed", "succeeded", 1, 1, 0, '{"verdict": "aceptada"}'), ("completed", "succeeded", 1, 1, 0, '{"verdict": "rechazada"}')]):
            at = now - age * DAY
            c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,'ask','x',?,?,?,?)", (f"T-r{n}", status, at, at, meta))
            c.execute("INSERT INTO attempts(id,task_id,provider,status,simulated,pid,owner_pid,started_at) VALUES(?,?,'claude',?,0,?,?,?)", (f"A-r{n}", f"T-r{n}", state, pid, owner, at))
        for kind, state in (("rule", "proposed"), ("blocker", "active"), ("blocker", "proposed")):
            c.execute("INSERT INTO notes(kind,text,created_at,project,state) VALUES(?,'x',1,'web',?)", (kind, state))


def hide(home):
    (home / "protected_paths.json").write_text('{"excluded_local_models": ["HIDDEN:1b"]}', encoding="utf-8")


def just_sent(home):
    with Store(home / "chorastra.db").tx() as c:
        c.execute("UPDATE attempts SET started_at=?", (time.time(),))


class TestCheck(Readiness):
    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        LIVE.append(subprocess.Popen([sys.executable, "-c", "import time; time.sleep(300)"]))
        cls.addClassCleanup(LIVE[0].wait)
        cls.addClassCleanup(LIVE[0].kill)

    def test_the_diagnosis(self):
        self.take_turn()
        case = self.case
        plans = readings(("claude", "Claude / Weekly Limit Remaining", 60, 3), ("claude", "Claude / Five Hour Limit Remaining", 80, 0.1), ("agy", "Gemini Models / Weekly Limit Remaining", 4, 2),
                         ("agy", "Claude and GPT models / Weekly Limit Remaining", 5, 2), ("claude", "Claude / Weekly Opus Limit Remaining", 1, 2))
        launchers = {"mine": {"script": str(ROOT / "run.py"), "profile": "p"}, "down": {"script": str(ROOT / "run.py"), "profile": "p"}, "gone": {"script": str(ROOT / "nothing.py"), "profile": "p"}}
        off = {"claude": {"enabled": False, "data": ["public"]}, "agy": {"enabled": True, "data": ["public"]}, "agy-claude": {"enabled": False, "data": ["public"]}, "codex": {"enabled": True, "data": ["public"]}}
        self.compare([
            case("check"), case("check", "--plain", config={"language": "es"}), case("check", before=plans), case("check", before=plans, config={"language": "es", "quota_reserve_pct": 5.5}, env={"COLUMNS": "60", "FORCE_COLOR": "1"}),
            case("check", before=plans, config={"allow_commercial": False}), case("check", before=plans, config={"providers": off}), case("check", config={"providers": off}, env={"STUB_MODE": "unclear"}), case("check", before=troubles), case("check", before=troubles, config={"language": "es", "burst_max_commercial": 2, "burst_window_s": 930}),
            case("check", env={"STUB_MODE": "signed-out"}), case("check", env={"STUB_MODE": "no-plan"}, config={"local_launchers": launchers}), case("check", env={"CLAUDECODE": "1", "PATH": "C:\\nowhere" if os.name == "nt" else "/nowhere"}),
            case("check", config={"local_models": [], "language": "es"}), case("check", before=just_sent, config={"burst_max_commercial": 3}), case("check", before=just_sent, config={"burst_max_commercial": 4}), case("check", "x", code=2)])

    def test_a_damaged_database_is_an_error(self):
        def damage(home):
            path = home / "chorastra.db"
            with Store(path).tx() as c:
                c.execute("CREATE TABLE extra(a, b)")
                c.execute("CREATE INDEX extra_a ON extra(a)")
                c.execute("INSERT INTO extra VALUES('needle-needle', 1)")
            Store(path).query("PRAGMA wal_checkpoint(TRUNCATE)")
            data = path.read_bytes()
            page = data.rindex(b"needle-needle") // 4096 * 4096
            path.write_bytes(data[:page] + b"\x55" + data[page + 1:])
        self.compare([self.case("check", before=damage, code=1)])


class TestSetup(Readiness):
    def test_what_is_ready_and_the_next_step(self):
        self.take_turn()
        case = self.case
        nothing = {"local_models": [], "allow_commercial": False}
        self.compare([
            case("setup", "--check"), case("setup", "--json", config={"language": "es"}), case("setup", "--check", config={**nothing, "language": "es"}), case("setup", "--json", config=nothing), case("setup", "--check", "--plain", config=nothing, env={"STUB_MODE": "signed-out"}),
            case("setup", "--non-interactive", config={**nothing, "allow_commercial": True}, env={"STUB_MODE": "no-plan", "FORCE_COLOR": "1", "COLUMNS": "50"}), case("setup", "--check", env={"PATH": "C:\\nowhere" if os.name == "nt" else "/nowhere"}, config=nothing),
            case("setup", "--json", before=readings(("claude", "Claude / Weekly Limit Remaining", 60, 3), ("agy", "Gemini Models / Weekly Limit Remaining", 4, 2))),
            case("setup", "--language", "es"), case("setup", "--idioma=en", "--json"), case("setup", "--language", "fr", code=2)])
        # Unreachable Ollama on `--add-local --language es`: Rust saves language, prints saved line, and refuses with `err_ollama_list` without Python.
        home = self.home(config={"local_models": [], "allow_commercial": False})
        _, out = self.ask([str(RUST)], home, ["setup", "--add-local", "no-such-model:1b", "--language", "es"], CHORASTRA_PYTHON="no-such-python")
        self.assertEqual(out["code"], 2, out["err"])
        self.assertIn("Español", out["out"])
        reasons = [messages.catalog("es")[name].split("{")[0] for name in ("err_ollama_list", "err_setup_model")]
        self.assertTrue(any(reason in " ".join(out["err"].split()) for reason in reasons), out["err"])
        self.assertNotIn("{detail}", out["err"])
        self.assertEqual(json.loads((home / "config.json").read_text(encoding="utf-8"))["language"], "es")

    def test_the_models_that_other_programs_serve(self):
        """The usual addresses, unless the user has something there. What is there is the same for both."""
        self.take_turn()
        served = {11434: {"/api/tags": {"models": [{"name": "gemma:2b"}, {"model": "año"}, {"name": 3}, "x", {"name": "Hidden:1b"}]}},
                  1234: {"/v1/models": {"data": [{"id": " b-model "}, {"id": "a-model"}, {"name": "c"}, {"id": " "}]}}, 8081: {"/v1/models": {"models": [{"model": "llama"}]}}}
        servers = {port: serve(models, support_expected.usual_port(port)) for port, models in served.items()}
        for server in filter(None, servers.values()):
            self.addCleanup(server.server_close)
            self.addCleanup(server.shutdown)
        case, nothing = self.case, {"local_models": [], "allow_commercial": False}
        cases = [case("check", before=hide), case("setup", "--check", config=nothing, before=hide), case("setup", "--json", config={**nothing, "language": "es"}), case("local-models", "discover"), case("local-models", "--discover", "--json", before=hide),
                 case("local-models", "discover", config={"language": "es"}, env={"FORCE_COLOR": "1", "COLUMNS": "40"}), case("check", config={"language": "es"})]
        if servers[11434]:
            cases += [case("setup", "--add-local", "gemma:2b", config=nothing), case("setup", "--add-local=año", "--language", "es", "--json"), case("setup", "--add-local", "Hidden:1b", before=hide, code=2),
                      case("setup", "--add-local", "gemma:2b", config={"local_models": [{"name": "own", "model": "gemma:2b", "style": "ollama", "vision": True, "url": "http://127.0.0.1:11434"}]}), case("local-models", "add", "gemma:2b"), case("local-models", "add", "gemma:2b", "--style", "openai", code=2)]
        if servers[1234] and servers[8081]:
            cases += [case("local-models", "add", "b-model", "--vision"), case("local-models", "add", "llama", "--json"), case("local-models", "add", "b-model", "--style", "ollama", code=2), case("setup", "--check", config={**nothing, "local_models": [{"name": "a", "model": "a-model", "style": "openai", "vision": False, "url": "http://127.0.0.1:1234/v1"}]})]
        self.compare(cases)


class TestLocalModels(Readiness):
    def test_they_are_listed_added_and_removed(self):
        case, port = self.case, self.server.server_address[1]
        local, url = lambda *more: case("local-models", *more), f"http://127.0.0.1:{port}"
        far = {"name": "other", "model": "m2", "style": "openai", "vision": False, "url": "http://127.0.0.1:45678/v1/chat/completions"}
        refused = [("add",), ("remove",), ("test",), ("remove", "nobody"), ("add", "x", "--url", "http://example.org:80"), ("add", "x", "--url", "http://127.0.0.1:8080"), ("add", "x", "--url", url, "--name", "mine"), ("add", "x", "--url", url, "--name", "Bad Name"),
                   ("add", "x", "--url", url, "--name", "claude"), ("add", "x", "--url", url, "--style", "other"), ("add", "no-such-model:1b"), ("explode",), ("add", " ", "--url", url)]
        self.compare([
            local(), local("list", "--json"), local("LISTAR"), case("local-models", config={"local_models": [], "language": "es"}), case("local-models", "--json", config={"local_models": []}),
            case("local-models", config={"language": "es", "local_models": [far]}, env={"FORCE_COLOR": "1", "COLUMNS": "50"}),
            local("add", "qwen3.5:9b", "--url", url), local("add", " Año/Modelo:1b ", f"--url={url}/v1", "--vision", "--json"), local("agregar", "x", "--url", f"{url}/api/chat", "--name", " own "), local("add", "x", "--url", f"{url}/", "--style", "ollama"),
            local("add", "a-very-long-name-of-a-model:7b", "--url", url), local("add", "fake one", "--url", "http://localhost:9"), local("add", "x", "--url", "http://127.0.0.1:1234"), local("add", "x", "--url", "http://127.0.0.1:8081/v1/"), local("add", "x", "--url", "http://127.0.0.1:11434"),
            local("remove", "mine"), local("rm", " down ", "--json"), local("quitar", "gone", "--plain"),
            case("local-models", "add", "Hidden:1B", "--url", url, before=hide, code=2), *(case("local-models", *more, code=2) for more in refused)])

    def test_one_can_be_tried(self):
        server = serve({"/api/tags": {"models": [{"name": "good"}, {"name": "good"}]}, "/v1/models": {"data": [{"id": "good"}]}})
        plain = serve({"/v1/models": {"data": [{"id": "only-openai"}]}})
        for one in (server, plain):
            self.addCleanup(one.server_close)
            self.addCleanup(one.shutdown)
        url, other = (f"http://127.0.0.1:{one.server_address[1]}" for one in (server, plain))
        models = [{"name": name, "model": name, "style": style, "vision": False, "url": url} for name, style in (("good", "ollama"), ("better", "openai"), ("broken", "ollama"), ("silent", "openai"))]
        models.append({"name": "off", "model": "x", "style": "ollama", "vision": False, "url": "http://127.0.0.1:9/api/chat"})
        case, config = self.case, {"local_models": models}
        steady = lambda *more, **rest: case("local-models", *more, config={**config, **rest.pop("config", {})}, **rest)
        self.compare([
            steady("test", "good"), steady("probar", "better", config={"language": "es"}), steady("test", "broken", code=1), steady("test", "off", code=1), steady("test", "off", "--json", code=1, config={"language": "es"}), steady("test", "good", "--json"),
            steady("test", "silent", code=1), steady("discover", url), steady("discover", f"{url}/api", "--json"), steady("discover", other)])
        # Unreachable loopback URL on `local-models discover`: Rust refuses natively with catalog message without Python.
        home = self.home(config=config)
        _, out = self.ask([str(RUST)], home, ["local-models", "discover", "http://127.0.0.1:9"], CHORASTRA_PYTHON="no-such-python")
        self.assertEqual(out["code"], 2, out["err"])
        self.assertEqual(out["out"], "")
        self.assertIn("No local model server responded at http://127.0.0.1:9: Ollama did not return a model", out["err"])
        self.assertNotIn("{detail}", out["err"])
        asked = [json.dumps(each) for each in server.RequestHandlerClass.asked if each[1]["model"] != "silent"]
        self.assertEqual({asked.count(each) for each in asked}, {2, 4} if support_expected.ANSWERS else {1, 2})


if __name__ == "__main__":
    unittest.main()
