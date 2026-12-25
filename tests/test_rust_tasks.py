"""Committing what a task applied, a duel between agents and the delegation of one function must do and record the same from the
Rust program as from the Python engine. Every case starts twice from the same folder, once for each program."""
from __future__ import annotations

import json
import sqlite3
import subprocess
import unittest
from contextlib import closing

from tests import test_rust_agent, test_rust_plans
from tests.test_rust_agent import CHANGE
from tests.test_rust_parity import RUST

ME = {"GIT_AUTHOR_NAME": "me", "GIT_AUTHOR_EMAIL": "me@example.org", "GIT_COMMITTER_NAME": "me", "GIT_COMMITTER_EMAIL": "me@example.org"}
TWO = CHANGE + "\nnew/two words.txt\n<<<<<<< SEARCH\n=======\none\n>>>>>>> REPLACE\n<<<DELETE: src/deep/tax.py>>>\n"
BIG = CHANGE.replace("round(sum(items), 2)", "round(\n        sum(items),\n        2,\n    )")


def agent(*more, provider="claude"):
    return ["agent", "@/", "Round total_price in main.py", "-p", provider, "--project", "web", *more]


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestCommit(test_rust_agent.Launching):
    def left(self, home, repo, said, key):
        found = super().left(home, repo, said, key)
        look = lambda *args: subprocess.run(["git", "-c", "core.quotepath=false", *args], cwd=repo, capture_output=True).stdout.decode()
        return found | {"log": look("log", "--format=%H%n%an%n%B", "--name-status"), "status": look("status", "--porcelain", "-uall")}

    def test_only_what_the_task_applied_goes_in(self):
        commit = lambda *more, task="#0": ["commit-task", task, *more]
        yes = commit("--message", " Round the total\n\nTo cents ", "--yes")
        env = ME | {"STUB_ANSWER": TWO}
        done = [agent(), ["apply", "#0", "--yes"]]
        apart = {0: lambda _, repo: self.git(repo, "checkout", "-q", "--detach")}

        def ran(code):
            def tell(home, _):
                with closing(sqlite3.connect(home / "chorastra.db")) as c, c:
                    c.execute("UPDATE tasks SET meta=json_set(meta,'$.pruebas',json(?)) WHERE kind='agent'", (json.dumps({"real": {"rc": code}}),))
            return {2: tell}
        self.compare(
            {"steps": [*done, commit(), yes, ["show", "#0"]], "env": env, "later": {"README.md": b"mine\n", "other file.txt": b"x\n"}},
            {"steps": [agent("-m", "sonnet"), done[1], commit("--plain"), commit("--yes", "--message=- one")], "env": env, "config": {"language": "es"}, "before": ran(0), "later": {"x.txt": b"x\n"}},
            {"steps": [agent(provider="agy"), done[1], commit({"FORCE_COLOR": "1", "COLUMNS": "50"}), yes], "env": env, "before": ran(3)},
            {"steps": [agent(provider="mine"), done[1], yes], "env": ME, "answer": TWO, "before": apart},
            {"steps": [*done, commit()], "env": env, "before": apart},
        )

    def test_what_cannot_be_committed_is_for_the_engine(self):
        yes = ["commit-task", "#0", "--message", "Round it", "--yes"]
        env = ME | {"STUB_ANSWER": CHANGE}
        done = [agent(), ["apply", "#0", "--yes"]]
        broken = self.tmp / "gitconfig"
        broken.write_text("[core]\n\tautocrlf = false\n[commit]\n\tgpgsign = true\n[gpg]\n\tprogram = no-such-program\n", encoding="utf-8")
        stage = {2: lambda _, repo: self.git(repo, "add", "main.py")}

        def refuse(_, repo):
            hook = repo / ".git" / "hooks" / "pre-commit"
            hook.parent.mkdir(exist_ok=True)
            hook.write_bytes(b"#!/bin/sh\nexit 1\n")
            hook.chmod(0o755)
        self.compare(
            {"steps": [agent(), yes, ["commit-task", "#0"]], "env": env, "codes": [0, 2, 2], "engine": True},
            {"steps": [*done, yes, yes, ["commit-task", "#0"]], "env": env, "codes": [0, 0, 0, 2, 2], "engine": True},
            {"steps": [*done, yes], "env": env, "git": False, "codes": [0, 0, 2], "engine": True},
            {"steps": [*done, yes], "env": env | {"GIT_CONFIG_GLOBAL": str(broken)}, "codes": [0, 0, 2], "engine": True},
            {"steps": [*done, ["commit-task", "#0", "--yes", "--message", "x\nco-authored-by: me"], ["commit-task", "#0", "--yes", "--message", " "], ["commit-task", "#0", "--yes"]], "env": env, "codes": [0, 0, 2, 2, 2], "engine": True},
            {"steps": [*done, yes], "env": env, "before": stage, "codes": [0, 0, 2], "engine": True},
            {"steps": [["agent", "@/src", "Change RATE", "-p", "claude", "--project", "web"], done[1], yes], "env": ME | {"STUB_ANSWER": "deep/tax.py\n<<<<<<< SEARCH\nRATE = 2\n=======\nRATE = 3\n>>>>>>> REPLACE\n"}},
            {"steps": [*done, yes], "env": env, "before": {0: refuse}},
        )


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestDuel(test_rust_plans.Measured):
    """The agents work at the same time, so nothing may depend on which one was first."""
    def names(self, home):
        with closing(sqlite3.connect(home / "chorastra.db")) as c:
            rows = c.execute("SELECT task_id, id, provider FROM attempts WHERE task_id NOT LIKE '%old%'").fetchall()
        return {task: f"<T {provider}>" for task, _, provider in rows} | {attempt: f"<A {provider}>" for _, attempt, provider in rows}

    def left(self, home, repo, said, key):
        found = super().left(home, repo, said, key)
        for part in ("tasks", "attempts", "events", "calls"):
            found[part] = sorted(found[part], key=lambda item: json.dumps(item, sort_keys=True))
        for answer in found["said"]:
            if answer[1].startswith("{"):
                data = json.loads(answer[1].replace("<n>", "0"))
                self.assertEqual(list(data), ["duel", "live", "rows", "tested", "suggested", "failed"])
                answer[1] = data | {"rows": sorted(data["rows"], key=lambda row: row["provider"])}
            else:
                answer[1] = sorted(answer[1].splitlines())
        return found

    def test_the_agents_do_the_same_task(self):
        duel = lambda *names, more=(): ["duel", "@/", "Round total_price in main.py", *(word for name in names for word in ("-p", name)), "--project", "web", *more]
        tests = lambda code: {"rules": {"pruebas": ["python", "-c", code]}}
        good = tests("import main; print(main.total_price([1.234]))")
        env = {"STUB_ANSWER": BIG}
        self.compare(
            {"steps": [duel("claude", "mine"), duel("claude", "mine", more=["--json"])], "env": env, **good},
            {"steps": [duel("claude", "agy", "mine", "claude", more=["--session", "s", "--data", "public", "--timeout", "50", "--deny-path", "x/**"])], "env": env, "config": {"language": "es"}, "memory": True, **good},
            {"steps": [duel("claude", "mine"), duel("claude", "mine", more=["--json"])], "env": env, "answer": "I will not.", **tests("import sys; sys.exit(3)")},
            {"steps": [duel("claude", "mine", more=["--plain"]), duel("mine", "agy", more=["--json"])], "env": {"STUB_ANSWER": "No."}, "answer": CHANGE},
            {"steps": [duel("claude", "agy")], "env": {"STUB_MODE": "limit"}, "codes": [1], **good},
            {"steps": [duel("claude", "mine", more=["--confirm-spend", {"FORCE_COLOR": "1", "COLUMNS": "60"}])], "env": env, "rules": {"umbral_tokens": 10}, "answer": "No."},
        )

    def test_nobody_starts_unless_all_can(self):
        duel = lambda *more: ["duel", "@/", "Round it", "--project", "web", *more]
        self.compare(
            {"steps": [duel("-p", "claude"), duel("-p", "claude", "-p", "claude"), duel("-p", "claude", "-p", "nobody"), duel("-p", "claude", "-p", "mine", "--data", "work")], "codes": [2] * 4, "engine": True},
            {"steps": [duel("-p", "mine", "-p", "claude")], "env": {"STUB_SIGNED_OUT": "claude"}, "codes": [2], "engine": True},
            {"steps": [["duel", "@/no", "Round it", "-p", "mine", "-p", "agy"]], "codes": [2], "engine": True},
        )


