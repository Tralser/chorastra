"""What the user decides about tasks, notes, accounts, settings, projects and chats must be kept the same by the Rust program as by
the Python engine. Every case starts from two equal data folders and runs the same commands, one after another, in each."""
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
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path

from chorastra.store import Store
from tests.blackbox._harness import http_json
from tests.test_rust_parity import PYTHON, ROOT, RUST, expected, fill, fill_details
from tests.test_rust_review import World, clean, steady, wait_for_brief, write
from tests.test_rust_server import NO_ENGINE, RustServerCase

LOCAL = [{"name": name, "model": name, "style": "ollama", "vision": False, "url": "http://127.0.0.1:11434/api/chat"} for name in ("mine", "other-one")]
SEEN = time.time() - 40


def add_tasks(c) -> None:
    """Tasks of every kind, with what somebody has already said about some of them."""
    def task(tid, kind="ask", status="completed", attempts=("succeeded",), **meta):
        c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,'x',?,?,?,?)", (tid, kind, status, SEEN, SEEN, json.dumps(meta, ensure_ascii=False)))
        for n, state in enumerate(attempts):
            c.execute("INSERT INTO attempts(id,task_id,provider,status,output,started_at,ended_at) VALUES(?,?,'claude',?,'hi',?,?)", (f"{tid.replace('T', 'A')}-{n}", tid, state, SEEN, SEEN))
    task("T-done", project="web", session="año")
    task("T-two", project="web", attempts=("succeeded", "succeeded"))
    task("T-human", project="web", attempts=("succeeded",) * 2, verdict="rechazada", verdict_by="humano", verdict_humano="rechazada", attempt_verdicts={"A-human-0": {"value": "aceptada", "by": "humano", "note": None}})
    task("T-failed", status="failed", attempts=("failed",))
    task("T-quota", status="waiting_quota", attempts=("rate_limited",))
    task("T-agent", kind="agent", project="web", applied={"applied": ["a.py"]})
    task("T-mine", kind="agent", project="web")
    task("T-plan", kind="plan", project="web", ejecutado=True, step_results=[{"task_id": "T-mine"}])


