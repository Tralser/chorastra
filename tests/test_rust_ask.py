"""A question sent by the Rust program must do and record the same as one sent by the Python engine.

The official clients are replaced by a script that notes how it was called, so nothing real is ever asked.
"""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import io
import json
import os
import re
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import zipfile
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from chorastra.store import Store
from tests.test_rust_parity import PYTHON, ROOT, RUST

CLIENT = r'''
import json, os, sys, time
name, args = os.path.basename(sys.argv[0]).split(".")[0], sys.argv[1:]
if "app-server" in args:                    # Codex answers one line for each question
    def say(**message):
        print("noise\n" * (os.environ.get("STUB_CODEX") == "noise") + json.dumps({"id": told["id"], **message}), flush=True)
    for line in sys.stdin:
        told, state = json.loads(line), os.environ.get("STUB_CODEX", "ok")
        with open(os.path.join(os.environ["STUB_NOTES"], f"{time.time_ns()}-{os.getpid()}.json"), "w", encoding="utf-8") as f:
            json.dump({"name": name, "told": told}, f)
        if "id" not in told:
            continue
        if state == "gone" or state == "closed" and told["id"] == 2:
            sys.exit()
        if state == "old" or told["id"] == 2 and state in ("signed-out", "error"):
            why = {"old": "unknown año", "signed-out": "codex account authentication required to read rate limits", "error": "x" * 400}[state]
            say(error={"code": -32600, "message": why})
        elif told["id"] == 1:
            print(json.dumps({"method": "some/news", "params": {}}), flush=True)
            say(result={"userAgent": "stub"})
        else:
            week, short = {"usedPercent": 30, "windowDurationMins": 10080, "resetsAt": 1893456000}, {"usedPercent": 12.5, "windowDurationMins": 300}
            limits = {"rateLimits": {"primary": short, "secondary": week}}
            if state == "many":
                limits["rateLimitsByLimitId"] = {"codex": {"limitName": "x", "primary": week}, "b": {"limitName": "Spark", "primary": {"usedPercent": 101, "windowDurationMins": 60, "resetsAt": None}, "secondary": None}, "c": {"limitName": None, "secondary": short}}
            say(result={"rateLimits": {}} if state == "nothing" else limits)
    sys.exit()
if args == ["models"]:
    print("Models\n\ngemini-4\tNew one\n  claude-x \ntwo words\ngpt-oss\tFree\ngemini-3\tOld" if os.environ.get("STUB_MODE") != "usage-fails" else "")
    sys.exit()
kind = "status" if "status" in args or "--status" in args else "usage" if "usage" in args or "/usage" in args else "ask"
mode = os.environ.get("STUB_MODE", "ok")
sys.stdout.reconfigure(encoding="utf-8", newline="\n"); sys.stderr.reconfigure(encoding="utf-8")
text = sys.stdin.buffer.read().decode("utf-8") if kind == "ask" and name in ("claude", "codex") else ""
note = {"name": name, "kind": kind, "args": args, "input": text.replace("\r\n", "\n")}      # the engine writes the ends of line of Windows
if kind == "ask":
    skip = ("CHORASTRA_TASK", "CHORASTRA_ATTEMPT")
    note["env"] = sorted(k.upper() for k in os.environ if k not in skip)
with open(os.path.join(os.environ["STUB_NOTES"], f"{time.time_ns()}-{os.getpid()}.json"), "w", encoding="utf-8") as f:
    json.dump(note, f)
if kind == "status":
    print('{"authMethod": "claude.ai", "subscriptionType": null}' if mode == "no-plan" else "someone@example.org")
    sys.exit(5 if mode == "unclear" else mode == "signed-out")
if kind == "usage":
    if mode == "usage-fails":
        sys.exit("no usage today")
    if mode == "usage-noise":
        print("Usage\n\n45%"); sys.exit()
    if name == "agy":
        left = "3%" if mode == "low" else "60%"
        print(f"Gemini Models\tWeekly Limit Remaining\t{left}\t{os.environ.get('STUB_WEEK', '2030-01-05T00:00:00Z')}\nGemini Models\tFive Hour Limit Remaining\t90%\t2030-01-01T00:00:00Z")
    else:
        used = 97 if mode == "low" else 12.5
        print(json.dumps({"result": f"Current session: {used}% used · resets {os.environ['STUB_RESET']} (UTC)\nCurrent week (all models): 30% used", "num_turns": 0, "usage": {"output_tokens": 0}}))
    sys.exit()
is_review = "Audit the solution" in (text or " ".join(args))
if mode == "limit" or mode == "review-limit" and is_review:
    print("HTTP 429: too many requests", file=sys.stderr); sys.exit(1)
if mode == "silent":
    sys.exit()
if mode == "noise":
    print("not what was expected\r\nñandú"); sys.exit(3)
if name == "agy":
    denied = mode == "denied"
    print(json.dumps({"status": "SUCCESS", "response": "" if denied else os.environ["STUB_REVIEW"] if is_review else "Hola\n\n- uno\n- **dos** ñ", "conversation_id": "conv", "denied_actions": ["x"] if denied else [],
                      "usage": {"input_tokens": 1200, "cache_read_tokens": 300, "output_tokens": 45, "thinking_tokens": 5}}))
    sys.exit()
if name == "codex":
    if mode == "codex-fail":
        print(json.dumps({"type": "turn.failed", "error": {"message": "HTTP 429: usage limit reached"}}))
        sys.exit(1)
    if mode == "codex-empty":
        print(json.dumps({"type": "thread.started", "thread_id": "thr-empty"}))
        sys.exit(0)
    answer = os.environ["STUB_REVIEW"] if is_review else "Respuesta de Codex ñ\n\n- uno"
    print(json.dumps({"type": "thread.started", "thread_id": "thr-stub"}))
    print(json.dumps({"type": "item.completed", "item": {"type": "agent_message", "text": answer}}, ensure_ascii=False))
    print(json.dumps({"type": "turn.completed", "usage": {"input_tokens": 900, "cached_input_tokens": 200, "output_tokens": 25, "reasoning_output_tokens": 4}}))
    sys.exit()
print(json.dumps({"type": "system", "subtype": "init"}))
print(json.dumps({"type": "rate_limit_event", "rate_limit_info": {"unifiedWindows": {"five_hour": {"utilization": 0.139, "resetsAt": 1893456000}, "seven_day": {"utilization": 0.5}}}}))
answer = "" if mode == "denied" else "Bien\u2028hecho\n\nMEMORIA(decision): usar siempre pruebas simuladas\nMEMORIA (rule): corta"
if is_review:
    answer = os.environ["STUB_REVIEW"]
print(json.dumps({"type": "result", "subtype": "success", "is_error": mode == "denied", "result": answer, "session_id": "native", "total_cost_usd": 0.0125, "num_turns": 1,
                  "usage": {"input_tokens": 5, "cache_read_input_tokens": 9000, "cache_creation_input_tokens": 700, "output_tokens": 33},
                  "modelUsage": {"b-model": {}, "a-model": {}}}, ensure_ascii=False))
'''
COLUMNS = {
    "tasks": "id,kind,objective,status,parent_id,cancel_requested,meta",
    "attempts": "id,task_id,provider,model,simulated,status,prompt_sha,prompt_chars,native_id,superseded_by,output,error_class,error,exit_code,usage,"
                "started_at>1 AND ended_at>=started_at AND abs(ended_at-started_at-duration_s)<0.01 AND pid>0 AND typeof(owner_pid)='integer'",
    "events": "task_id,attempt_id,type,data", "quota_obs": "provider,scope,window,unit,remaining,resets_at,state,source,raw",
    "session_summary": "project,session,upto,covered,text,source,updated_at>1", "notes": "kind,text,ref,closed_at,project,state,source", "accounts": "provider,label,fingerprint,confirmed,source"}


