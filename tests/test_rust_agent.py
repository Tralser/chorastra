"""An agent must do and record what is known: every case starts from the same folder, and at the end the answers, the files and
the database are compared with the ones kept in `tests/expected`.

The official clients are replaced by a script that changes some files and notes how it was called, so nothing real is asked."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest import mock

from tests import test_rust_ask
from tests.example_data import Store
from tests.test_rust_commands import ROOT, RUST
from tests.test_rust_review import GIT, clean, steady, write

CLIENT = r'''
import json, os, sys, time
name, args = os.path.basename(sys.argv[0]).split(".")[0], sys.argv[1:]
sys.stdout.reconfigure(encoding="utf-8", newline="\n"); sys.stderr.reconfigure(encoding="utf-8")
text = sys.stdin.buffer.read().decode("utf-8") if name == "claude" or (name == "codex" and "app-server" not in args and "status" not in args and "--status" not in args and "usage" not in args) else ""
skip = ("CHORASTRA_TASK", "CHORASTRA_ATTEMPT")
note = {"name": name, "args": args, "input": text.replace("\r\n", "\n"), "cwd": os.getcwd(), "env": sorted(k.upper() for k in os.environ if k not in skip)}
with open(os.path.join(os.environ["STUB_NOTES"], f"{time.time_ns()}-{os.getpid()}.json"), "w", encoding="utf-8") as f:
    json.dump(note, f)
mode, works = os.environ.get("STUB_MODE", "ok"), ("stream-json" in args and "--include-partial-messages" not in args) or (name == "codex" and "--ask-for-approval" in args)
if mode == "limit":
    print("HTTP 429: too many requests", file=sys.stderr); sys.exit(1)
answer = os.environ.get("STUB_ANSWER", "Done.\n\n- **one** \u00f1\n\nMEMORIA(decision): use stubs")
if works:
    for path, content in json.loads(os.environ.get("STUB_FILES", "{}")).items():
        if content is None:
            if os.path.exists(path):
                os.remove(path)
            continue
        os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(content)
if name == "agy":
    result = {"status": "SUCCESS", "response": "" if mode == "denied" else answer, "conversation_id": "conv", "denied_actions": [{"action": "run"}] if mode == "denied" else [],
              "usage": {"input_tokens": 1200, "cache_read_tokens": 300, "output_tokens": 45, "thinking_tokens": 5}}
    if works:
        print(json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "ACTIVE", "tool_name": "view"}}))
        result = {"event": "result", "result": result}
    print(json.dumps(result))
    if works:
        print("bye")
    sys.exit()
if name == "codex":
    if "app-server" in args:
        for line in sys.stdin:
            told = json.loads(line)
            if "id" not in told:
                continue
            if told["id"] == 1:
                print(json.dumps({"id": 1, "result": {"userAgent": "stub"}}), flush=True)
            else:
                week = {"usedPercent": 30, "windowDurationMins": 10080, "resetsAt": 1893456000}
                short = {"usedPercent": 12.5, "windowDurationMins": 300}
                print(json.dumps({"id": 2, "result": {"rateLimits": {"primary": short, "secondary": week}}}), flush=True)
        sys.exit()
    if works:
        print(json.dumps({"type": "item.completed", "item": {"type": "file_change", "changes": [{"path": "main.py"}]}}))
    print(json.dumps({"type": "thread.started", "thread_id": "thr-agent"}))
    print(json.dumps({"type": "item.completed", "item": {"type": "agent_message", "text": answer}}, ensure_ascii=False))
    print(json.dumps({"type": "turn.completed", "usage": {"input_tokens": 900, "cached_input_tokens": 200, "output_tokens": 25, "reasoning_output_tokens": 4}}))
    sys.exit()
print(json.dumps({"type": "result", "subtype": "success", "is_error": False, "result": answer, "session_id": "native", "total_cost_usd": 0.01,
                  "usage": {"input_tokens": 5, "cache_read_input_tokens": 9000, "cache_creation_input_tokens": 700, "output_tokens": 33}, "modelUsage": {"m": {}}}, ensure_ascii=False))
'''
MAIN = '"""Start."""\nimport os\n\n\ndef total_price(items):\n    """Add the price of every item."""\n    return sum(items)\n\n\nclass Cart:\n    """The things to buy."""\n\n    @property\n    def size(self):\n        return 0\n'
SMALL = {"main.py": MAIN.encode(), "README.md": b"# Shop\r\n\r\nA shop.\r\n", "src/deep/tax.py": b"RATE = 2\n", "logo.bin": b"\0\1", ".env": b"KEY=1\n", "a\u00f1o.txt": "\u00f1\n".encode(), "build/x.py": b"1\n", "same.txt": b"same\n", "latin.txt": b"caf\xe9\r\nb\r\n"}
PAD = "".join(f"value_{n} = {n}\n" for n in range(700))
LARGE = SMALL | {f"pkg/mod{n:03}.py": f"def helper_{n}():\n    return {n}\n".encode() for n in range(130)} | {
    "pkg/zeta/long_file.py": f"{PAD}\n\ndef read_quota(name):\n    '''Read what is left of a plan.'''\n    if name:\n        def inner(): return None\n    return name\n{PAD}".encode(),
    "pkg/lines.py": b"def lines():\n    # quota\n    return 1\n", "tests/test_quota.py": b"def test_read_quota():\n    read_quota('x')\n", "docs/notes.md": ("words\n" * 30 + "the read_quota function\n" + "more\n" * 30).encode(),
    "pkg/broken.py": b"def read_quota(:\n", "secrets/quota.txt": b"read_quota\n"}
TEXT = "some more words of text\n"
WIDE = LARGE | {
    "docs/long.md": (TEXT * 19 + "read_quota\n" + TEXT * 16 + "read_quota\n" + TEXT * 300).encode(), "docs/parse.txt": b"how to parse\n",
    "one.py": b"def parse_alpha():\n    return 1\n", "two.py": b"def parse_beta():\n    return 2\n",
    "a/test_z.py": ("def test_one():\n    big_total()\n" + "    x = 1\n" * 1200).encode(), "z.py": ("def one():\n    big_total()\n" + "    x = 1\n" * 1300).encode()}
CHANGE = "main.py\n<<<<<<< SEARCH\n    return sum(items)\n=======\n    return round(sum(items), 2)\n>>>>>>> REPLACE\nIt rounds now."
FORMS = """I will.
**main.py**
```python
<<<<<<< SEARCH


import os

=======
import sys
>>>>>>> REPLACE
```
<<<<<<< SEARCH
class Cart:
=======
class Basket:
>>>>>>> REPLACE
<<<FILE: new/one.txt>>>
one
<<<END>>>
<<<FILE: new/one.txt>>>
two
<<<END>>>
<<<DELETE: src/deep/tax.py>>>
<<<DELETE: no.txt>>>
<<<PATCH: README.md>>>
<<<SEARCH>>>
A shop.
<<<REPLACE>>>
A big shop.
<<<END>>>
same.txt
<<<<<<< SEARCH
=======
same
>>>>>>> REPLACE
latin.txt
<<<<<<< SEARCH
b
=======
B
>>>>>>> REPLACE
"""
BLOCKED = "".join(f"{path}\n<<<<<<< SEARCH\n{old}=======\nnew\n>>>>>>> REPLACE\n" for path, old in (
    ("../out.txt", ""), ("/etc/x.txt", ""), ("C:/x.txt", ""), ("C:x.txt", ""), (".git/config.txt", ""), (".env", ""), ("main.py", "return\n"), ("main.py", "nowhere\n"), ("no.py", "x\n"),
    ("docs/x.txt", ""), ("src/deep/other.md", ""), ("main.py", "return 0\n")))


class Models(BaseHTTPRequestHandler):
    """A local server where the name of each model is the key of its answer."""
    answers: dict = {}
    asked: dict = {}

    def log_message(self, *_args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.asked.setdefault(body["model"], []).append(body)
        answer = self.answers[body["model"]]
        if isinstance(answer, list):                # a different one each time
            answer = answer[min(len(self.asked[body["model"]]), len(answer)) - 1]
        if isinstance(answer, dict):                # another one for plans
            answer = answer["plan" if "Return only a work plan" in json.dumps(body) else "step"]
        if answer is None:
            self.send_response(429)
            self.send_header("Content-Length", "0")
            return self.end_headers()
        raw = json.dumps({"message": {"content": answer}, "done": True, "prompt_eval_count": 21, "eval_count": 4}).encode() + b"\n"
        self.send_response(200)
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)


class Launching(unittest.TestCase):
    """What a test needs to launch agents."""
    CLIENT, ANSWER, SERVER, CLIENTS = CLIENT, CHANGE, Models, ("claude", "agy")

    @classmethod
    def setUpClass(cls):
        cls.tmp = Path(tempfile.mkdtemp()).resolve()
        cls.addClassCleanup(clean, cls.tmp)
        with mock.patch.object(test_rust_ask, "CLIENT", cls.CLIENT):
            if not test_rust_ask.install_clients(cls.tmp / "clients", cls.CLIENTS):
                raise unittest.SkipTest("There is no launcher for the simulated clients")
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), cls.SERVER)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        cls.addClassCleanup(cls.server.server_close)
        cls.addClassCleanup(cls.server.shutdown)

    def start(self, root: Path, case: dict, key: str) -> tuple[Path, Path]:
        home, repo = root / case.get("home", ".state"), root / "my shop"
        (home / "notes").mkdir(parents=True)
        every = {"enabled": True, "data": ["personal", "public"]}
        local = [{"name": "mine", "model": key, "style": "ollama", "vision": False, "url": f"http://127.0.0.1:{self.server.server_address[1]}"}]
        config = {"language": "en", "allow_commercial": True, "local_models": local, "providers": {name: every for name in ("claude", "agy", "mine")}} | case.get("config", {})
        (home / "config.json").write_text(json.dumps(config), encoding="utf-8")
        rules = {"web": {"umbral_tokens": None, "modo": "edicion"} | case.get("rules", {})}
        (home / "permisos.json").write_text(json.dumps(rules), encoding="utf-8")
        if case.get("memory"):
            (home / "proyectos" / "web").mkdir(parents=True)
            (home / "proyectos" / "web" / "instrucciones.md").write_text("Short names.\n", encoding="utf-8")
        write(home, case.get("home_files", {}))
        write(repo, case.get("files", SMALL))
        if case.get("git", True):
            self.git(repo, "init", "-q")
            if case.get("commit", True):
                self.git(repo, "add", "-f", ".")
                self.git(repo, "commit", "-qm", "start")
        write(repo, case.get("later", {}))
        with Store(home / "chorastra.db").tx() as c:
            for n in range(3):                      # what earlier calls cost
                c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at) VALUES(?,'ask','x','completed',1,1)", (f"T-old{n}",))
                c.execute("INSERT INTO attempts(id,task_id,provider,status,prompt_chars,started_at,ended_at,usage) VALUES(?,?,'claude','succeeded',40,1,2,?)",
                          (f"A-old{n}", f"T-old{n}", json.dumps({"input_total": 12_345 + n, "output": 5})))
            for sql in case.get("sql", ()):
                c.execute(sql)
        return home, repo

    def git(self, repo, *args):
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.org", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false", *args], cwd=repo, check=True, capture_output=True, env=os.environ | GIT)

    def environment(self, home, case):
        """Nothing of a real client can be reached from here."""
        ours = ("CLAUDE", "CODEX", "ANTIGRAVITY", "AGY", "CHORASTRA", "ORQ")
        plain = ("NO_COLOR", "FORCE_COLOR", "COLORTERM", "WT_SESSION", "TERM", "TERM_PROGRAM", "PATH")
        base = {k: v for k, v in os.environ.items() if not k.upper().startswith(ours) and k.upper() not in plain}
        system = [p for p in os.environ["PATH"].split(os.pathsep) if "system32" in p.lower()] if os.name == "nt" else ["/usr/bin", "/bin"]
        tools = [shutil.which("git"), sys.executable, *([shutil.which("rg")] if case.get("rg") else [])]
        folders = [str(self.tmp / "clients"), *(str(Path(tool).parent) for tool in tools if tool), *system]
        return base | GIT | {"PATH": os.pathsep.join(folders), "CHORASTRA_HOME": str(home), "PYTHONPATH": str(ROOT), "CHORASTRA_PYTHON": "no-such-python",
                             "STUB_NOTES": str(home / "notes"), "SOME_TOKEN": "x", "ANTHROPIC_API_KEY": "x", "COLUMNS": "100", "CHORASTRA_FICHA_AUTO": "0",
                             "PYTHONDONTWRITEBYTECODE": "1"} | case.get("env", {})

    def names(self, home: Path) -> dict[str, str]:
        """How to call some tasks and attempts. The rest get a number when they appear."""
        return {}

    def left(self, home: Path, repo: Path, said: list, key: str) -> dict:
        """Everything that was written and asked, without what is never the same twice."""
        ids = self.names(home)

        def settle(value):
            if isinstance(value, dict):
                return {settle(name): settle(item) for name, item in value.items()}
            if isinstance(value, (list, tuple)):
                return [settle(item) for item in value]
            if isinstance(value, bytes):
                value = value.decode("utf-8", "backslashreplace")
            if not isinstance(value, str):
                return value
            value = re.sub(r"[AT]-\d{8}-\d{6}-[0-9a-f]{6}|D-[0-9a-f]{10}\b", lambda m: ids.setdefault(m[0], f"<{m[0][0]}{len(ids)}>"), value)
            value = re.sub(r'("(?:owner_)?pid": |"duracion": |"local_seconds": |"seconds": ?|"duration_s": )[\d.]+', r"\1<n>", re.sub(r"(chorastra-hooks-)\w+", r"\1<n>", value))
            return re.sub(r"\b\d+\.\d+ ?s\b", "<s>", steady(value))
        with closing(sqlite3.connect(home / "chorastra.db")) as c:
            rows = {table: c.execute(f"SELECT {columns} FROM {table} WHERE {'task_id' if table != 'tasks' else 'id'} NOT LIKE '%old%' ORDER BY rowid").fetchall()
                    for table, columns in test_rust_ask.COLUMNS.items() if table in ("tasks", "attempts", "events")}
        found = settle({"said": said, **rows})
        notes = [json.loads(path.read_text(encoding="utf-8")) for path in sorted((home / "notes").iterdir())]
        found["calls"] = settle(notes)
        found["models"] = settle(Models.asked.pop(key, []))
        for name, folder in (("home", home), ("repo", repo)):
            files = {path.relative_to(folder).as_posix(): path.read_bytes() if path.is_file() else b"" for path in sorted(folder.rglob("*"))
                     if ".git" not in path.relative_to(folder).parts and path.relative_to(folder).parts[0] != "notes" and "chorastra.db" not in path.name}
            found[name] = {settle(path): settle(content.replace(b"\r\n", b"\n") if path.startswith("runs/") else content) for path, content in files.items() if not (path.endswith("argv.json") and (found["models"] or b"chorastra.fake" in content or b"--fake-call" in content))}
        found["trees"] = sorted(settle(subprocess.run(["git", "worktree", "list"], cwd=repo, capture_output=True).stdout).splitlines())
        return found

    def both(self, n: int, case: dict) -> list:
        out = support_expected.Sides(self, n)
        for program in out.of([str(RUST)]):
            key = f"model-{n}"
            Models.answers[key] = case.get("answer", self.ANSWER)
            root = self.tmp / f"{self.id().rsplit('.', 1)[-1][:12]}{n}"
            (home, repo), said, tasks = self.start(root, case, key), [], []
            for at, step in enumerate(case["steps"]):
                case.get("before", {}).get(at, lambda *_: None)(home, repo)
                look = step[-1] if isinstance(step[-1], dict) else {}
                args = [str(repo / word[2:]) if word.startswith("@/") else tasks[int(word[1:])] if re.fullmatch(r"#\d", word) else word for word in step if isinstance(word, str)]
                env = self.environment(home, case) | look
                result = subprocess.run([*program, *args], capture_output=True, env=env, cwd=ROOT, timeout=60, stdin=subprocess.DEVNULL)
                said.append([result.returncode, result.stdout.decode(), result.stderr.decode()])
                with closing(sqlite3.connect(home / "chorastra.db")) as c:
                    tasks = [row[0] for row in c.execute("SELECT id FROM tasks WHERE kind IN ('agent', 'plan', 'delegate') AND id NOT LIKE '%old%' ORDER BY rowid")]
            out.append(self.left(home, repo, said, key))
            clean(root)
        return out

    def compare(self, *cases):
        """A case has the steps, and what is there before. In a step `@/` is the folder of the project and `#0` the first task."""
        with ThreadPoolExecutor(6) as pool:
            for case, (known, got) in zip(cases, pool.map(lambda item: self.both(*item), support_expected.numbered(self, cases))):
                with self.subTest(**{name: value for name, value in case.items() if name != "files"}):
                    self.maxDiff = 4000
                    for part in known:
                        self.assertEqual(known[part], got[part], part)
                    self.assertEqual([code for code, *_ in known["said"]], case.get("codes", [0] * len(case["steps"])), known["said"])


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestAgent(Launching):
    def test_a_client_answers_with_the_changes(self):
        do = lambda *more, provider="claude", task="Round total_price in main.py": ["agent", "@/", task, "-p", provider, "--project", "web", *more]
        answer = lambda text, **more: {"env": {"STUB_ANSWER": text, "STUB_FILES": '{"main.py": "x = 1\\n"}'}, **more}
        self.compare(
            {"steps": [do(), ["changes", "#0"]], "memory": True, "later": {"main.py": MAIN.encode() + b"# mine\n", "two words.txt": b"x"}, **answer(CHANGE)},
            {"steps": [do("--model", "sonnet", "--effort", "none", "--session", "s", "--handoff", " It is ready. ", provider="agy")], **answer(FORMS), "config": {"language": "es"}},
            {"steps": [["agent", "@/src/deep", "Change RATE", "-p=agy", "--project=web", "--allow-path", "tax.py", {"FORCE_COLOR": "1", "COLUMNS": "60"}]], **answer("tax.py\n<<<<<<< SEARCH\nRATE = 2\n=======\nRATE = 3\n>>>>>>> REPLACE\n")},
            # The answer does not do it, so right afterwards the client works by itself.
            {"steps": [do(), do(), do()], "codes": [1, 0, 1], **answer("NEED: other.py")},
            {"steps": [do(provider="agy")], "codes": [1], **answer(CHANGE + "\n" + BLOCKED)},
            {"steps": [do("--mode", "plan"), ["approve-plan", "#0", "--confirm-spend"]], **answer("The plan:\n\n- **round** it\n- MEMORIA(next): test it")},
            {"steps": [do("--mode", "ask")], "codes": [1], **answer("  NEED: other.py " + "x" * 200)},
            {"steps": [do(provider="agy")], "codes": [1], "env": {"STUB_MODE": "limit"}},
            {"steps": [do("--mode", "read", task="Look")], "files": {"a.py": b"x = 1\n"}, "git": False},
            # They do not fit whole in one call.
            {"steps": [do(provider="agy", task="Change big.py")], "files": {"big.py": b"x = 1\n" * 4780}, "env": {"STUB_FILES": '{"big.py": "x"}'}},
            {"steps": [do(task="Change a.py and b.py")], "files": {"a.py": b"x = 1\n", "b.py": b"x = 1\n" * 5100}, "env": {"STUB_FILES": '{"b.py": "x"}'}},
            # What it proposes over the work of another task is done in the same copy.
            {"steps": [do(), do("--mode", "plan", "--continue-copy", "#0"), ["approve-plan", "#1", "--confirm-spend"], ["changes", "#2"]], **answer(CHANGE)},
        )

    def test_a_client_works_by_itself(self):
        files = {"STUB_FILES": json.dumps({"main.py": MAIN.replace("0", "1"), "src/deep/tax.py": None, "docs/new.md": "new\n"})}
        do = lambda *more, provider="claude", task="Improve it": ["agent", "@/", task, "-p", provider, "--project", "web", *more]
        self.compare(
            {"steps": [do("--full-agent", "--effort", "none"), ["agent", "@/", "Go on", "--project", "web", "--full-agent", "--continue-copy", "#0"]], "env": files, "memory": True},
            {"steps": [do(provider="agy")], "env": files, "files": LARGE},
            {"steps": [do("--model=opus", "--deny-path", "docs/**", "--deny-path", "docs/**")], "env": files, "rules": {"herramientas": ["Edit", "Read"], "allow_paths": ["src/**"], "deny_paths": ["*.lock"]}},
            {"steps": [do("--mode", "read", "--data", "public", provider="agy")], "config": {"agent_direct": False}},
            {"steps": [do(provider="agy")], "codes": [1], "env": {"STUB_MODE": "denied"}, "config": {"agent_direct": False}},
            {"steps": [do(task="-- strange", provider="agy")], "codes": [1]},
            {"steps": [do("--timeout", "20", provider="agy", task="Change big.json")], "env": files, "files": {"big.json": ('{"a": "b"}\n' * 2000).encode()}},
            {"steps": [do(provider="agy", task="/fix main.py")], "env": files, "git": False, "home": "data", "config": {"agent_direct": False}},
        )

    def test_a_local_model_answers_with_the_changes(self):
        do = lambda task, *more: ["agent", "@/", task, "-p", "mine", "--project", "web", *more]
        quota = do("Explain what is left of each plan in read_quota and long_file.py")
        self.compare(
            {"steps": [do("Round total_price in main.py", "--session", "s"), ["apply", "#0", "--yes"]], "memory": True},
            {"steps": [do("Do all of it")], "answer": FORMS, "git": False},
            {"steps": [do("Do all of it", "--deny-path", "docs/*", "--allow-path", "*.py", "--allow-path", "docs/**")], "answer": BLOCKED},
            {"steps": [do("Do nothing")], "answer": "same.txt\n<<<<<<< SEARCH\n=======\nsame\n>>>>>>> REPLACE\n", "codes": [1]},
            {"steps": [do("Do nothing")], "answer": "There is nothing to do.", "codes": [1]},
            {"steps": [quota], "files": LARGE, "answer": "pkg/lines.py\n<<<<<<< SEARCH\n    return 1\n=======\n    return 2\n>>>>>>> REPLACE\n"},
            {"steps": [quota, do("Where is the quota read? See MOD007.py"), do("cambia la cuota de cada plan"), do("the 'words' of docs")], "files": LARGE, "rg": True, "rules": {"modo": "plan"}},
            {"steps": [do("add the price of every item"), do("helper_7 and helper_8 and lines"), do("nothing here matches zzzz")], "files": LARGE, "rules": {"modo": "preguntar"}},
            {"steps": [quota], "files": LARGE, "answer": "pkg/mod100.py\n<<<<<<< SEARCH\n=======\nnew\n>>>>>>> REPLACE\n", "codes": [1]},
            {"steps": [do("read_quota"), do("parse things"), do("big_total")], "files": WIDE, "rules": {"modo": "plan"}},
            {"steps": [do("Look"), do("Look at a.py, b.py, c.py, d.py and e.py")], "files": {f"{name}.py": b"x = 1\n" * 830 for name in "abcde"}, "rules": {"modo": "plan"}},
            {"steps": [do("fix util.py")], "files": {"first.py": b"1\n", "a/util.py": b"2\n", "b/util.py": b"3\n"}, "rules": {"modo": "plan"}},
        )

    def test_the_work_has_to_pass_the_checks_that_were_agreed_first(self):
        check = lambda says, wrong: f"CHECK: {says}\n```python\nfrom main import total_price\nif {wrong}:\n    raise SystemExit('It gives ' + str(total_price([1.234])))\n```\n"
        rounds, adds, twice = check("It rounds to cents", "total_price([1.234]) != 1.23"), check("It still adds", "total_price([1, 2]) != 3"), check("It gives the double", "total_price([1]) != 2")
        far = "CHECK: It starts another program\n```python\nimport subprocess\n```\n"
        deal = lambda *checks: {"env": {"STUB_ANSWER": "USES: `total_price(items)` in `main.py`\n\n" + "\n".join(checks)}}
        do = lambda *more, by="claude": ["agent", "@/", "Round total_price in main.py", "-p", "mine", "--project", "web", "--checks-by", by, *more]
        agree = lambda *more: ["approve-plan", "#0", "--confirm-spend", *more]
        again = lambda task, *more: ["try-again", task, "-p", "mine", *more]
        half = "main.py\n<<<<<<< SEARCH\n    return sum(items)\n=======\n    return round(sum(items), 1)\n>>>>>>> REPLACE\n"
        rest = "main.py\n<<<<<<< SEARCH\n    return round(sum(items), 1)\n=======\n    return round(sum(items), 2)\n>>>>>>> REPLACE\n"
        self.compare(
            {"steps": [do("--deny-path", "docs/**"), agree("--without-check", "3"), ["changes", "#1"]], **deal(rounds, adds, twice, far)},
            # What fails is told to whoever did it, who tries once more in the same copy.
            {"steps": [do(), agree(), ["changes", "#2"]], "answer": [half, rest], **deal(rounds, adds)},
            {"steps": [do(), agree()], "answer": [half, "I cannot."], "codes": [0, 1], **deal(rounds, adds)},
            # A check can be wrong, and then nobody has to obey it.
            {"steps": [do(), agree(), ["apply", "#1", "--yes"]], "answer": CHANGE + "\nWRONG CHECK 2: the task says nothing of a double", **deal(rounds, twice)},
            # Another model can correct it then, with the same checks.
            {"steps": [do(), agree(), again("#1", "--effort", "high"), ["changes", "#3"], again("#3")], "answer": [half, "I cannot.", rest], "codes": [0, 1, 0, 0, 2],
             **deal(rounds, adds)},
            {"steps": [again("T-none"), again("T-old1"), ["try-again", "T-old1"]], "codes": [2, 2, 2]},
            {"steps": [do()], "codes": [1], "env": {"STUB_ANSWER": "NO CHECKS: it is a matter of taste"}},
            {"steps": [do()], "codes": [1], "env": {"STUB_ANSWER": "I did it."}},
            {"steps": [do(), agree("--without-check", "1"), agree("--without-check", "7")], "codes": [0, 2, 2], **deal(rounds)},
            {"steps": [do(by="nobody"), do("--continue-copy", "T-old1")], "codes": [2, 2]},
        )

    def test_the_project_is_tested_afterwards(self):
        do = ["agent", "@/", "Round total_price in main.py", "-p", "mine", "--project", "web"]
        known = lambda code, *more: {"rules": {"pruebas": ["python", "-c", code, *more]}}
        self.compare(
            {"steps": [do, ["apply", "#0"]], "codes": [0, 3], **known("import main; print(main.total_price([1.234]))")},
            {"steps": [do], **known("import sys; print('a\\n\\n' * 90); print('last', file=sys.stderr); sys.exit(3)")},
            {"steps": [do], "rules": {"pruebas": ["python", "-c", "import time; print('slow', flush=True); time.sleep(30)"], "pruebas_timeout_s": 1}},
            {"steps": [do], "rules": {"pruebas": ["no-such-program", "x"]}},
            {"steps": [do], "answer": "No.", "codes": [1], **known("print(1)")},
            {"steps": [do], "rules": {"modo": "plan", "pruebas": ["python", "-c", "1"]}},
        )

    def test_two_works_of_the_same_folder_are_seen_together(self):
        do = lambda what: ["agent", "@/", what, "-p", "mine", "--project", "web"]
        change = lambda old, new: f"main.py\n<<<<<<< SEARCH\n{old}\n=======\n{new}\n>>>>>>> REPLACE\n"
        cents, size = change("    return sum(items)", "    return round(sum(items), 2)"), change("        return 0", "        return 1")
        units = change("    return sum(items)", "    return round(sum(items))")
        tested = lambda code: {"rules": {"pruebas": ["python", "-c", f"import sys, main; sys.exit({code})"]}}
        apply = lambda which, *more: ["apply", which, "--yes", *more]
        both = [do("Round total_price"), do("Count one thing")]
        self.compare(
            # Apart from each other, both of them fit, and what is applied last keeps what was there.
            {"steps": [*both, ["changes", "#0"], apply("#0"), ["apply", "#1"], apply("#1"), apply("#1", "--join"), ["undo", "#1", "--yes"]], "answer": [cents, size],
             "codes": [0, 0, 0, 0, 3, 1, 0, 0], **tested("0")},
            # Each one passes the tests, and both do not.
            {"steps": [*both, ["changes", "#1"]], "answer": [cents, size], **tested("main.total_price([1.234]) == 1.23 and main.Cart().size == 1")},
            # In the same line there is no room for both.
            {"steps": [*both, apply("#0"), ["changes", "#1"], apply("#1", "--join")], "answer": [cents, units], "codes": [0, 0, 0, 0, 1], **tested("0")},
            # What the user has thrown away is not in the way.
            {"steps": [do("Round total_price"), ["discard", "#0", "--yes"], do("Count one thing")], "answer": [cents, size], **tested("0")},
        )

    def test_a_time_limit_that_cannot_be_is_refused_before_asking(self):
        case, key = {"rules": {"pruebas": ["python"], "pruebas_timeout_s": 0}}, "model-limit"
        home, repo = self.start(self.tmp / "limit", case, key)
        done = subprocess.run([str(RUST), "agent", str(repo), "Round it", "-p", "mine", "--project", "web"], capture_output=True, env=self.environment(home, case),
                              cwd=ROOT, timeout=60, stdin=subprocess.DEVNULL)
        self.assertEqual((done.returncode, Models.asked.get(key, [])), (2, []), done.stderr)
        self.assertIn(b"3600", done.stderr)

    def test_what_cannot_be_done_is_said(self):
        do = lambda *more, folder="@/": ["agent", folder, "Round it", "-p", "agy", "--project", "web", *more]
        self.compare(
            {"steps": [do()], "rules": {"umbral_tokens": 10}, "codes": [2]},
            {"steps": [do("--confirm-spend")], "rules": {"umbral_tokens": 10}, "env": {"STUB_ANSWER": CHANGE}},
            {"steps": [["agent", "@/", "Round it", "--project", "web", "--confirm-spend"]], "rules": {"umbral_tokens": 12_000}, "env": {"STUB_ANSWER": CHANGE}},
            {"steps": [["agent", "@/", "Round it", "--project", "web"]], "rules": {"umbral_tokens": 90_000}, "env": {"STUB_ANSWER": CHANGE}},
            {"steps": [do()], "commit": False, "codes": [2]},
            {"steps": [do(folder="@/no")], "codes": [2]},
            {"steps": [do(folder="@/../.state")], "codes": [2]},
            {"steps": [do("--data", "work")], "codes": [2]},
            {"steps": [do("--allow-path", "../x")], "codes": [2]},
            {"steps": [do(), ["approve-plan", "#0"]], "env": {"STUB_ANSWER": CHANGE}, "codes": [0, 2]},
            {"steps": [do("--continue-copy", "T-old1")], "codes": [2]},
            {"steps": [do(), ["apply", "#0", "--yes"], do("--continue-copy", "#0")], "env": {"STUB_ANSWER": CHANGE}, "codes": [0, 0, 2]},
            {"steps": [do()], "files": {"\u00f1.py": "def a\u00f1o(): pass\n".encode()} | LARGE, "env": {"STUB_ANSWER": CHANGE}},
        )


if __name__ == "__main__":
    unittest.main()