def tables(c) -> dict:
    names = [name for name, in c.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")]
    return {name: c.execute(f"SELECT * FROM {name} ORDER BY rowid").fetchall() for name in names}


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class SameSteps(unittest.TestCase):
    """The same steps with each program, from the same data in the same folder."""
    @classmethod
    def setUpClass(cls):
        cls.tmp = Path(tempfile.mkdtemp()).resolve()
        cls.addClassCleanup(clean, cls.tmp)

    def start(self, root: Path, case: dict) -> Path:
        home = root / "data"
        home.mkdir(parents=True)
        config = {"language": "en", "local_models": LOCAL, "providers": {}, "note": "año"} | case.get("config", {})
        (home / "config.json").write_text(json.dumps(config), encoding="utf-8")
        fill(home, 3, 6)
        fill_details(home, 3)
        write(root, case.get("files", {}))
        write(home, case.get("home_files", {}))
        with closing(sqlite3.connect(home / "chorastra.db")) as c, c:
            c.execute("DELETE FROM attempts WHERE status IN ('running','starting')")
            c.execute("UPDATE quota_obs SET observed_at=observed_at-100")          # older than anything that a command adds
            add_tasks(c)
            for sql in case.get("sql", ()):
                c.execute(sql)
        if "prepare" in case:
            case["prepare"](home)
        return home

    pids = ()                   # the processes of the test, with other numbers each time

    @staticmethod
    def is_told(name: str) -> bool:
        """Neither the program itself nor the moments that Git notes down belong to the answer."""
        return not name.startswith("app/chorastra/") and not name.endswith(".git/index")

    def left(self, root: Path, home: Path, said: list) -> dict:
        """Everything that is stored, without the time of now and the name of the folder."""
        def recent(found):          # a minute can end between one program and the other
            return "<now>" if abs(time.mktime(time.strptime(found[0], "%Y-%m-%d %H:%M")) - time.time()) < 900 else found[0]

        def settle(value):
            if isinstance(value, float) and abs(value - time.time()) < 900 and value != SEEN:
                return "<now>"
            if value in self.pids and not isinstance(value, bool):
                return "<pid>"
            if isinstance(value, bytes):
                value = value.decode("utf-8", "backslashreplace")
            if isinstance(value, str):
                for own in (str(root), str(root).replace("\\", "/"), str(root).replace("\\", "\\\\")):
                    value = value.replace(own, "<root>")
                value = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d(?=\r?\n)", recent, value)
                return re.sub(r"provider-setup-\w+", "provider-setup-<n>", value)
            return [settle(item) for item in value] if isinstance(value, (list, tuple)) else value
        with closing(sqlite3.connect(home / "chorastra.db")) as c:
            c.execute("UPDATE attempts SET duration_s='<long>' WHERE abs(ended_at-started_at-duration_s)<0.01 AND error IS NOT NULL")
            found = {table: settle(rows) for table, rows in tables(c).items()}
        files = sorted((settle(path.relative_to(root).as_posix()), settle(self.content(path))) for path in root.rglob("*") if path.is_file() and path.name != RUST.name and "chorastra.db" not in path.name and self.is_told(path.relative_to(root).as_posix()))
        return {"said": settle(said), "files": files, **found}

    def content(self, path: Path):
        return path.read_bytes()

    def both(self, numbered) -> list:
        n, case = numbered
        out, first = support_expected.Sides(self, n), self.tmp / self._testMethodName / f"{n}-first"
        root = self.tmp / self._testMethodName / f"{n}"
        home = root / "data"
        self.start(first, case)
        for program in out.of(PYTHON, [str(RUST)]):
            shutil.copytree(first, root)
            if case.get("program") and program is not PYTHON:       # it finds the folder it belongs to from where it is
                program = [str(shutil.copy2(RUST, root / case["program"] / RUST.name))]
            said = []
            for step in case["steps"]:
                args = [word.replace("@/", f"{root}{os.sep}") for word in step if isinstance(word, str)]
                look = next((word for word in step if isinstance(word, dict)), {})
                ours = ("CHORASTRA", "ORQ", "CLAUDE", "CODEX")
                plain = ("NO_COLOR", "FORCE_COLOR", "COLORTERM", "WT_SESSION", "TERM", "TERM_PROGRAM")
                env = {k: v for k, v in os.environ.items() if not k.startswith(ours) and k not in plain}
                engine = sys.executable if program is PYTHON else "no-such-python"
                env |= {"CHORASTRA_HOME": str(home), "PYTHONPATH": str(ROOT), "CHORASTRA_PYTHON": engine, "CHORASTRA_FICHA_AUTO": "0", "COLUMNS": "400"} | {name: text.replace("@/", f"{root}{os.sep}") for name, text in look.items()}
                done = subprocess.run([*program, *args], capture_output=True, env=env, cwd=root, timeout=60, stdin=subprocess.DEVNULL)
                said.append((step, done.returncode, done.stdout, done.stderr))
            out.append(self.left(root, home, said))
            clean(root)
        return out

    def compare(self, *cases):
        with ThreadPoolExecutor(6) as pool:
            for case, (python, rust) in zip(cases, pool.map(self.both, support_expected.numbered(self, cases))):
                for name in python:
                    with self.subTest(steps=case["steps"], part=name):
                        self.assertEqual(rust[name], expected(python[name], rust[name]) if name == "said" else python[name])


class TestUpkeep(SameSteps):
    def test_what_is_said_about_a_task(self):
        narrow = {"COLUMNS": "44", "FORCE_COLOR": "1"}
        verdicts = [["verdict", "T-done", "accepted"], ["verdict", "T-done", "rejected", "--by", "claude", "--note", "No año"], ["verdict", "T-two", "rechazada", "--por=claude", "--note", "It is wrong"],
                    ["verdict", "T-two", "aceptada", "--by", "human", "--note", "- fine"[2:], narrow], ["verdict", "T-human", "accepted", "--by", "claude", "--note", "x"], ["verdict", "T-agent", "accepted"], ["verdict", "T-mine", "rejected"], ["verdict", "T-plan", "rejected"]]
        attempts = [["verdict", "T-two", "accepted", "--attempt", "A-two-1"], ["verdict", "T-two", "rejected", "--intento", "A-two-0", "--by", "claude", "--note", "x"], ["verdict", "T-two", "rejected", "--attempt", "A-two-1", "--by", "claude", "--note", "x"],
                    ["verdict", "T-human", "rejected", "--attempt", "A-human-0", "--by", "claude", "--note", "x", narrow], ["verdict", "T-human", "rejected", "--attempt", "A-human-0", "--by", "human"]]
        others = [["cancel", "T-done"], ["cancel", "--plain", "T-failed"], ["dismiss", "T-failed", "--reason", "Done by año"], ["dismiss", "--reason=in another way", "T-quota", narrow]]
        self.compare({"steps": verdicts}, {"steps": attempts, "config": {"language": "es"}}, {"steps": others}, {"steps": [*others, *verdicts[:3]], "config": {"language": "es"}})

    def test_what_cannot_be_said_is_for_the_engine(self):
        self.compare({"steps": [[*step] for step in (
            ["cancel", "T-nothing"], ["cancel"], ["dismiss", "T-done", "--reason", "x"], ["dismiss", "T-failed"], ["dismiss", "T-no", "--reason", "x"], ["verdict", "T-done", "good"], ["verdict", "T-no", "accepted"],
            ["verdict", "T-done", "accepted", "--by", "claude"], ["verdict", "T-done", "accepted", "--by", "claude", "--note", " "], ["verdict", "T-done", "accepted", "--attempt", "A-two-0"], ["verdict", "T-done", "accepted", "--by", "me"],
            ["verdict", "T-plan", "accepted"], ["verdict", "T-mine", "accepted"], ["verdict", "T-done", "accepted", "--not", "x"], ["reconcile", "x"])]})

    def test_attempts_without_their_program_are_closed(self):
        ended = subprocess.Popen([sys.executable, "-c", ""])
        ended.wait()
        lives, now = os.getpid(), time.time()
        self.pids = (lives, ended.pid)
        rows = [("starting", None, None, now), ("starting", None, ended.pid, now), ("starting", None, lives, now), ("starting", lives, None, now), ("running", lives, ended.pid, now), ("running", ended.pid, lives, now),
                ("running", ended.pid, ended.pid, now), ("running", lives, None, 5.0), ("starting", None, lives, 5.0), ("running", None, lives, None), ("queued", None, None, None)]
        sql = []
        for n, (state, pid, owner, at) in enumerate(rows):
            value = lambda x: "NULL" if x is None else repr(x)
            sql += [f"INSERT INTO tasks(id,kind,objective,status,created_at,updated_at) VALUES('T-r{n}','ask','x','running',1,1)",
                    f"INSERT INTO attempts(id,task_id,provider,status,pid,owner_pid,started_at) VALUES('A-r{n}','T-r{n}','claude','{state}',{value(pid)},{value(owner)},{value(at)})"]
            if state == "running":
                sql.append(f"INSERT INTO events(ts,task_id,attempt_id,type,data) VALUES({value(at or now)},'T-r{n}','A-r{n}','attempt.running','{{}}')")
        two = "INSERT INTO attempts(id,task_id,provider,status) VALUES('A-r1b','T-r1','agy','succeeded')"
        case = {"steps": [["reconcile"], ["reconcile", {"FORCE_COLOR": "1"}]], "sql": [*sql, two]}
        self.compare(case, case | {"config": {"language": "es"}}, {"steps": [["reconcile"]]}, {"steps": [["reconcile"]], "sql": sql[2:4]})
        python, rust = self.both((9, case))
        left = {row[0]: row[5] for row in rust["attempts"] if str(row[0]).startswith("A-r")}
        self.assertEqual([left[f"A-r{n}"] == "interrupted" for n in range(len(rows))], [True, True, False, True, False, False, True, True, True, False, False], left)

    def test_notes_and_proposals(self):
        steps = [["note", "add", "decision", "Use árboles A15"], ["note", "add", "--project", "web", "next", "--", "- measure it"], ["note", "add", "rule", "x " * 90, "--ref", "T-1", "--project=año", {"COLUMNS": "50", "FORCE_COLOR": "1"}],
                 ["note", "close", "1"], ["note", "close", "1"], ["note", "close", "007"], ["note", "close", "9999"], *([["memory", action, str(n)] for n in range(1, 25) for action in ("accept", "reject")][:12]), ["memory", "reject", "9999"], ["note", "list"]]
        refused = [["note", "add", "decision"], ["note", "add", "idea", "x"], ["note", "close", "x"], ["note", "close"], ["memory", "accept"], ["memory", "accept", "x"], ["note", "add", "decision", ""]]
        waiting = ["UPDATE notes SET state='proposed' WHERE id<9"]
        self.compare({"steps": steps, "sql": waiting}, {"steps": steps, "sql": waiting, "config": {"language": "es"}}, {"steps": refused})

    def test_accounts_and_readings(self):
        steps = [["account", "set", "codex", "mine año"], ["account", "set", "codex", "mine año"], ["account", "set", "codex", "other", {"COLUMNS": "50", "FORCE_COLOR": "1"}], ["account", "set", "claude", "x"], ["account"],
                 ["quota", "set", "codex", "--remaining", "40"], ["quota", "set", "claude", "--remaining=5.0", "--window", "semanal", "--resets", "2027-01-05T10:00:00Z"], ["quota", "set", "claude", "--remaining", "5.5", "--source", "the page"], ["quota", "set", "new one", "--remaining", "0", "--window", "x / y"]]
        refused = [["account", "set", "codex"], ["quota", "set", "codex"], ["quota", "set", "codex", "--remaining", "101"], ["quota", "set", "codex", "--remaining", "-1"], ["quota", "set", "codex", "--remaining", "1e1"], ["quota", "set", "codex", "--remaining", "x"]]
        odd = [["quota", "set", "codex", "--remaining", "40", "--resets", "tomorrow"], ["quota", "set", "codex", "--remaining", "40"]]
        doubt = ["INSERT INTO accounts(provider,label,fingerprint,confirmed,source,observed_at) VALUES('codex','mine año',NULL,0,'x',1)"]
        self.compare({"steps": steps, "sql": doubt}, {"steps": steps, "config": {"language": "es", "quota_reserve_pct": 5.5}}, {"steps": refused}, {"steps": odd})

    def test_settings(self):
        steps = [["settings"], ["settings", "language"], ["settings", "language", "ES"], ["settings"], ["settings", "auxiliary"], ["settings", "Auxiliary", " mine "], ["settings", "auxiliar"], ["settings"], ["settings", "auxiliary", "None"], ["settings", "idioma", "en"], ["settings", {"COLUMNS": "40", "FORCE_COLOR": "1"}]]
        refused = [["settings", "language", "fr"], ["settings", "color"], ["settings", "auxiliary", "claude"], ["settings", "auxiliary", "no-such"], ["settings", "a", "b", "c"], ["settings", "--help"]]
        full = {"allow_commercial": True, "auto_commercial": True, "ficha_resumidor": "other-one", "big": 1e16, "small": [1.0, {"a": []}], "language": "en"}
        self.compare({"steps": steps}, {"steps": steps, "config": full}, {"steps": [*steps[4:7], *steps[-3:]], "config": {"session_summarizer": "mine", "ficha_resumidor": "x", "last": 1, "more": 2}}, {"steps": refused},
                     {"steps": [["settings"]], "config": {"ollama_model": "qwen", "session_summarizer": 5}})

    def test_templates(self):
        add = lambda name, body, *more: ["template", "add", name, body, *more]
        steps = [["template", "list"], add("Review", "Look at {{file}} and {{ goal }} and {{file}}"), add(" Año ÁRBOL ", "No fields {{1x}}", "--project", "web"), add("b" * 80, "{{a}}" * 3, "--project=web"), add("計画", "x\ny", "--project", "web"), ["template", "list"], ["template", "list", "--project", "web"],
                 ["template", "list", "--project", "web", {"COLUMNS": "40", "FORCE_COLOR": "1"}], ["template", "remove", "REVIEW"], ["template", "--project", "web", "remove", "año árbol"], ["template", "remove", "año árbol", "--project", "web"], ["template", "list", "--project", "web"]]
        refused = [add("review", "x"), add("Straße", "x"), add("a\tb", "x"), add("b" * 81, "x"), add("c", " "), add("c", "x" * 20_001), add("c", "-"), add("c", "x", "--project", "a/b"), ["template", "remove", "nothing"], ["template"], ["template", "remove"]]
        self.compare({"steps": steps}, {"steps": steps, "config": {"language": "es"}}, {"steps": [steps[1], *refused]})

    def test_projects(self):
        files = {"rules.md": "Short names.\r\nAño\n".encode(), "empty.md": b"", "Notes.MD": b"# T\r\nx\n", "other/Notes.MD": b"# Other\n", "data.csv": b"a,b\n", "bad.bin": b"x", "bad.md": b"\xff\xfe", "null.md": b"a\0b", "big.md": b"x" * (512 * 1024 + 1), "limit.md": b"x" * (512 * 1024),
                 "long.md": b"x" * 20_001, "most.md": "ñ".encode() * 20_000, "keys.md": b"password = hunter2hunter2", "my-token.md": b"x"}
        project = lambda *more: ["project", "web", *more]
        steps = [project(), project("--instructions", "rules.md", "--add", "Notes.MD", "--add=data.csv"), project("--add", "@/other/Notes.MD", "--add", "Notes.MD", {"COLUMNS": "40", "FORCE_COLOR": "1"}), project("--remove", "data.csv", "--remove", "nothing", "--quitar", "Notes.MD"), project("--instructions", "most.md"), project("--instrucciones", "empty.md"),
                 project("--instructions", "empty.md"), ["project", "my garden: año", "--agregar", "limit.md"], ["project", "nobody", "--remove", "x"]]
        refused = [project(*more) for more in (("--add", "rules.md", "--add", "bad.bin"), ("--add", "bad.md"), ("--add", "null.md"), ("--add", "big.md"), ("--add", "keys.md"), ("--add", "my-token.md"), ("--add", "missing.md"), ("--add", "other"), ("--instructions", "long.md"), ("--instructions", "bad.md"),
                   ("--instructions", "missing.md"), ("--remove", "../ficha.md"), ("--remove", "a/b"), ("--remove", "."), ("--remove", ".."), ("--remove", "a..b"), ("--yes",))] + [["project", "a/b"], ["project"]]
        kept = {"proyectos/web/conocimiento/.hidden.md": b"x", "proyectos/web/conocimiento/zeta.txt": b"z", "proyectos/web/instrucciones.md": b"Old\r\none\n", "proyectos/web/conocimiento/folder/x.md": b"x"}
        self.compare({"steps": steps, "files": files}, {"steps": steps, "files": files, "home_files": kept, "config": {"language": "es"}}, {"steps": refused, "files": files, "home_files": kept})

    def test_chats(self):
        turns = [f"INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES('T-c{n}','ask','x','completed',{1000 + n}.5,1,'{json.dumps({'project': 'shop', 'session': session})}')" for n, session in enumerate(("s", "s", "s", "s-r2-r5", "a" * 58, "s-r3"))]
        chat = lambda *more, session="s": ["chat", "shop", session, *more]
        steps = [chat(), chat("--title", " Árbol de año "), chat("--pin"), chat("--title", "Cache", "--unpin"), chat("--branch", "T-c1"), chat("--branch", "T-c1", "--include"), chat("--rama", "T-c0"), chat("--branch", "T-c0", "--include", session="s-r2"), chat("--branch", "T-c5", "--incluir", session="s-r3"), chat("--fijar", "--titulo", "x" * 80, "--branch", "T-c2", "--include"),
                 chat("--branch", "T-c4", "--include", session="a" * 58), chat("--branch", "T-c3", session="s-r2-r5"), chat("--desfijar", {"COLUMNS": "40", "FORCE_COLOR": "1"}), ["chat", "web", "one"], ["chat", "nobody", "año: 1", "--include"]]
        refused = [chat("--branch", "T-c4"), chat("--title", "New", "--branch", "T-none"), chat("--title", " "), chat("--title", "x" * 81), chat("--pin", "--unpin"), chat("--branch", "c1"), chat(session="a/b"), ["chat", "shop"], chat("--export", "@/out.md"), chat("--export", "@/out.md")]
        self.compare({"steps": steps, "sql": turns}, {"steps": steps, "sql": turns, "config": {"language": "es"}}, {"steps": refused, "sql": turns})

    def test_an_accepted_answer_goes_to_the_brief(self):
        for n, (task, value, expected) in enumerate((("T-done", "accepted", True), ("T-done", "rejected", False), ("T-agent", "accepted", True), ("T-failed", "accepted", False), ("T-mine", "accepted", False), ("T-plan", "accepted", True))):
            with self.subTest(task=task, value=value):
                home = self.start(self.tmp / f"brief{n}", {"config": {"ficha_resumidor": None}})
                env = os.environ | {"CHORASTRA_HOME": str(home), "CHORASTRA_PYTHON": "no-such-python", "CHORASTRA_FICHA_AUTO": "1"}
                done = subprocess.run([str(RUST), "verdict", task, value], capture_output=True, env=env, cwd=self.tmp, timeout=60)
                self.assertEqual(done.returncode, 0, done.stderr)
                self.assertEqual("- " in wait_for_brief(home, expected), expected)


class TestWindow(RustServerCase):
    """The same decisions from the window of the app."""
    TURN = threading.Lock()

    def servers(self, *homes):
        """The Python server and the Rust one."""
        with self.TURN:                 # two that start at the same time could choose the same port
            found = [self.start(home, rust=n > 0, engine=NO_ENGINE if n else sys.executable) for n, home in enumerate(homes)]
        return found

    @staticmethod
    def ask(server, path, body):
        return http_json(server[1], path, method="POST", token=server[2], body=body, timeout=60)

    def stored(self, home):
        with closing(sqlite3.connect(home / "chorastra.db")) as c:
            rows = [c.execute("SELECT id, status, cancel_requested, meta FROM tasks ORDER BY id").fetchall(), c.execute("SELECT id, kind, text, project, state, closed_at IS NULL FROM notes ORDER BY id").fetchall(),
                    c.execute("SELECT task_id, type, data FROM events WHERE type NOT LIKE 'server%' ORDER BY seq").fetchall()]
        return re.sub(r'"duracion": [\d.]+|world\d+x\d', "<n>", repr(rows))

    def test_tasks_and_notes(self):
        homes = []
        for _ in range(2):
            homes.append(self.home(quota_auto_s=0))
            with Store(homes[-1] / "chorastra.db").tx() as c:
                add_tasks(c)
                c.execute("INSERT INTO notes(kind,text,created_at,project,state) VALUES('rule','x',1,'web','proposed')")
        python, rust = self.servers(*homes)
        for path, body in (("/api/verdict", {"task": "T-done", "value": "accepted"}), ("/api/verdict", {"task": "T-two", "value": "rejected", "attempt": "A-two-1"}), ("/api/verdict", {"task": "T-none", "value": "accepted"}), ("/api/verdict", {"task": "T-plan", "value": "aceptada"}),
                           ("/api/cancel", {"task": "T-done"}), ("/api/cancel", {"task": "T-none"}), ("/api/memory", {"action": "add", "kind": "next", "text": "- --one año", "project": "web"}), ("/api/memory", {"action": "accept", "id": 1}),
                           ("/api/memory", {"action": "close", "id": 2}), ("/api/run", {"id": "note-list", "args": {}}), ("/api/run", {"id": "reconcile", "args": {}})):
            with self.subTest(path=path, body=body):
                self.assertEqual(*support_expected.both(self, None, lambda is_rust: self.ask(rust if is_rust else python, path, body)))
        self.assertEqual(*support_expected.both(self, None, lambda is_rust: self.stored(homes[is_rust])))

    def test_the_brief_is_written_by_hand(self):
        old, text = "## Objetivo\nA garden, año 1\n", "## Goal\nA garden\n\n## Done\n- plan: one\n- plan: one"
        homes = [self.home(quota_auto_s=0) for _ in range(2)]
        for home in homes:
            Store(home / "chorastra.db")
            for name, content in (("ficha.md", old), ("ficha_hist/20250101-000000-000000.md", "old ñ")):
                write(home / "proyectos" / "web", {name: content.encode()})
        servers = self.servers(*homes)
        save = lambda text, before, project="web": {"project": project, "texto": text, "anterior": before}
        steps = [save(text, old), save(text, old), save(text, "", "año"), save("## Rules\n" + "- x\n" * 1200, ""), save("lost\n" + text, ""), save(text + "\n" * 2500, ""), save("## Goal\n" + "- line of the brief\n" * 124 + "- end of the brief\n", ""),
                 save(text, old, "a/b"), {"project": "web", "texto": text}, {"project": "web", "anterior": ""}, "?project=web&version=20250101-000000-000000", "?project=web&version=x", "?project=web", "?project=a/b&version=20250101-000000-000000", "?project=web&version=20250102-000000-000000"]
        clear = lambda answer: re.sub(r"\b20\d{6}-\d{6}-\d{6}", "<version>", json.dumps(answer))
        for step in steps:
            with self.subTest(step=str(step)[:80]):
                def said(server):
                    return clear(http_json(server[1], f"/api/ficha{step}", token=server[2], timeout=60) if isinstance(step, str) else self.ask(server, "/api/ficha", step))
                self.assertEqual(*support_expected.both(self, None, lambda is_rust: said(servers[is_rust])))
        kept = support_expected.both(self, None, lambda is_rust: sorted(
            (clear(path.relative_to(homes[is_rust]).as_posix()), path.read_bytes()) for path in (homes[is_rust] / "proyectos").rglob("*") if path.is_file()))
        self.assertEqual(kept[1], kept[0])

    def test_the_tests_of_a_project_run_by_themselves(self):
        code = "import os, sys; sys.stdout.reconfigure(encoding='utf-8'); print('año', os.path.basename(os.getcwd()), open('b.txt').read()); sys.exit(3)"
        fast = {"pruebas": ["python", "-c", code]}
        applied = {"project": "web", "applied": {"applied": ["b.txt"]}, "pruebas": {"copia": {"rc": 9}}}
        copy, real = {"task": "T-1", "scope": "copia"}, {"task": "T-1", "scope": "real"}
        code_files = {"tests/test_a.py": b"", "deep/a.py": b""}
        cases = [
            ({"meta": applied, "rules": {"web": fast}}, [copy, real]),
            ({"meta": applied, "rules": {"web": fast}, "sub": "src", "before": {"src/b.txt": b"b", "a.txt": b"a"}, "after": {"src/b.txt": b"c"}}, [copy, real]),
            ({"meta": {"proyecto": "web"}, "rules": {"web": {"pruebas": ["python", "-c", "import time; time.sleep(30)"], "pruebas_timeout_s": 1}}}, [copy]),
            ({"meta": {}, "rules": {"general": {"pruebas": ["no-such-program"]}}}, [copy]),
            *(({"meta": {}, "rules": {"general": {"pruebas": [name, "-c", "print(1)"]}}}, [copy]) for name in (sys.executable, sys.executable.removesuffix(".exe"), "no/such/program", "C:/no/such.exe", "claude-none/x.cmd")),
            ({"meta": {}, "after": code_files}, [copy]), ({"meta": {}, "after": {"tests/test_a.py": b"", "b.txt": b""}}, [copy]), ({"meta": {}, "after": {"a.py": b""}}, [copy]),
            ({"meta": {}, "after": {"a.py": b"", "tests/x": b""}}, [copy]),
            ({"meta": {"project": "web"}, "rules": {"web": fast}}, [real, {"task": "T-1", "scope": "x"}, {"task": "T-2", "scope": "copia"}, {"scope": "copia"}]),
            ({"meta": {"discarded": True}, "rules": {"general": fast}}, [copy]), ({"status": "running", "rules": {"general": fast}}, [copy]), ({"rules": {"general": {"pruebas": [""]}}}, [copy])]
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
            def both(numbered):
                n, (options, bodies) = numbered
                before = {"b.txt": b"b\n", "src/x.txt": b"x"}
                worlds = [World(Path(folder).resolve() / f"world{n}x{k}", **({"before": before, "after": {"b.txt": b"c\n"}} | options)) for k in range(2)]
                servers = self.servers(*(world.home for world in worlds))
                clear = lambda answer: re.sub(r'"duracion": [\d.]+', '"duracion": 0', json.dumps(answer))
                return support_expected.both(self, n, lambda is_rust: (
                    [clear(self.ask(servers[is_rust], "/api/pruebas", body)) for body in bodies], steady(self.stored(worlds[is_rust].home))))
            with ThreadPoolExecutor(3) as pool:
                for (options, _), (python, rust) in zip(cases, pool.map(both, enumerate(cases))):
                    with self.subTest(options=options):
                        self.assertEqual(rust, python)


if __name__ == "__main__":
    unittest.main()