class Awake(test_rust_agent.Models):
    """The same server, that also says that it is running."""
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"{}")


SHOP = '"""Prices."""\nimport os\n\nNOTE = "a\x0cb"\n\n\ndef total(items):\n    """All."""\n    return 0\n\n\nclass Cart:\n    @property\n    def size(self):\n        return -1\n\n    async def later(self):\n        return 1\n'
CHECK = "import unittest\nimport shop\n\n\nclass T(unittest.TestCase):\n    def test_total(self):\n        self.assertEqual(shop.total([1, 2]), 3)\n"
SIZE = "import unittest\nimport shop\n\n\nclass T(unittest.TestCase):\n    def test_size(self):\n        self.assertEqual(shop.Cart().size, 0)\n"
FILES = {"shop.py": SHOP.encode(), "test_shop.py": CHECK.encode(), "crlf.py": SHOP.replace("\n", "\r\n").encode(), "test_size.py": SIZE.encode(), ".gitattributes": b"* -text\n", "bad.py": b"def f(:\n", "a dir/x.py": b"def f(): return 1"}
RIGHT = "Here:\n```python\ndef total(items):\n    \"\"\"All.\"\"\"\n\n    return sum(items)\n```\nDone."
WRONG = RIGHT.replace("sum(items)", "len(items) * 9")


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestDelegate(test_rust_plans.Measured):
    SERVER = Awake

    def environment(self, home, rust, case):
        return super().environment(home, rust, case) | {"COLUMNS": "300"}      # the names of the folders in one line

    def left(self, home, repo, said, key):
        found = super().left(home, repo, said, key)
        # The hash of a message with how long the tests took is never the same twice. The message itself is compared.
        found["attempts"] = [[*row[:6], "<sha>", "<n>", *row[8:]] for row in found["attempts"]]
        return found

    def test_one_function_is_changed(self):
        def do(*more, file="shop.py", function="total", tests="python -m unittest test_shop", provider="mine"):
            return ["delegate", "--repo", "@/.", "--file", file, "--function", function, "--instruction", "Add every price", "--tests", tests, "-p", provider, *more]
        case = lambda *steps, **more: {"steps": list(steps), "files": FILES, "codes": [0] * len(steps), **more}
        size = "```\n@property\ndef size(self):\n    return 0\n```"
        paid = {"STUB_ANSWER": RIGHT}

        def judge(home, _):
            with closing(sqlite3.connect(home / "chorastra.db")) as c, c:
                c.execute("UPDATE tasks SET meta=json_set(meta,'$.verdict','aceptada') WHERE kind='delegate'")
        self.compare(
            case(do(), ["show", "#0"], answer=RIGHT),
            case(do("--test-hint", "test_shop.py", {"FORCE_COLOR": "1"}), answer=[WRONG, RIGHT], config={"language": "es"}),
            case(do("--max-attempts", "3", "--plain", file="./crlf.py", tests='"python" -c "import crlf; assert crlf.total([1, 2]) == 3"'), answer=["def total(items:\n", "x = 1", RIGHT]),
            case(do(function="size", tests="python -m unittest test_size"), do(function="later", tests="python -c 1"), answer=[size, "async def later(self):\n      \n    return '\u2028 2'"]),
            case(do(), answer=WRONG, codes=[3]),
            case(do("--max-attempts=1"), do(file="a dir/x.py", function="f", tests="python -c 1"), answer=[WRONG, "def f(): return 2"], codes=[3, 0]),
            case(do(provider="agy"), do(provider="claude", tests="python -c 1"), env=paid),
            case(do("-m", "sonnet", "--effort", "high", "--data", "public", "--use-reserve", provider="claude"), env=paid),
            case(do(provider="claude"), env={"STUB_MODE": "limit"}, codes=[3]),
            case(do(provider="auto"), do("--data", "public", provider="auto"), do(provider="auto"), answer=RIGHT, before={2: judge}, config={"auto_commercial": True}, env=paid),
        )

    def test_what_cannot_be_done_is_for_the_engine(self):
        def do(*more, file="shop.py", function="total", tests="python -c 1", provider="mine"):
            return ["delegate", "--repo", "@/.", "--file", file, "--function", function, "--instruction", "Add", "--tests", tests, "-p", provider, *more]
        case = lambda *steps, **more: {"steps": list(steps), "files": FILES | {"secrets/a.py": b"def total(): pass\n", "key.py": b"def total():\n    password = 'hunter2hunter2'\n"}, "codes": [2] * len(steps), "engine": True, "answer": RIGHT, **more}
        self.compare(
            case(do(function="nothing"), do(file="bad.py"), do(file="no.py"), do(file="../x.py"), do(file="secrets/a.py")),
            case(do(tests="no-such-program x"), do("--test-hint", "no.py"), do(tests="bash -c 1"), do(tests="python 'x"), do("--base", "abc"), do("--test-hint", "secrets/a.py"), do("--data", "work")),
            case(do(), later={"new.txt": b"x"}),
            case(do(provider="nobody"), do(file="key.py", provider="claude")),
        )


if __name__ == "__main__":
    unittest.main()