class LocalServer(BaseHTTPRequestHandler):
    """Both kinds of local servers, one chunk per piece."""
    protocol_version = "HTTP/1.1"
    asked: list = []

    def log_message(self, *_args):
        pass

    def do_GET(self):
        self.send_response(200 if self.path in ("/api/tags", "/v1/models") else 404)
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"{}")

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        type(self).asked.append((self.path, body))
        if body["model"] == "missing":
            self.send_response(404)
            self.send_header("Content-Length", "9")
            self.end_headers()
            self.wfile.write(b"not found")
            return
        self.send_response(200)
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        if self.path == "/api/chat":
            lines = [{"message": {"content": "Año "}}, {"message": {"content": "nuevo"}}, {"message": {"content": ""}, "done": True, "prompt_eval_count": 21, "eval_count": 4}]
            text = "".join(json.dumps(line, ensure_ascii=False) + "\n" for line in lines)
        else:
            lines = [{"choices": [{"delta": {"content": "uno"}}]}, {"choices": [{"delta": {"content": " dos"}}]}, {"choices": [], "usage": {"prompt_tokens": 7, "completion_tokens": 2}}]
            text = "".join(f"data: {json.dumps(line)}\n\n" for line in lines) + "data: [DONE]\n\n"
        raw = text.encode()
        for at in range(0, len(raw), 17):           # pieces cut anywhere, even inside a character
            piece = raw[at:at + 17]
            self.wfile.write(b"%x\r\n%s\r\n" % (len(piece), piece))
        self.wfile.write(b"0\r\n\r\n")


