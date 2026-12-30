"""What helps to go on with some work must be the same from the Rust program: reviewing answers, giving a task to another provider,
what goes with a question, the handoff, and what the app does by itself."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import hashlib
import json
import os
import random
import shutil
import sqlite3
import subprocess
import tempfile
import time
import unittest
from contextlib import closing
from pathlib import Path

from chorastra import backup
from chorastra.store import Store
from tests.test_rust_ask import Sending
from tests.test_rust_files import PNG
from tests.test_rust_parity import ROOT, RUST
from tests.test_rust_server import RustServerCase
from tests.test_rust_upkeep import SameSteps

ONE = "Use src/ui.py:10-20 and src/cli.py:45. The año starts here."
TWO = "It is in src/ui.py:10-20, ./docs/año.md:7 and src/ui.py:10-20.\n\nThe year starts later, as in a.toml:3."


def add_task(home: Path, attempts, *, kind="council", status="partial", objective="¿Cuál?", **meta) -> None:
    """A task `T-old-x`. Each attempt is (provider, status, output) and maybe the one that took its place."""
    meta = {"data": "personal", "prompt": "The whole ¿question?\n\nwith files"} | meta
    with Store(home / "chorastra.db").tx() as c:
        c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES('T-old-x',?,?,?,1,1,?)", (kind, objective, status, json.dumps(meta, ensure_ascii=False)))
        for n, (provider, state, output, *by) in enumerate(attempts):
            usage = json.dumps({"input_total": 7 * n, "output": 2.5}) if n else "{}"
            c.execute("INSERT INTO attempts(id,task_id,provider,status,output,usage,duration_s,prompt_sha,prompt_chars,superseded_by,started_at,ended_at) VALUES(?,'T-old-x',?,?,?,?,?,'abc',33,?,2,3)",
                      (f"A-old-x{n}", provider, state, output, usage, 1.25 * n or None, *(by or [None])))


def task(*attempts, **options):
    return lambda home: add_task(home, attempts, **options)


GOOD = [("claude", "succeeded", ONE), ("agy", "succeeded", TWO), ("mine", "failed", None), ("codex", "succeeded", ""), ("other", "succeeded", "old", "A-old-x1")]


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestFollow(Sending):
    @staticmethod
    def follow(op, *more, before=task(*GOOD), **rest):
        return {"command": ["follow", "T-old-x", "--op", op], "args": [*more], "before": before, "local": "mine" in more, **rest}

    def test_answers_are_compared_without_a_model(self):
        follow, letters = self.follow, random.Random(7)
        long = ["".join(letters.choice("abcdefgh  \n") for _ in range(900)) for _ in range(2)]
        words = [" ".join(letters.choice(["casa", "árbol", "the", "a", "src/a.py:3", "of", "x" * 9]) for _ in range(120)) for _ in range(3)]
        three = [("claude", "succeeded", words[0]), ("agy-claude", "succeeded", words[1]), ("mine", "succeeded", words[2])]
        tie = [("claude", "succeeded", "a" + "b" * 15), ("agy", "succeeded", "a" + "c" * 15)]                 # exactly halfway between two decimals
        rare = [("claude", "succeeded", "z"), ("agy", "succeeded", "".join(chr(0x4e00 + n) + "z" * (n % 49 == 0) for n in range(196)))]          # a letter that is just too common
        same = [("claude", "succeeded", words[0]), ("agy", "succeeded", words[0])]
        cases = [task(*GOOD), task(*three), task(*(("agy", "succeeded", text) for text in long)), task(*tie), task(*rare), task(*same), task(*GOOD[:1]), task(*GOOD[2:])]
        self.compare([follow("compare", *more, before=before, owned=False, config={"language": language}) for before in cases for more, language in (((), "es"), (("--json",), "en"))]
                     + [follow("compare", before=task(*three), owned=False, env={"COLUMNS": "44", "FORCE_COLOR": "1"}), follow("compare", owned=False, env={"CHORASTRA_DEPTH": "1"})])

    def test_a_model_reviews_or_joins_the_answers(self):
        follow = self.follow
        self.compare([
            follow("critique", "--by", "claude"),
            follow("synthesize", "--by=agy", "--json", config={"language": "es"}),
            follow("critique", "--by", "claude", "-m", "opus", "--effort", "high", "--no-context", before=task(*GOOD, project="web", session="año")),
            follow("critique", "--by", "claude", before=task(*GOOD[:1], prompt="", project="web", session=None)),
            follow("synthesize", "--by", "mine", "--timeout", "20", config={"model_defaults": {"mine": {"synthesize": "special"}}}),
            follow("critique", "--by", "fake", "--plain"), follow("critique", "--by", "fake:fail", code=3), follow("synthesize", "--by", "fake:ratelimit", "--json", code=3),
            follow("critique", "--by", "agy", "--use-reserve", env={"STUB_MODE": "low"}),
            follow("critique", "--by", "claude", env={"STUB_MODE": "usage-fails"}),
        ])

    def test_what_cannot_be_reviewed_is_explained(self):
        follow, refused = self.follow, {"code": 2}
        self.compare([
            follow("critique", **refused), follow("critique", "--by", "nobody", **refused), follow("synthesize", "--by", "fake", before=task(*GOOD[:1]), **refused), follow("critique", "--by", "fake", before=task(*GOOD[2:]), **refused),
            follow("critique", "--by", "claude", before=task(*GOOD, data="work"), **refused), follow("critique", "--by", "claude", env={"STUB_MODE": "low"}, **refused), follow("critique", "--by", "claude", env={"CLAUDECODE": "1"}, **refused),
            follow("critique", "--by", "fake", env={"CHORASTRA_DEPTH": "1"}, **refused), follow("judge", "--by", "fake", **refused), follow("critique", "--by", "claude", "--effort", "huge", code=3), follow("critique", "--by", "claude", "--effort", "", code=3), follow("critique", "--by", "fake", "--effort", "huge"),
            {"command": ["follow", "T-none", "--op", "compare"], "args": [], **refused}])


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestReassign(Sending):
    @staticmethod
    def reassign(to, *more, before=task(*GOOD), **rest):
        return {"command": ["reassign", "T-old-x", "--to", to], "args": [*more], "before": before, "local": to == "mine", **rest}

    def test_another_provider_gets_the_message(self):
        to = self.reassign
        two = task(("claude", "rate_limited", None), ("agy", "timeout", "half"))
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        image = Path(folder.name).resolve() / "a.png"
        image.write_bytes(PNG)
        def seen(home):
            own = hashlib.sha256(PNG).hexdigest()[:16]
            add_task(home, [("agy", "failed", None)], images=[{"path": str(image), "name": "a.png", "mime": "image/png", "bytes": len(PNG), "sha256_16": own}])
        self.compare([
            to("claude"), to("agy", "--json", config={"language": "es"}), to("mine", "--timeout", "20"), to("fake", "--plain"), to("fake:fail", code=3), to("fake:ratelimit", code=3),
            to("claude", "-m", "opus", before=task(*GOOD, effort="high")), to("agy", before=task(*GOOD, effort="low")), to("claude", before=task(*GOOD, kind="critique"), config={"model_defaults": {"claude": {"critique": "haiku", "*": "opus"}}}),
            to("claude", "--attempt", "A-old-x1", before=two, code=3), to("agy", "--attempt=A-old-x0", "--use-reserve", before=two, code=3, env={"STUB_MODE": "low"}), to("claude", before=seen, config={"language": "es"}),
            to("claude", before=task(("agy", "cancelled", None))), to("claude", before=task(("agy", "failed", None, "A-old-x1"), ("mine", "failed", None))), to("claude", before=task(("agy", "interrupted", None))), to("claude", env={"STUB_MODE": "usage-fails"}),
        ])

    def test_what_cannot_be_reassigned_is_explained(self):
        to, refused = self.reassign, {"code": 2}
        two = task(("claude", "rate_limited", None), ("agy", "timeout", "half"))
        changed = task(("agy", "failed", None), images=[{"path": str(ROOT / "docs" / "assets" / "app.png"), "name": "x.png", "mime": "image/png", "bytes": 1, "sha256_16": "0"}])
        lost = task(("agy", "failed", None), images=[{"path": str(ROOT / "nothing.png"), "name": "nothing.png", "mime": "image/png", "bytes": 1, "sha256_16": "0"}])
        self.compare([
            to("claude", before=two, **refused), to("claude", before=task(*GOOD[:2]), **refused), to("claude", "--attempt", "A-old-x0", **refused), to("claude", "--attempt", "A-old-x9", **refused), to("claude", "--attempt", "A-old-x4", **refused),
            to("nobody", **refused), to("claude", before=task(("agy", "running", None)), **refused), to("claude", before=task(*GOOD, data="work"), **refused), to("claude", env={"STUB_MODE": "signed-out"}, **refused), to("claude", env={"CHORASTRA_DEPTH": "1"}, **refused),
            to("agy", before=lost, **refused), to("claude", before=changed, code=3), {"command": ["reassign", "T-none", "--to", "fake"], "args": [], **refused}, {"command": ["reassign", "T-old0", "--to", "fake"], "args": [], **refused}])


CODE = {"src/store.py": '''"""Keeps things."""


def reserve_quota(amount):
    """Reserve part of the quota."""
    return amount


class Account:
    """Whose plan it is."""

    @property
    def fingerprint(self):
        # reserve_quota is not called here
        return "x"
'''.encode(), "src/view.py": b"import store\n\nTOTAL = store.reserve_quota(3)\n" + b"# line\n" * 30 + b"LAST = 'reserve_quota'\n", "tests/test_store.py": b"def test_reserve_quota():\n    assert True\n",
        "docs/notes.md": "# Año\n\nreserve_quota explains the año.\r\n".encode() + b"text\n" * 40, "bad.py": b"def broken(:\n    reserve_quota\n", ".env": b"KEY=reserve_quota\n", "latin.txt": b"reserve_quota \xf1\n"}


class TestOverview(SameSteps):
    def repository(self, home: Path):
        """A project with a commit, next to the data."""
        write_files(home.parent / "code", CODE)
        for args in (("init", "-q", "-b", "main"), ("add", "-A", "-f"), ("-c", "user.name=x", "-c", "user.email=x@example.org", "commit", "-qm", "x")):
            subprocess.run(["git", "-C", str(home.parent / "code"), *args], check=True, capture_output=True)
        (home.parent / "code" / "new.py").write_bytes(b"reserve_quota = 1\n")

    def test_the_context_of_a_question(self):
        look = lambda *more: ["context", *more, "--repo", "@/code"]
        ask = lambda question, *more: look("auto", "--question", question, *more)
        steps = [look("reserve_quota"), look("reserve_quota, año ,,LAST", "--json"), look("--find", "x", "reserve_quota", "--budget", "300"), look("reserve_quota,reserve_quota", "--budget=400", "--json"), look("nothing-like-it"), look(",", "--json"), look("reserve_quota,explains", "--budget", "1", "--json"),
                 ask("¿Cuándo se reserva la cuota?"), ask("What does `reserve_quota` do?"), ask("explains the assert", "--json"), look(" AUTO ", "--question", "reserve_quota"), look("reserve_quota", {"COLUMNS": "46", "FORCE_COLOR": "1"})]
        refused = [["context"], look("auto"), ask("¿De quién es la huella de la cuenta?"), look("x", "--budget", "-3"), look("reserve_quota", "--budget", "0"), look("x", "--budget", "many"), ["context", "x", "--repo", "@/data"], ["context", "x", "--repo", "@/nowhere"], look("x", "y")]
        case = {"prepare": self.repository}
        self.compare(case | {"steps": steps}, case | {"steps": steps, "config": {"language": "es", "context_char_budget": 700}}, case | {"steps": [[*step] for step in refused]})

    def test_the_handoff(self):
        """The package is copied, because the file is written next to it."""
        ignored = shutil.ignore_patterns("__pycache__")
        notes = [("objective", "Port it: all"), ("rule", "No secrets: password = hunter2hunter2"), ("evidence", "The server is slow: it reads twice. More"), ("evidence", "Short. This has no headline of its own, so all of it goes here, cut at ninety letters or so, as it is long"), ("decision", "Año. " * 30)]
        sql = [f"INSERT INTO notes(kind,text,created_at,project,state,ref) VALUES('{kind}','{text}',1,'{project}','active',{ref})" for kind, text in notes for project, ref in (("chorastra", "NULL"), ("global", "'T-1'"), ("web", "NULL"))]
        sql += ["INSERT INTO quota_obs(provider,window,remaining,unit,resets_at,state,source,observed_at) VALUES('new',NULL,NULL,NULL,NULL,'limited','attempt:x',5.5)",
                "INSERT INTO attempts(id,task_id,provider,status,simulated,usage) VALUES('A-u1','T-done','zeta','succeeded',0,'{\"input_total\": 3, \"output\": null}')", "INSERT INTO attempts(id,task_id,provider,status,simulated,usage) VALUES('A-u2','T-done','zeta','failed',0,'{\"output\": 4}')",
                "INSERT INTO attempts(id,task_id,provider,status,simulated,usage) VALUES('A-u3','T-done','zeta','succeeded',1,'{\"output\": 4000}')", "UPDATE tasks SET status='queued', objective='" + "é" * 95 + "' WHERE id='T-two'"]
        def installed(checkout, private):
            def prepare(home):
                root = home.parent / "app"
                shutil.copytree(ROOT / "chorastra", root / "chorastra", ignore=ignored)
                if checkout:
                    if checkout != "copy":
                        (root / "pyproject.toml").write_text("")
                    subprocess.run(["git", "init", "-q", "-b", "main", str(root)], check=True, capture_output=True)
                    (root / ".git" / "info" / "exclude").write_text(RUST.name)
                if private:
                    (root / "privado").mkdir()
            return prepare
        own = lambda step: [*step, {"PYTHONPATH": "@/app"}]
        steps = [own(["handoff"]), own(["handoff", "--write"])]
        cases = [{"program": "app", "prepare": installed(checkout, private), "steps": steps, "sql": sql, "config": {"language": language}} for checkout, private, language in ((True, True, "en"), (True, False, "es"), (False, False, "en"), ("copy", True, "en"))]
        empty = {"program": "app", "steps": steps[:1], "prepare": installed(False, False), "sql": ["DELETE FROM notes", "DELETE FROM quota_obs", "DELETE FROM attempts", "DELETE FROM tasks"]}
        self.compare(*cases, empty, {"steps": [["handoff", "x"]]})


def write_files(folder: Path, files: dict[str, bytes]) -> None:
    for name, content in files.items():
        (folder / name).parent.mkdir(parents=True, exist_ok=True)
        (folder / name).write_bytes(content)


class TestByItself(RustServerCase):
    def test_the_open_app_closes_lost_work_and_makes_the_copy_of_the_day(self):
        ended = subprocess.Popen(["git", "--version"], stdout=subprocess.DEVNULL)
        ended.wait()
        day = 86_400
        for name, age, expected in (("first", None, 1), ("due", day + 60, 2), ("recent", day - 600, 1)):
            with self.subTest(name=name):
                home, now = self.home(quota_auto_s=0), time.time()
                with Store(home / "chorastra.db").tx() as c:
                    for task_id, status, asked in (("T-lost", "running", now), ("T-forgotten", "queued", now - 3600), ("T-waiting", "queued", now)):
                        c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at) VALUES(?,'ask','x','running',1,1)", (task_id,))
                        c.execute("INSERT INTO attempts(id,task_id,provider,status,pid,owner_pid,started_at) VALUES(?,?,'claude',?,?,?,?)", (f"A{task_id[1:]}", task_id, status, *((ended.pid, ended.pid, asked) if status == "running" else (None,) * 3)))
                        c.execute("INSERT INTO events(ts,task_id,type,data) VALUES(?,?,'task.created','{}')", (asked, task_id))
                copies = home / "backups" / "copies"
                if age is not None:
                    old = copies / time.strftime("chorastra-%Y%m%d-%H%M%S.zip", time.localtime(now - age))
                    (copies / backup.make(home)["name"]).replace(old)
                    os.utime(old, (now - age, now - age))
                self.start(home, rust=True, engine="no-such-python")
                left, until = {}, time.monotonic() + 15
                while time.monotonic() < until and not (left.get("A-lost") == left.get("A-forgotten") == "interrupted" and len(list(copies.glob("*.zip"))) >= expected):
                    time.sleep(0.05)
                    with closing(sqlite3.connect(home / "chorastra.db")) as c:
                        left = dict(c.execute("SELECT id, status FROM attempts WHERE id IN ('A-lost','A-forgotten','A-waiting')"))
                time.sleep(0.5)
                self.assertEqual(left, {"A-lost": "interrupted", "A-forgotten": "interrupted", "A-waiting": "queued"})
                self.assertEqual(len(list(copies.glob("*.zip"))), expected)


if __name__ == "__main__":
    unittest.main()