def install_program(path: Path, code: str) -> bool:
    """Make a program of some Python code. A script is not enough on Windows, where the real ones are programs."""
    if os.name != "nt":
        path.write_text(f"#!{sys.executable}\n{code}", encoding="utf-8")
        path.chmod(0o755)
        return True
    try:
        import pip
    except ImportError:
        return False
    launcher = Path(pip.__file__).parent / "_vendor" / "distlib" / "t64.exe"
    if not launcher.is_file():
        return False
    script = io.BytesIO()
    with zipfile.ZipFile(script, "w") as z:
        z.writestr("__main__.py", code)
    path.with_suffix(".exe").write_bytes(launcher.read_bytes() + f'#!"{sys.executable}"\n'.encode() + script.getvalue())
    return True


def install_clients(folder: Path, names=("claude", "agy")) -> bool:
    """Put the simulated clients in a folder."""
    folder.mkdir()
    return all([install_program(folder / name, CLIENT) for name in names])


class Sending(unittest.TestCase):
    """What a test needs to ask the same to both programs."""
    CLIENTS = ("claude", "agy")

    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.addClassCleanup(tmp.cleanup)
        cls.tmp = Path(tmp.name).resolve()
        cls.clients = cls.tmp / "clients"
        if not install_clients(cls.clients, cls.CLIENTS):
            raise unittest.SkipTest("There is no launcher for the simulated clients")
        # Halfway through its window whatever the time is, because the pace of a plan counts for the automatic choice.
        cls.reset = (datetime.now(timezone.utc) + timedelta(hours=3)).strftime("%I%p").lstrip("0").lower()
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), LocalServer)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        cls.addClassCleanup(cls.server.server_close)
        cls.addClassCleanup(cls.server.shutdown)

    def home(self, language="en", account=True, **config) -> Path:
        home = Path(tempfile.mkdtemp(dir=self.tmp))
        (home / "notes").mkdir()
        port = self.server.server_address[1]
        local = [{"name": "mine", "model": "m", "style": "ollama", "vision": False, "url": f"http://127.0.0.1:{port}"},
                 {"name": "other", "model": "m2", "style": "openai", "vision": False, "url": f"http://127.0.0.1:{port}/v1"},
                 {"name": "gone", "model": "missing", "style": "ollama", "vision": False, "url": f"http://127.0.0.1:{port}"},
                 {"name": "down", "model": "m", "style": "ollama", "vision": False, "url": "http://127.0.0.1:9"}]
        every = {"enabled": True, "data": ["personal", "public"]}
        settings = {"language": language, "allow_commercial": True, "local_models": local,
                    "providers": {name: every for name in ("claude", "agy", "agy-claude", "mine", "other", "down")} | {"gone": {**every, "auto": False}}, **config}
        (home / "config.json").write_text(json.dumps(settings), encoding="utf-8")
        with Store(home / "chorastra.db").tx() as c:
            if account:
                c.execute("INSERT INTO accounts(provider,label,fingerprint,confirmed,source,observed_at) VALUES('agy','main','Gemini Models=2030-01-05T00:00:00Z',1,'test',1)")
            for n in range(3):                      # what earlier calls cost
                c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at) VALUES(?,'ask','x','completed',1,1)", (f"T-old{n}",))
                c.execute("INSERT INTO attempts(id,task_id,provider,status,prompt_chars,started_at,ended_at,usage) VALUES(?,?,'claude','succeeded',40,1,2,?)",
                          (f"A-old{n}", f"T-old{n}", json.dumps({"input_total": 12_345 + n, "output": 5})))
        return home

    def environment(self, home, **env):
        """Nothing of a real client can be reached from here."""
        ours = ("CLAUDE", "CODEX", "ANTIGRAVITY", "AGY", "CHORASTRA", "ORQ")
        plain = ("NO_COLOR", "FORCE_COLOR", "COLORTERM", "WT_SESSION", "TERM", "TERM_PROGRAM", "PATH")
        base = {k: v for k, v in os.environ.items() if not k.upper().startswith(ours) and k.upper() not in plain}
        system = [p for p in os.environ["PATH"].split(os.pathsep) if "system32" in p.lower()] if os.name == "nt" else ["/usr/bin", "/bin"]
        return base | {"PATH": os.pathsep.join([str(self.clients), *system]), "CHORASTRA_HOME": str(home), "PYTHONPATH": str(ROOT), "CHORASTRA_PYTHON": sys.executable,
                       "STUB_NOTES": str(home / "notes"), "STUB_RESET": self.reset, "STUB_REVIEW": "**VERDICT: PASS**\n\nTodo bien.", "SOME_TOKEN": "x", "ANTHROPIC_API_KEY": "x", "COLUMNS": "100", **env}

    def ask(self, command, home, args, before=None, stdin_text=None, **env):
        if before:
            before(home)
        if stdin_text is None:
            process = subprocess.Popen([*command, *args], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=ROOT, env=self.environment(home, **env))
            out, err = process.communicate(timeout=60)
        else:
            process = subprocess.Popen([*command, *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=ROOT, env=self.environment(home, **env))
            out, err = process.communicate(stdin_text.encode("utf-8"), timeout=60)
        return process.pid, self.trace(home, process.returncode, out, err)

    def trace(self, home, code, out, err):
        """All that a question leaves behind, without what changes every time."""
        ids, found = {}, {"code": code, "out": out.decode(), "err": err.decode()}
        with closing(sqlite3.connect(home / "chorastra.db")) as c:
            for table, columns in COLUMNS.items():
                found[table] = c.execute(f"SELECT {columns} FROM {table} ORDER BY rowid").fetchall()
        found["files"] = {path.relative_to(home).as_posix(): path.read_text(encoding="utf-8") for path in sorted((home / "runs").rglob("*")) if path.is_file()}
        found["settings"] = sorted((re.sub(r"-[^-]*\.json$", "", path.name), path.read_bytes().decode()) for path in [home / "config.json", *(home / "backups").glob("*.json")])
        notes = [json.loads(path.read_text(encoding="utf-8")) for path in (home / "notes").iterdir()]
        found["calls"] = sorted(json.dumps(note, ensure_ascii=False) for note in notes)
        attempts = [row[0] for row in found["attempts"]]

        def clean(value):
            if isinstance(value, dict):
                return {clean(key): clean(item) for key, item in value.items()}
            if isinstance(value, (list, tuple)):
                return [clean(item) for item in value]
            if not isinstance(value, str):
                return value
            value = value.replace(str(home).replace("\\", "\\\\"), "<home>").replace(str(home), "<home>")
            value = re.sub(r"[AT]-\d{8}-\d{6}-[0-9a-f]{6}", lambda m: ids.setdefault(m[0], f"<A{attempts.index(m[0])}>" if m[0] in attempts else "<T>"), value)
            value = re.sub(r'("(?:owner_)?pid": )\d+', r"\1<pid>", value)
            value = re.sub(r"(process |proceso |pid )\d+", r"\1<pid>", value)
            value = re.sub(r'"((?:created|updated|started|ended)_at|duration_s)": [\d.]+', r'"\1": <time>', value)
            value = re.sub(r'"elapsed_s": [\d.]+', '"elapsed_s": <s>', value)
            value = re.sub(r"local_seconds(\W+)[\d.]+", r"local_seconds\1<s>", value)
            return re.sub(r"\b\d+[.,]\d+ ?s\b", "<s>", value)
        found = clean(found)
        if len(attempts) > 4:                    # several clients at once take turns in any order
            found["events"].sort(key=str)
            found["quota_obs"].sort(key=str)
        return found

    def owner(self, home):
        with closing(sqlite3.connect(home / "chorastra.db")) as c:
            return c.execute("SELECT DISTINCT owner_pid FROM attempts WHERE id NOT LIKE '%old%'").fetchall()

    TRIES = 1               # how many times two answers may differ, where they also depend on other programs

    def compare(self, cases, same_command=True):
        """Each case is a dictionary: what to ask, and optionally the settings, the environment and what comes before."""
        def both(numbered):
            key, case = numbered
            for _ in range(self.TRIES if support_expected.MODE == "live" else 1):
                sides = once(key, case)
                if sides[0][0] == sides[1][0]:
                    break
            return sides

        def once(key, case):
            sides = support_expected.Sides(self, key)
            for command in sides.of(PYTHON, [str(RUST)]):
                home, env = self.home(**case.get("config", {})), case.get("env", {})
                env = {"CHORASTRA_PYTHON": sys.executable if command is PYTHON else "no-such-python", **env}
                pid, trace = self.ask(command, home, [*case.get("command", ["ask"]), *case["args"]], case.get("before"), stdin_text=case.get("stdin"), **env)
                sides.append((trace, self.owner(home) in ([], [(pid,)])))
            return sides
        with ThreadPoolExecutor(6) as pool:
            for case, ((python, _), (rust, is_owner)) in zip(cases, pool.map(both, support_expected.numbered(self, cases))):
                with self.subTest(**case):
                    is_internal = case.get("local") or any(
                        name.endswith("argv.json") and ("chorastra.fake" in text or "--fake-call" in text)
                        for trace in (python, rust) for name, text in trace["files"].items()
                    )
                    if is_internal:          # local/fake run inside each runtime's own helper binary
                        for trace in (python, rust):
                            trace["files"] = {name: text for name, text in trace["files"].items() if not name.endswith("argv.json")}
                    self.maxDiff = 6000
                    if case.get("code") == 2:      # both programs ask the client before one of them refuses
                        for trace in (python, rust):
                            del trace["calls"], trace["quota_obs"]
                    for part in python:
                        self.assertEqual(python[part], rust[part], part)
                    self.assertEqual(python["code"], case.get("code", 0), python["err"])
                    if case.get("owned", True):
                        self.assertTrue(is_owner, "another process sent it")


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestAsk(Sending):
    def test_official_clients_are_called_the_same(self):
        self.compare([
            {"args": ["¿Qué es «esto»?\n\nuna línea", "-p", "claude"]},
            {"args": ["hola", "-p", "claude", "-m", "opus", "--effort", "none", "--json"], "config": {"language": "es"}},
            {"args": ["hola", "-p", "claude", "--data", "public"], "config": {"claude_lean": False, "model_defaults": {}}},
            {"args": ["hola", "-p", "claude"], "config": {"claude_system_prompt": "Be brief", "model_defaults": {"claude": {"ask": "haiku", "*": "opus"}}}},
            {"args": ["hola", "-p", "agy"], "config": {"language": "es"}},
            {"args": ["/hola \"quoted\" \\ back", "-p", "agy", "--effort", "max", "-m", "neon"]},
            {"args": ["-1 is a number?", "-p", "agy-claude"]},
            {"args": [" - uno", "-p", "agy-claude", "--effort", "medium"]},
            {"args": ["x" * 9000, "-p", "agy"]},
            {"args": ["hola", "-p", "claude", "-p", "agy", "-p", "mine"], "local": True, "config": {"language": "es"}},
            {"args": ["uno", "--and", " dos ", "--y", "tres", "-p", "claude", "--plain"]},
        ])

    def test_failures_are_recorded_the_same(self):
        failing = [{"args": ["hola", "-p", name], "env": {"STUB_MODE": mode}, "code": 3, "config": {"language": language}}
                   for name, language in (("claude", "en"), ("agy", "es")) for mode in ("limit", "silent", "noise", "denied")]
        self.compare([*failing, {"args": ["hola", "-p", "claude"], "env": {"STUB_MODE": "usage-fails"}}])

    def test_what_cannot_be_sent_is_explained_by_the_engine(self):
        def busy(home):
            with Store(home / "chorastra.db").tx() as c:
                c.execute("UPDATE attempts SET started_at=?", (time.time(),))
        refused = {"code": 2}
        self.compare([
            {"args": ["hola", "-p", "claude"], "env": {"STUB_MODE": "signed-out"}, **refused},
            {"args": ["hola", "-p", "claude"], "env": {"STUB_MODE": "low"}, **refused},
            {"args": ["hola", "-p", "agy"], "env": {"STUB_MODE": "low"}, **refused},
            {"args": ["hola", "-p", "claude", "--data", "work"], **refused},
            {"args": ["hola", "-p", "claude"], "config": {"allow_commercial": False}, **refused},
            {"args": ["hola", "-p", "claude"], "config": {"burst_max_commercial": 3}, "before": busy, **refused},
            {"args": ["hola", "-p", "claude"], "config": {"daily_input_budget": {"claude": 40_000}}, "before": busy, **refused},
            {"args": ["hola", "-p", "claude"], "env": {"CLAUDECODE": "1"}, **refused},
            {"args": ["hola", "-p", "claude"], "env": {"CHORASTRA_DEPTH": "1"}, **refused},
            {"args": ["hola", "-p", "claude", "-p", "agy", "-m", "opus"], **refused},
            {"args": ["hola", "-p", "nobody"], **refused},
            {"args": ["hola", "-p", "claude", "-m", "-x"], **refused},
        ])

    def test_the_reserve_can_be_used_when_asked(self):
        self.compare([{"args": ["hola", "-p", name, "--use-reserve"], "env": {"STUB_MODE": "low"}} for name in ("claude", "agy")])

    def test_local_models_answer_the_same(self):
        self.compare([
            {"args": ["¿año?", "-p", "mine"], "local": True},
            {"args": ["hola", "-p", "other", "--json"], "local": True},
            {"args": ["hola", "-p", "mine", "-p", "other", "-m", "x"], "code": 2},
            {"args": ["hola", "-p", "gone"], "local": True, "code": 3, "config": {"language": "es"}},
            {"args": ["hola", "-p", "mine", "-m", "special"], "local": True},
        ])
        self.assertGreaterEqual(len(support_expected.asked_the_same(self, LocalServer.asked)), 4)

    def test_a_server_that_is_down_is_said_so(self):
        home = self.home()
        _, trace = self.ask([str(RUST)], home, ["ask", "hola", "-p", "down"])
        self.assertEqual((trace["code"], trace["attempts"][-1][11]), (3, "unavailable"), trace)

    def test_simulated_providers_end_the_same(self):
        self.compare([
            *({"args": ["hola", "-p", f"fake:{behavior}"], "code": code} for behavior, code in (("ok", 0), ("fail", 3), ("ratelimit", 3), ("refusal", 3), ("stream", 0), ("nest", 0))),
            {"args": ["hola", "-p", "fake", "-p", "fake:fail", "-p", "fake:ratelimit"], "code": 3},
            {"args": ["hola", "-p", "fake:fail", "-p", "fake:ratelimit"], "code": 3},
            {"args": ["hola", "-p", "fake:slow", "--timeout", "1"], "code": 3},
            {"args": ["hola", "-p", "fake:slow", "--timeout=1.5"], "code": 3, "config": {"language": "es"}},
        ])

    def test_what_a_client_leaves_behind_is_ended(self):
        for command in ([str(RUST)], *([PYTHON] if os.name == "nt" and support_expected.ANSWERS else [])):
            home = self.home()
            started = time.monotonic()
            _, trace = self.ask(command, home, ["ask", "hola", "-p", "fake:orphan", "--timeout", "2"])
            self.assertLess(time.monotonic() - started, 30)
            self.assertEqual(trace["attempts"][-1][5], "timeout")
            left = int(next((home / "runs").rglob("nieto.pid")).read_text())
            self.assertFalse(is_running(left), command)

    def test_a_question_can_be_cancelled_from_outside_and_with_the_keyboard(self):
        def cancel(home, _process):
            with closing(sqlite3.connect(home / "chorastra.db", timeout=30)) as c, c:
                c.execute("UPDATE tasks SET cancel_requested=1 WHERE status='running'")

        def interrupt(_home, process):
            press_ctrl_c(process)
        for stop in (cancel, interrupt):
            with self.subTest(stop=stop.__name__):
                home = self.home()
                console = {"creationflags": subprocess.CREATE_NO_WINDOW} if os.name == "nt" else {}
                process = subprocess.Popen([str(RUST), "ask", "hola", "-p", "fake:slow"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=ROOT, env=self.environment(home), **console)
                pid = wait_for_attempt(home)
                stop(home, process)
                process.communicate(timeout=30)
                self.assertEqual(process.returncode, 3)
                with closing(sqlite3.connect(home / "chorastra.db")) as c:
                    self.assertEqual(c.execute("SELECT status FROM tasks WHERE id NOT LIKE '%old%'").fetchall(), [("cancelled",)])
                self.assertFalse(is_running(pid))

    def test_a_password_in_the_question_is_not_in_the_recorded_command(self):
        home = self.home()
        self.ask([str(RUST)], home, ["ask", "my secret words", "-p", "agy"])
        recorded = next((home / "runs").rglob("argv.json")).read_text(encoding="utf-8")
        self.assertNotIn("secret", recorded)
        self.assertIn("--sandbox", recorded)


def press_ctrl_c(process) -> None:
    """Interrupt a program; on Windows it needs a console of its own."""
    if os.name != "nt":
        return process.send_signal(signal.SIGINT)
    press = ("import ctypes, sys, time; k = ctypes.windll.kernel32; k.FreeConsole(); ok = k.AttachConsole(int(sys.argv[1])); "
             "keep = ctypes.WINFUNCTYPE(ctypes.c_int, ctypes.c_uint)(lambda _: 1); "
             "k.SetConsoleCtrlHandler(keep, 1); ok = ok and k.GenerateConsoleCtrlEvent(1, 0); time.sleep(.5); sys.exit(not ok)")
    subprocess.run([sys.executable, "-c", press, str(process.pid)], check=True, creationflags=subprocess.CREATE_NO_WINDOW)


def wait_for_attempt(home) -> int:
    for _ in range(200):
        with closing(sqlite3.connect(home / "chorastra.db", timeout=30)) as c:
            row = c.execute("SELECT pid FROM attempts WHERE status='running'").fetchone()
        if row:
            return row[0]
        time.sleep(0.05)
    raise AssertionError("it never started")


def is_running(pid: int) -> bool:
    for _ in range(40):
        if os.name == "nt":
            listed = subprocess.run(["tasklist", "/FI", f"PID eq {pid}", "/NH"], capture_output=True, text=True, errors="replace").stdout
            alive = str(pid) in listed
        else:
            stat = Path(f"/proc/{pid}/stat")
            alive = stat.exists() and stat.read_text().rsplit(")", 1)[1].split()[0] != "Z"
        if not alive:
            return False
        time.sleep(0.1)
    return True


if __name__ == "__main__":
    unittest.main()
