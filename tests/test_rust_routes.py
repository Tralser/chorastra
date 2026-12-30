"""What the window asks to the Rust server besides its lists: the same answers as the Python one, without its help.

Built and skipped like `test_rust_parity`.
"""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import random
import re
import sqlite3
import subprocess
import sys
import tempfile
import textwrap
import threading
import time
import unittest
from contextlib import closing
from http.server import ThreadingHTTPServer
from pathlib import Path
from unittest.mock import patch
from urllib.parse import urlencode

from chorastra import asked, projects
from chorastra.adapters import registry
from chorastra.keeper import close_lost
from chorastra.store import Store
from chorastra.ui_cmds import CATALOG

from tests.blackbox._harness import http_request
from tests.test_rust_ask import LocalServer, install_program
from tests.test_rust_chats import GARDEN, branch, compaction, notes, project_files, talk, together, verdicts
from tests.test_rust_parity import ROOT, fill, fill_details
from tests.test_rust_review import AFTER, BRIEF, FEW, World, clean, steady, write
from tests.test_rust_server import IGNORED, NO_ENGINE, RustServerCase
from tests.test_rust_upkeep import tables

PROVIDERS = sorted(registry())
SERVERS = (*([("python", False)] if support_expected.ANSWERS else []), ("rust", True))


class TestSimilarQuestions(RustServerCase):
    WORDS = ("garden bread sourdough winter plants cold water glass glasses bus buses bake baked quotas window año café piñata naïve "
             "guitar acoustic electric translate museum leaflet chapter whale whales a15 b2 x_1 mississippi banana bananas").split()
    ODD = ("don't", "DON’T", "n't", "xn't", "can't-do", "not", "Nunca", "sin", "no", "notable", "3", "42", "٣", "4.2", "a@b", "@notes.md", "@", "@@x", "(@y)", "½", "x²", "İstanbul", "ß", "🎵", "y" * 230, "ab" * 120)

    def question(self, rng: random.Random) -> str:
        return " ".join(rng.sample(self.WORDS, rng.randint(2, 7)) + rng.sample(self.ODD, rng.choice((0, 0, 0, 1, 2))))

    def altered(self, rng: random.Random, text: str) -> str:
        """Nearly the same question: a word misspelled, changed, moved, added or left out."""
        words = text.split(" ")
        for _ in range(rng.choice((0, 1, 1))):
            at = rng.randrange(len(words))
            change = rng.randrange(6)
            if change == 0:
                spot = rng.randint(0, len(words[at]))
                words[at] = words[at][:spot] + rng.choice("aesñ") + words[at][spot + rng.randint(0, 1):]
            elif change == 1:
                words[at] = rng.choice(self.WORDS)
            elif change == 2:
                rng.shuffle(words)
            elif change == 3:
                words.insert(at, rng.choice(("the", *self.WORDS, *self.ODD)))
            elif change == 4 and len(words) > 1:
                del words[at]
            else:
                words[at] = words[at].upper()
        return " ".join(words)

    def test_the_same_earlier_questions_are_found(self):
        rng, now = random.Random(11), time.time()
        home = self.home(quota_auto_s=0)
        store = Store(home / "chorastra.db")
        kept = [self.question(rng) for _ in range(30)]
        kept += [self.altered(rng, text) for text in kept * 5] + ["glass " * 80 + "garden winter", "word " * 4 + "\n garden\twinter  cold"]
        with store.tx() as c:
            projects.migrate(c)
            for n, text in enumerate(kept):
                meta = {"project": rng.choice(("web", "odd ñ")), "session": rng.choice(("one", "gone", "s")), **rng.choice(({}, {}, {}, {"verdict": "rechazada"}, {"verdict": "aceptada"}, {"automatic_audit": True}))}
                if rng.random() < 0.05:
                    del meta["session"]
                c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,?,?,?,?,?)",
                          (f"T-{n}", rng.choice(("ask", "ask", "ask", "council", "agent")), text, rng.choice(("completed",) * 5 + ("partial", "failed")), now - rng.randrange(60), now, json.dumps(meta)))
                for k in range(rng.choice((0, 1, 1, 1, 2, 3))):
                    c.execute("INSERT INTO attempts(id,task_id,provider,status,output,superseded_by,ended_at) VALUES(?,?,?,?,?,?,?)",
                              (f"A-{n}-{k}", f"T-{n}", rng.choice(("claude", "agy", "mine")), rng.choice(("succeeded",) * 5 + ("failed",)), rng.choice(("yes",) * 5 + ("  ", None)), rng.choice((None,) * 6 + ("A-0-0",)), now - rng.random()))
            c.execute("INSERT INTO session_meta(project,session,estado,updated_at) VALUES('web','gone','eliminado',?)", (now,))
            # A misspelled word between two that are equally alike: which one is chosen decides if the question is found.
            for n, text in enumerate(["trombone velvet harbour cinnamon stone stony lantern orchid"] + ["garden stone"] * 60):
                c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,'ask',?,'completed',?,1,?)", (f"T-S{n}", text, now, json.dumps({"project": "web", "session": "s"})))
                c.execute("INSERT INTO attempts(id,task_id,provider,status,output,ended_at) VALUES(?,?,'mine','succeeded','yes',1)", (f"A-S{n}", f"T-S{n}"))
        texts = [self.altered(rng, rng.choice(kept)) for _ in range(500)] + ["trombone velvet harbour cinnamon stonk", "", "garden", "garden " * 600 + "cold winter", "garden cold winter @notes.md"]
        routes = ["/api/similar?" + urlencode({"q": text, **rng.choice(({}, {"project": "web"}, {"project": "none"}))}) for text in texts]
        servers = [self.start(home, rust=False), self.start(home, engine=NO_ENGINE)]
        found = []
        for route in routes:
            answers = support_expected.both(self, None, lambda is_rust: http_request(servers[is_rust][1], route, token=servers[is_rust][2]))
            found.append(answers[1][1].count(b'"question": '))
            with self.subTest(route=route[:300]):
                self.assertEqual(*((status, body, {k: v for k, v in headers.items() if k not in IGNORED}) for status, body, headers in answers))
        self.assertTrue(all(found.count(n) > 30 for n in range(3)), f"{[found.count(n) for n in range(3)]}: the cases have to say something")


class StepsCase(RustServerCase):
    """The same requests to each server, one after the other, from the same data."""
    def same(self, prepare, steps: list, engine: list = (), **config) -> None:
        """`steps` succeed and `engine` are refused, both answered natively by Rust without an engine."""
        sides = support_expected.Sides(self)
        for is_rust in sides.of(False, True):
            home = self.home(quota_auto_s=0, **config)
            prepare(home)
            _, url, token = self.start(home, rust=is_rust, engine=NO_ENGINE if is_rust else sys.executable)
            said = [self.settle(http_request(url, path, body=body, token=token, timeout=60)[:2], home) for path, body in (*steps, *engine)]
            sides.append((said, self.left(home)))
        said, left = zip(*sides)
        for n, ((path, body), python, rust) in enumerate(zip((*steps, *engine), *said, strict=True)):
            with self.subTest(path=path, body=str(body)[:200], n=n):
                self.assertEqual(rust, python)
                if n < len(steps):
                    self.assertLess(python[0], 300, "every one of these has to be a success")
                else:
                    self.assertIn(python[0], (400, 404, 409))
        for name, content in left[0].items():
            with self.subTest(left=name):
                self.assertEqual(left[1][name], content)

    @staticmethod
    def settle(value, home: Path):
        """The same without the folder of the test and the time of now."""
        folder = str(home.parent)
        text = value.decode() if isinstance(value, bytes) else value
        if isinstance(text, str):
            for own in (folder, folder.replace("\\", "\\\\"), folder.replace("\\", "/")):
                text = text.replace(own, "<folder>")
            now = re.escape(str(int(time.time()))[:7])
            return re.sub(rf"\b{now}\d{{3}}\.\d+", "<now>", text)
        if isinstance(text, float) and abs(text - time.time()) < 900:
            return "<now>"
        return [StepsCase.settle(item, home) for item in text] if isinstance(text, (list, tuple)) else text

    def left(self, home: Path) -> dict:
        with closing(sqlite3.connect(home / "chorastra.db")) as c:
            found = {name: self.settle(rows, home) for name, rows in tables(c).items()}
        found["events"] = [row[2:] for row in found["events"] if not str(row[4]).startswith("server")]
        files = {path.relative_to(home).as_posix(): path.read_bytes() for path in home.rglob("*") if path.is_file() and "chorastra.db" not in path.name and "backups/copies" not in path.as_posix()}
        return {**found, "files": {name: self.settle(content.decode("utf-8", "backslashreplace"), home) for name, content in files.items()}}


class TestDecisions(StepsCase):
    """What the user decides about chats, projects, templates and plans."""
    @staticmethod
    def prepare(home: Path) -> None:
        now, start = time.time(), 1_700_000_000.5
        with Store(home / "chorastra.db").tx() as c:
            projects.migrate(c)
            def task(tid, at, kind="ask", status="completed", **meta):
                c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,?,?,?,?,?)", (tid, kind, f"about {tid}", status, start + at, start, json.dumps(meta)))
                c.execute("INSERT INTO attempts(id,task_id,provider,status,output,started_at,ended_at,duration_s,usage,owner_pid) VALUES(?,?,?,?,?,?,?,?,?,?)",
                          (tid.replace("T-", "A-"), tid, ("agy", "claude")[at % 2], {"completed": "succeeded"}.get(status, status), "an answer", start + at, start + at + 1, 1.25 if at else None, json.dumps({"input_total": 10 * at, "output": None}), os.getpid()))
            for n in range(4):
                task(f"T-c{n}", n, project="web", session="s", extra=n)
            plan = {"pasos": [{"n": 1, "tarea": "old", "tipo": "edit", "valido": True}, {"n": 2, "tarea": "other", "valido": True}, {"n": 3, "tarea": "x", "valido": False}], "steps": [{"number": 1, "task": "old", "type": "edit"}, 5, {"number": 2, "task": "other"}], "año": 1.0}
            task("T-plan", 5, "plan", plan=plan, other=[1])
            task("T-started", 6, "plan", plan=plan, step_results=[1])
            for n, (duel, status, more) in enumerate((("d1", "completed", {"verdict": "aceptada", "applied": {"applied": ["a"]}, "discarded": True, "pruebas": {"copia": {"rc": 0}}}), ("d1", "failed", {"pruebas": {"copia": {"rc": 1}}}), ("d2", "queued", {}), ("d1", "failed", {"project": "other", "verdict": "aceptada"}))):
                task(f"T-d{n}", 10 + n, "agent", status, **{"project": "web", "duel": duel, **more})
            c.execute("INSERT INTO session_meta(project,session,title,pinned,updated_at) VALUES('web','s','Árbol · rama 7',1,?)", (start,))
            for name in ("Plan", "Niño ÁRBOL"):
                c.execute("INSERT INTO project_templates VALUES('web',?,?,?)", (name.casefold(), name, "Do {{ what }} in {{where}}, {{what}} año"))
        write(home / "proyectos" / "web", {"instrucciones.md": "Año\r\n".encode(), "ficha.md": b"## Goal\nA garden\n", "ficha_hist/20250101-000000-000000.md": b"old", "conocimiento/b.md": b"b", "conocimiento/A.md": "ñ".encode(), "conocimiento/.x.md": b"x"})

    def test_chats_and_projects(self):
        chat = lambda **more: ("/api/chat", {"project": "web", "session": "s", **more})
        fork = lambda task="T-c1", include=True, **more: ("/api/fork", {"project": "web", "session": "s", "task": task, "include": include, **more})
        said = lambda text, **more: ("/api/project", {"project": "web", "instrucciones": text, **more})
        see = [(f"/api/project?project={name}", None) for name in ("web", "none")]
        self.same(self.prepare, [*see, said("Nuevo año 🎵\r\n" + "x" * 19_000), see[0], said(""), said(""), said("a", project="fresh"), see[0],
                                 chat(title="  Mañana  "), chat(pinned=False), chat(estado="archivado"), chat(pinned=True), chat(estado=None), chat(title=None), chat(title="x", pinned=False, estado="eliminado"), chat(session="new", pinned=True), chat(session="new", estado=None, title="New"),
                                 fork(), fork("T-c0", False), fork("T-c0", session="s-r2"), fork("T-c1", session="s-r2"), ("/api/sessions", None),
                                 ("/api/today", {"dismiss": ["T-c1", "T-d1", "nothing"]}), ("/api/today", {"dismiss": ["nothing"]})],
                  [("/api/project?project=a%2Fb", None), said("x" * 20_001), said(5), said("a", project="a/b"), chat(), chat(title=" "), chat(title="x" * 81), chat(pinned=1), chat(estado="other"),
                   chat(session="", title="x"), fork("T-none"), fork(include=1), fork("T-c1", project="a/b"), ("/api/today", {"dismiss": []}), ("/api/today", {"dismiss": [1]}), ("/api/today", {})])

    def test_duels(self):
        self.same(self.prepare, [("/api/duel?id=d1&project=web", None), ("/api/duel?id=d1", None), ("/api/duel?id=d2&project=other", None)], [("/api/duel?id=none", None), ("/api/duel", None)])

    def test_templates(self):
        do = lambda action, name="Plan", **more: ("/api/templates", {"action": action, "project": "web", "name": name, **more})
        see = [(f"/api/templates?project={name}", None) for name in ("web", "none")]
        fill = {"what": "a\\1 {{where}} ñ", "where": "b"}
        self.same(self.prepare, [*see, do("save", " New ", body="{{a}} {{ b_1\t}} {{a}} {{1x}} {{}}"), do("save", "Newer", body=" x \n", original="new"), do("save", "NEWER", body="y", original="Newer"), see[0],
                                 do("expand", values=fill), do("expand", "niño árbol", values=fill), do("expand", "newer"), do("expand", "newer", values={}), do("remove", "NEWER"), do("save", "Zeta", body="x"), do("save", "alfa", body="x"), see[0]],
                  [do("save", body="x"), do("save", "Niño árbol", body="x", original="Plan"), do("save", "x", body=" "), do("save", "x", body="a\0"), do("save", "x", body="x" * 20_001), do("save", "x", body="x", original="none"), do("save", "", body="x"), do("save", "x" * 81, body="x"), do("save", "a\nb", body="x"),
                   do("save", "x", body="x", project="a/b"), do("remove", "none"), do("expand", "none", values={}), do("expand"), do("expand", values={"what": "a", "where": " "}), do("expand", values={**fill, "more": "x"}), do("expand", values={"what": "x" * 45_000, "where": "b"}),
                   do("expand", values={"what": "a\0", "where": "b"}), do("expand", values=[1]), do("other"), ("/api/templates?project=a%2Fb", None), ("/api/templates", None)])

    def test_a_plan_kept_without_the_kinds_of_its_steps(self):
        def old(home):
            steps = [{"n": 1, "tarea": "Fix the gate", "valido": True}, {"n": 2, "tarea": "Think", "valido": True}, {"n": 3, "tipo": "[Edit]"}, {"n": 4, "valido": False}]
            plan = {"pasos": steps, "steps": [{"number": 1}, {"number": 2}, {"number": 4, "task": "crea x"}, {"number": 9, "type": "odd"}]}
            self.prepare(home)
            with Store(home / "chorastra.db").tx() as c:
                c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES('T-old','plan','x','completed',1,1,?)", (json.dumps({"project": "web", "session": "old", "plan": plan}),))
        self.same(old, [("/api/task/T-old", None), ("/api/session?project=web&session=old", None), ("/api/task/T-plan", None)])

    def test_odd_values_are_read_like_the_engine_reads_them(self):
        ask = lambda path, **body: (f"/api/{path}", body)
        self.same(self.prepare, [("/api/events?since=1_0", None), ("/api/events?since=+-1", None), ask("chat", project="a/b", session="", title=None), ask("checks", project={}, repo=[]), ask("checks", project=True)],
                  [("/api/events?since=1__0", None), ("/api/events?since=_1", None), ask("chat", project="a/b", session="", pinned=5), ask("chat", project="a/b", session="s", pinned=True), ask("chat", project="web", session="a/b", pinned=True), ask("checks", project=-1), ask("plan/edit", task=5, step=1, text="x"), ask("agent", folder=str(Path(__file__).parent), task="x", provider="nobody"),
                   *(ask("pruebas", scope="copia", **task) for task in ({}, {"task": 5}, {"task": True}, {"task": ""})), *(ask(path, task=1.5, confirm=True) for path in ("apply", "undo", "discard")), ask("ask", prompt="a\0b", providers=["claude"]), ask("ask", prompt=5, providers=[])])

    def test_steps_of_a_plan(self):
        edit = lambda step=1, task="T-plan", **more: ("/api/plan/edit", {"task": task, "step": step, **more})
        self.same(self.prepare, [edit(text=" new\ntext\u2028ñ "), edit(type=" TEXT "), edit(2, text="both", type="edit"), edit(2, tipo="text"), edit(1, "  T-plan ", text="x" * 1000, type=None)],
                  [edit(), edit(text=" "), edit(text="x" * 1001), edit(text=5), edit(type="other"), edit(type=None, tipo="edit"), edit(3, text="x"), edit(9, text="x"), edit(0, text="x"), edit("1", text="x"), edit(True, text="x"), edit(1, "T-started", text="x"), edit(1, "T-c1", text="x"), edit(1, "T-none", text="x"), edit(1, "x", text="x")])


class TestStreams(StepsCase):
    """What the models are writing, while they do it."""
    SAID = ["Año\n", "🎵 two", ""]

    def lines(self, provider: str) -> str:
        """The file of an attempt, with events of every kind and others that are not known."""
        text = lambda kind, said: {"type": kind, "text": said}
        delta = [{"type": "stream_event", "event": {"type": "content_block_delta", "delta": text("text_delta", said)}} for said in self.SAID]
        tool = {"type": "tool_use", "name": "Read", "input": {"file_path": "src/a b.py"}}
        events = {
            "claude": [*delta, {"type": "stream_event", "event": {"type": "content_block_delta", "delta": text("thinking_delta", "no")}}, {"type": "stream_event", "event": 5}, {"type": "stream_event"}, {"type": "system"}],
            "whole": [{"type": "assistant", "message": {"content": [text("text", said), tool, "loose"]}} for said in self.SAID[:2]] + [{"type": "assistant", "message": 5}, {"type": "assistant", "message": {"content": None}}, {"type": "result", "subtype": "success"}, {"type": "result", "is_error": True}],
            "codex": [{"type": "item.completed", "item": item} for item in (text("agent_message", self.SAID[0] * 90), text("agent_message", ""), {"type": "file_change", "changes": [{"path": "a.py"}, {"path": "ñ/b.py"}, 5]}, {"type": "reasoning", "text": "no"}, {"type": "file_change"}, 5)] + [{"type": "turn.completed"}, {"type": "turn.failed"}, {"type": "thread.started"}],
            "agy": [{"event": "step_update", "step_update": {"step_type": "tool", "state": state, "tool_name": "run", "tool_info": {"parameters": {name: value}}}} for state in ("ACTIVE", "ERROR", "DONE") for name, value in (("CommandLine", "git  status"), ("Path", "C:\\x\\b.py"), ("AbsolutePath", "/a/b/"))] + [{"event": "result", "result": {"status": "SUCCESS", "response": "x"}}, {"event": "result", "result": {"denied_actions": [{"action": "write"}]}}],
        }.get(provider, [{"delta": said} for said in self.SAID] + [{"delta": 5}, {"output": "end"}])
        return "\n".join(["cut\": 1}", "", "[1]", *(json.dumps(event, ensure_ascii=n % 2 > 0) for n, event in enumerate(events)), '{"delta": "not yet'])

    def prepare(self, home: Path) -> None:
        with Store(home / "chorastra.db").tx() as c:
            for n, (kind, provider, status) in enumerate([("ask", name, "queued") for name in ("claude", "whole", "codex", "agy", "mine", "fake:slow", "gone")] + [("ask", "claude", "succeeded"), ("ask", "agy", "failed")] + [("agent", name, "queued") for name in ("claude", "whole", "codex", "agy", "mine")] + [("agent", "claude", "succeeded")]):
                c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,'x',?,1,1,'{}')", (f"T-{n}", kind, status))
                for k in range(1 + n % 2):
                    c.execute("INSERT INTO attempts(id,task_id,provider,status,started_at,output) VALUES(?,?,?,?,?,?)", (f"A-{n}-{k}", f"T-{n}", {"whole": "claude"}.get(provider, provider), status, 1700000000.5 - k, "the año" if status == "succeeded" else None))
                    if k == 0 or n > 3:
                        write(home / "runs" / f"A-{n}-{k}", {"stream.jsonl": self.lines(provider).encode()})
            c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at) VALUES('T-empty','agent','x','queued',1,1)")
            c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at) VALUES('T-long','ask','x','queued',1,1)")
            c.execute("INSERT INTO attempts(id,task_id,provider,status) VALUES('A-long','T-long','mine','queued')")
            write(home / "runs" / "A-long", {"stream.jsonl": ("\n".join(json.dumps({"delta": f"{n} año "}) for n in range(190_000))).encode()})

    def test_texts_and_steps_are_read_the_same(self):
        local = [{"name": "mine", "model": "m", "style": "ollama", "vision": False, "url": "http://127.0.0.1:9/api/chat"}]
        asked = [(f"/api/ask/stream?task=T-{n}", None) for n in (*range(16), "empty", "long")]
        steps = [(f"/api/agent/stream?task=T-{n}{more}", None) for n in (*range(9, 15), "empty") for more in ("", "&offset=0", "&offset=60", "&offset=999999")]
        self.same(self.prepare, asked[:15] + asked[16:] + steps, [asked[15], ("/api/ask/stream", None), ("/api/ask/stream?task=x", None), ("/api/agent/stream?task=T-1", None), ("/api/agent/stream?task=T-9&offset=-1", None), ("/api/agent/stream?task=T-9&offset=x", None), ("/api/agent/stream", None)], local_models=local)


class TestFiles(StepsCase):
    """The folders that can be chosen, and what is added to a question."""
    @staticmethod
    def settle(value, home: Path):
        """What the root of the disk and the folder of the user have inside belongs to one computer, so it is only compared, never kept."""
        if support_expected.KEPT and isinstance(value, tuple) and value[1].startswith(b'{"path"'):
            told = json.loads(value[1])
            if Path(told["path"]) in (Path.home(), Path(home.anchor)):
                value = value[0], json.dumps({**told, "dirs": "<folders>", "more": None}).encode()
        return StepsCase.settle(value, home)

    def test_folders_and_mentions(self):
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        place, repo, plain = (Path(folder.name) / name for name in ("", "Ñandú repo", "plain"))
        write(repo, {**{f"src/{n:02d} Año.py": b"x" for n in range(20)}, ".env": b"A=1", "node_modules/a.js": b"x", "__PyCache__/b": b"x", "keys/id_rsa": b"x", "README.md": b"x", "secret.txt": b"x", "plan.txt": b"x"})
        write(plain, {".hidden/a": b"", ".ssh/a": b"", "Zeta/a": b"", "alfa/a": b"", "Éxito/a": b"", "file.txt": b""})
        for n in range(501):
            (place / "many" / f"f{n}").mkdir(parents=True)
        for order in (("init", "-q"), ("add", "-f", ".")):
            subprocess.run(["git", "-c", "core.autocrlf=false", *order], cwd=repo, check=True, capture_output=True)
        dirs = lambda path: ("/api/dirs?" + urlencode({"path": path}), None)
        mention = lambda repo, text: ("/api/mentions?" + urlencode({"repo": repo, "q": text}), None)
        asked = ("", "@", "@d", "iff", "plan", "diff", "map", "STAGED", "file:", "@file:src/1", "file", "readme", "año", " 01 ", "env", "rsa", "secret", "none")
        def prepare(home):
            Store(home / "chorastra.db")
            (home / "protected_paths.json").write_text('{"components": ["plan.txt"]}')
        self.same(prepare, [("/api/dirs", None), dirs(str(plain)), dirs(str(place / "many")), dirs(str(plain / ".." / "plain")), dirs(Path(folder.name).anchor),
                                      *(mention(str(repo), text) for text in asked), *(mention(where, "") for where in ("", " ", str(plain), str(plain / "none"), f" {repo} "))],
                  [dirs(str(plain / "none")), dirs(str(plain / "file.txt")), dirs(str(plain / ".ssh"))])

    def send(self, home: Path, rust: bool, sent: list) -> list:
        _, url, token = self.start(home, rust=rust, engine=NO_ENGINE if rust else sys.executable)
        return [http_request(url, path, method="POST", token=token, body=raw, headers={"X-Nombre": name} if name is not None else {})[:2] for path, raw, name in sent]

    def test_images_and_texts_are_kept_the_same(self):
        png, webp = b"\x89PNG\r\n\x1a\n" + b"x" * 40, b"RIFF\0\0\0\0WEBPVP8 "
        kept = [("/api/image", raw, None) for raw in (png, b"\xff\xd8\xff\xe0", webp, png)]
        kept += [("/api/attach", raw, name) for raw, name in (("año\r\n".encode(), "a%C3%B1o%20+1.md"), ("año\r\n".encode(), "other.txt"), (b"x = 1", "a.py"), (b"\xef\xbb\xbfx", "%zz%.csv"), (b"l", "x" * 116 + ".txt"))]
        left = [("/api/image", raw, None) for raw in (b"GIF89a", b"RIFF1234WAVE", b"\x89PNG", png + b"x" * 5_000_000)]
        left += [("/api/attach", raw, name) for raw, name in ((b"x", None), (b"x", ""), (b"x", "a/b.txt"), (b"x", "a%2Fb.txt"), (b"x", "a%5Cb.txt"), (b"x", "c:b.txt"), (b"x", "%0A.txt"), (b"x", "%C2%85.txt"), (b"x", ".."), (b"x", ".env"), (b"x", "a.exe"), (b"x", "my token.txt"), (b"x", "x" * 117 + ".txt"),
                 (b"", "a.txt"), (b"a\0", "a.txt"), (b"\xff", "a.txt"), (b"x" * 200_001, "a.txt"), (b"key = sk-ant-api03-" + b"abcdefghijklmnopqrst" * 4, "a.txt"))]
        homes = [self.home(quota_auto_s=0) for _ in range(2)]
        python, rust = support_expected.both(self, None, lambda is_rust: self.send(homes[is_rust], is_rust, kept + left))
        for sent, one, other in zip(kept + left, python, rust, strict=True):
            with self.subTest(sent=str(sent)[:100]):
                self.assertEqual(other, one)
                if sent in left:
                    self.assertIn(one[0], (400, 413))
                else:
                    self.assertEqual(one[0], 200)
        files = support_expected.both(self, None, lambda is_rust: {path.relative_to(homes[is_rust]).as_posix(): path.read_bytes() for path in (homes[is_rust] / "adjuntos").rglob("*") if path.is_file()})
        self.assertEqual(*files)
        self.assertEqual(len(files[0]), 7)


class TestSettings(StepsCase):
    LOCAL = [{"name": "mine", "model": "m", "style": "ollama", "vision": True, "url": "http://127.0.0.1:9"}, {"name": "two", "model": "n", "style": "openai", "vision": False, "url": "http://127.0.0.1:9"}]

    @staticmethod
    def prepare(home: Path) -> None:
        with Store(home / "chorastra.db").tx() as c:
            projects.migrate(c)
            for n, meta in enumerate(({"project": "web", "pruebas": {"copia": {"rc": 0, "duracion": 1.50, "x": 1}, "real": {}, "other": {"rc": 1}}}, {"proyecto": "old", "pruebas": {"copia": {"rc": None}, "real": 5}},
                                      {"pruebas": {"real": {"rc": 1, "duracion": 2}}}, {"project": "web", "pruebas": {"copia": {"rc": 9}}})):
                c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,'agent','x','completed',1,?,?)", (f"T-{n}", 10 - n, json.dumps(meta)))

    def test_settings_and_preferences(self):
        see = [(f"/api/settings?project={name}", None) for name in ("web", "old", "general", "none")]
        put = lambda project="web", **more: ("/api/settings", {"project": project, **more})
        prefer = lambda mode="chat", project="web", **chosen: ("/api/model-preference", {"project": project, "mode": mode, "selection": chosen or None})
        notes = lambda budget, **more: ("/api/memory", {"action": "budget", "project": "web", "memory_budget": budget, **more})
        self.same(self.prepare, [*see, put(modo="edicion"), put(umbral_tokens=5000), put(umbral_tokens=None, modo="lectura"), put(cadena=["agy", "claude"]), put(ejecutores=["claude"]), put(cadena=None, ejecutores=None), put("old", modo="lectura", cadena=["agy"]),
                                 put(auxiliary_model="mine"), put(auxiliary_model=" two "), put("old", auxiliary_model="NONE", umbral_tokens=0), put(auxiliary_model=None), see[0],
                                 prefer(providers=["claude"]), prefer("council", providers=["claude", "agy"], model="", auditor=""), prefer("audit", providers=["claude"], auditor="agy"), prefer("agente", providers=["mine", "claude"]), prefer("plan", providers=["agy"]), see[0], prefer(), prefer("plan"), prefer("plan", "none"), see[0], notes(300), notes(12_000, project="old"), see[0], notes(None), notes(None, project=""), see[0]],
                  [("/api/settings?project=a%2Fb", None), ("/api/settings", None), put(), put("a/b", modo="lectura"), put(modo="other"), put(modo=None), put(umbral_tokens=-1), put(umbral_tokens=True), put(umbral_tokens=1.5), put(cadena=["nobody"]), put(cadena="agy"), put(auxiliary_model="claude"), put(auxiliary_model="nobody"),
                   prefer("other", providers=["claude"]), prefer(providers=[]), prefer(providers=["nobody"]), prefer(providers=["claude", "agy"]), prefer("council", providers=["claude"]), prefer("council", providers=["claude", "claude"]), prefer("audit", providers=["claude"]), prefer("audit", providers=["claude"], auditor="claude"),
                   prefer(providers=["claude"], auditor="agy"), prefer(providers=["claude"], more=1), prefer(providers="claude"), prefer("chat", "a/b", providers=["claude"]), notes(299), notes(12_001), notes("300"), notes(True), notes(300, project="a/b"), notes(300, project=" ")],
                  local_models=self.LOCAL, session_summarizer="two", ficha_resumidor="mine", session_budget="deep")

    def test_metrics(self):
        for seed, days in ((3, ("", "?days=7", "?days=30")), (8, ("?days=30",))):
            home = self.home(quota_auto_s=0, language=("en", "es")[seed % 2], local_models=self.LOCAL)
            fill(home, seed, 12)
            fill_details(home, seed)
            with Store(home / "chorastra.db").tx() as c:
                c.execute("UPDATE attempts SET usage='{}' WHERE usage=''")
            # Every server does this when it starts, and the figures would change between two requests.
            close_lost(Store(home / "chorastra.db"))
            servers = [self.start(home, rust=rust, engine=NO_ENGINE if rust else sys.executable) for rust in (False, True)]
            for day in days:
                with self.subTest(seed=seed, day=day):
                    python, rust = support_expected.both(self, None, lambda is_rust: http_request(servers[is_rust][1], "/api/metrics" + day, token=servers[is_rust][2])[:2])
                    self.assertEqual(rust, python)
                    self.assertGreater(len(json.loads(python[1])["modes"]), 1, "the case has to say something")
            self.assertEqual(*support_expected.both(self, None, lambda is_rust: http_request(servers[is_rust][1], "/api/metrics?days=8", token=servers[is_rust][2])[:2]))
            self.assertEqual(http_request(servers[1][1], "/api/metrics?days=8", token=servers[1][2])[0], 400)


class TestLater(StepsCase):
    """Messages that wait, and whether everything is ready."""
    def prepare(self, home: Path) -> None:
        soon = lambda hours: time.strftime("%Y-%m-%dT%H:00:00+00:00", time.gmtime(time.time() + hours * 3600))
        with Store(home / "chorastra.db").tx() as c:
            for window, left, hours in (("Claude / Weekly Limit Remaining", 60, 90), ("Claude / Five Hour Limit Remaining", 40, 3)):
                c.execute("INSERT INTO quota_obs(provider,window,unit,remaining,resets_at,state,source,observed_at) VALUES('claude',?,'%',?,?,'available','claude /usage',?)", (window, left, soon(hours), time.time() - 5))
            for window, left, hours in (("Gemini Models / Weekly Limit Remaining", 3, 50), ("Gemini Models / Five Hour Limit Remaining", 1, 4)):
                c.execute("INSERT INTO quota_obs(provider,window,unit,remaining,resets_at,state,source,observed_at) VALUES('agy',?,'%',?,?,'available','agy usage',?)", (window, left, soon(hours), time.time() - 5))
            for n, state in enumerate(("waiting", "failed", "sent", "waiting"), 1):
                c.execute("INSERT INTO scheduled(id,project,session,kind,body,objective,due_at,first_due_at,created_at,state,error) VALUES(?,'web','s','ask','{}','x',9e9,9e9,1,?,?)", (n, state, "why" if state == "failed" else None))

    def test_messages_are_kept_and_withdrawn(self):
        at = int(time.time()) + 3000
        add = lambda kind="ask", body=None, when=None, **more: ("/api/later", {"action": "add", "project": "web", "session": "s", "kind": kind, "body": {"prompt": " Año \"x\" ", "providers": ["claude"]} if body is None else body, "when": when or {"at": at}, **more})
        plan, agent = {"objetivo": "Do ñ", "cadena": ["claude", "agy"], "data": "public"}, {"carpeta": str(Path(__file__).parent), "tarea_txt": "Fix", "provider": "claude"}
        cancel = lambda n: ("/api/later", {"action": "cancel", "id": n})
        self.same(self.prepare, [add(), add(when={"at": at + 0.5}), add(when={"at": at - 3030}), add("plan", plan), add("agent", agent), add("duel", {"folder": agent["carpeta"], "task": "Do", "provider": ["claude", "agy"]}), add(when={"provider": "claude"}), add(when={"provider": "agy", "at": "x"}), add(when={"provider": None, "at": at}), cancel(1), cancel(2)],
                  [add(when={"at": 5}), add(when={"at": at + 15 * 86400}), add(when={"at": "x"}), add(when={"at": True}), add(when={"provider": "codex"}), add(when={"provider": "nobody"}), add(when={"provider": 3}), add(body={"prompt": " "}), add("other"), add("models", {}), add("plan", {"objetivo": "run x"}), add("agent", {**agent, "provider": "nobody"}),
                   add(session="a/b"), add(body=[1]), cancel(1), cancel(3), cancel(99), cancel("4"), cancel(True), ("/api/later", {"action": "other", "id": 4}), ("/api/later", {"action": "now", "id": 99})])
        full = lambda home: [Store(home / "chorastra.db"), sqlite3.connect(home / "chorastra.db", isolation_level=None).executescript("INSERT INTO scheduled(project,session,kind,body,objective,due_at,first_due_at,created_at,state) " + " UNION ALL ".join(["SELECT 'web','s','ask','{}','x',9e9,9e9,1,'waiting'"] * 19)).close()]
        self.same(full, [add()], [add()])

    def test_health_is_the_same(self):
        for language, more, prepare in (("en", {"local_models": TestSettings.LOCAL}, self.prepare), ("es", {"quota_reserve_pct": 60.5, "burst_max_commercial": 0}, self.busy), ("en", {"local_models": TestSettings.LOCAL, "local_launchers": {name: {"script": __file__, "profile": "p"} for name in ("mine", "two")}}, self.busy),
                                        ("es", {"quota_reserve_pct": 40}, self.prepare), ("en", {"quota_reserve_pct": 20}, self.little_left)):
            self.same(prepare, [("/api/health", None)], language=language, **more)

    def little_left(self, home: Path) -> None:
        """Only one plan can be used."""
        self.prepare(home)
        with Store(home / "chorastra.db").tx() as c:
            c.execute("UPDATE quota_obs SET remaining=25 WHERE provider='claude' AND window LIKE '%Weekly%'")
            for provider, window in (("codex", "Codex / Weekly Limit Remaining"), ("agy", "Claude and GPT models / Weekly Limit Remaining")):
                c.execute("INSERT INTO quota_obs(provider,window,unit,remaining,state,source,observed_at) VALUES(?,?,'%',2,'available',?,?)", (provider, window, "agy usage" if provider == "agy" else "codex", time.time() - 5))

    def busy(self, home: Path) -> None:
        self.prepare(home)
        now = time.time()
        with Store(home / "chorastra.db").tx() as c:
            for n, (status, more) in enumerate((("failed", {}), ("partial", {}), ("failed", {"dismissed": "x"}), ("completed", {}), ("completed", {"verdict": "aceptada"}))):
                c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,'ask','x',?,?,?,?)", (f"T-{n}", status, now - n, now, json.dumps(more)))
                c.execute("INSERT INTO attempts(id,task_id,provider,status,started_at,ended_at) VALUES(?,?,'claude',?,?,?)", (f"A-{n}", f"T-{n}", "succeeded" if status == "completed" else "failed", now - 60, now - 50))
            c.execute("INSERT INTO accounts(provider,label,confirmed,observed_at,source) VALUES('claude','my ñ',1,1,'user')")
            for state, kind in (("proposed", "decision"), ("active", "blocker"), ("proposed", "rule")):
                c.execute("INSERT INTO notes(kind,text,created_at,project,state,source) VALUES(?,'año',1,'web',?,NULL)", (kind, state))


class TestContext(StepsCase):
    """What would go along with a question."""
    def model(self) -> dict:
        server = ThreadingHTTPServer(("127.0.0.1", 0), LocalServer)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return {"name": "mine", "model": "m", "style": "ollama", "vision": True, "url": f"http://127.0.0.1:{server.server_port}"}

    def compare(self, prepare, steps, engine=(), **config):
        self.same(prepare, steps, engine, local_models=[self.model()], **config)

    @staticmethod
    def ask(prompt=GARDEN, mode="chat", **more):
        return "/api/context", {"project": "general", "session": "s", "prompt": prompt, "mode": mode, **more}

    @staticmethod
    def attached(home: Path) -> None:
        write(home / "adjuntos", {"00000000000000ff/a ñ.txt": "año".encode() * 700, "00000000000000ee/b.txt": b"x"})

    def test_everything_of_a_project(self):
        ask, files = self.ask, ["00000000000000ff", "00000000000000ff", "00000000000000ee"]
        def everything(home):
            together(talk(9), project_files, notes(), verdicts("claude", 3, 1), verdicts("mine", 3, 1), self.attached)(home)
            (home / "proyectos" / "general" / "conocimiento" / "b.md").write_text("El jardín se riega\nen verano por la noche.\n", encoding="utf-8")
            with Store(home / "chorastra.db").tx() as c:
                c.execute("UPDATE attempts SET usage='{\"input_total\": 5000}' WHERE provider='claude'")
                c.execute("UPDATE tasks SET kind='council' WHERE id IN ('T-old-claude-1','T-old-mine-1')")
        steps = [ask(), ask(images=3, data="work", prefer="local"), ask("hola", providers=["claude"], project="other", files=files[2:]), *(ask(mode=mode) for mode in ("council", "audit", "plan", "agente")), *(ask(exclude=[part]) for part in ("instructions", "memory", "knowledge", "history", "files")), ask(exclude=["memory", "history", "memory"], mode="plan"),
                 *(ask(budget=budget) for budget in ("economico", "profundo", "", None)), ask(session=None), ask(session="other"), ask(project="other"), ask(files=files), ask(files=files, exclude=["files"]), ask(files=["gone"], exclude=["files"]), ask(files=[], exclude=None),
                 ask(providers=["claude", "agy", "claude", "nobody"]), ask(providers=["claude"], images=3), ask(providers=["mine"], images=1), ask("x" * 25_000, providers=["agy", "mine"]), ask(providers=["nobody"]), ask(providers=[]),
                 ask("hola", providers=["claude"], project="other"), ask("```a``` ```b```"), ask(" ñ " + "x" * 4000), ask(""), ask("write to a@b.com, @anne"), ask(data="public", prefer="local"), ask(data="other", prefer=5), ask(repo=""), ask(repo="none")]
        left = [ask("see @diff"), ask("(@file:a.md)"), ask(mode="other"), ask(project="a/b"), ask(session="a/b"), ask(session=""), ask(budget="deep"), ask(budget=5), ask(providers="claude"), ask(providers=["a"] * 9), ask(providers=[1]), ask(images=5), ask(images=True), ask(images=-1), ask(exclude=["other"]), ask(exclude="files"), ask(files=["gone"]), ask(files=files * 2), ask(files="x"), ask(prompt=None), ask(repo=5)]
        # A mention that cannot be read is told in the answer, not refused.
        self.compare(everything, [*steps, *left[:2]], left[2:])
        # Knowledge for some files only depends on the ones that are attached.
        self.compare(together(notes(), project_files, self.attached), [ask(files=files), ask()])

    def test_nobody_can_answer(self):
        steps = [self.ask(images=1), self.ask(images=1, data="work", prefer="local"), self.ask(images=1, providers=["claude"])]
        for language in ("en", "es"):
            self.same(talk(2), steps, local_models=[{**self.model(), "vision": False}], language=language)
        home = self.home(quota_auto_s=0, local_models=[{**self.model(), "vision": False}])
        _, url, token = self.start(home, engine=NO_ENGINE)
        routing = json.loads(http_request(url, steps[0][0], body=steps[0][1], token=token)[1])["routing"]
        self.assertEqual((routing["ok"], routing["chosen"], len(routing["reasons"])), (False, [], 1))

    def test_summaries_and_settings(self):
        for prepare, config in ((compaction(), {}), (branch, {"session_budget": "profundo"}), (together(project_files, notes(), lambda home: (home / "permisos.json").write_text('{"general": {"memory_budget": 700}}')), {"language": "es", "knowledge_char_budget": 90})):
            self.compare(prepare, [self.ask(), self.ask(budget="economico"), self.ask(mode="agente")], **config)


class TestCommands(StepsCase):
    """Each request runs the same command. A Python that only writes down what it is asked takes the place of the engine."""
    RECORDER = """import json, os, sys
said = sys.orig_argv[sys.orig_argv.index("-m") + 1:] if "-m" in sys.orig_argv else []
if said[:1] == ["chorastra.app_worker"]:
    os._exit(1)
if said[:1] == ["chorastra"] and said[1] != "ui":
"""
    # Several may write at once, and on Windows the end of a file is found first and written afterwards.
    WRITE = """
import time
for _ in range(1000):
    try:
        os.close(os.open(os.environ["SAID"] + ".lock", os.O_CREAT | os.O_EXCL))
        break
    except (FileExistsError, PermissionError):
        time.sleep(0.01)
with open(os.environ["SAID"], "a", encoding="utf-8") as out:
    out.write(json.dumps(said[1:]) + "\\n")
os.remove(os.environ["SAID"] + ".lock")
if "FAIL" in said:
    sys.stdout.write("out año\\n")
sys.stderr.write("first\\nlast " + said[1] + "\\nwarning: this one does not count\\n")
sys.stderr.flush()
os._exit({"FAIL": 1, "THREE": 3}.get(said[-1], 0))
"""
    RECORDER += textwrap.indent(WRITE, "    ")
    PROGRAM = "import json, os, sys\nsaid = sys.argv\n" + WRITE

    def said(self, steps: list) -> list:
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        (Path(folder.name) / "sitecustomize.py").write_text(self.RECORDER, encoding="utf-8")
        (Path(folder.name) / "work ñ").mkdir()
        self.assertTrue(install_program(Path(folder.name) / "recorder", self.PROGRAM))
        recorder = Path(folder.name) / ("recorder.exe" if os.name == "nt" else "recorder")
        both = support_expected.Sides(self)
        for rust in both.of(False, True):
            home = self.home(quota_auto_s=0, language="en")
            write(home / "adjuntos", {"0123456789abcdef.png": b"x", "00000000000000aa.webp": b"x", "00000000000000ff/a ñ.txt": b"x", "00000000000000ee/b.txt": b"x", "00000000000000dd/c": b"x", "00000000000000dd/d": b"x"})
            Store(home / "chorastra.db")
            out = home / "said"
            out.touch()
            with patch.dict(os.environ, {"PYTHONPATH": folder.name, "SAID": str(out), "CHORASTRA_TEST_COMMAND": str(recorder)}):
                _, url, token = self.start(home, rust=rust)
                if not rust:        # otherwise the steps would be done, not written down
                    subprocess.run([sys.executable, "-m", "chorastra", "check that it writes"], cwd=ROOT, capture_output=True, timeout=30)
                    self.assertEqual(out.read_text(encoding="utf-8"), '["check that it writes"]\n')
                    out.write_text("")
            answers = []
            for path, body in steps:
                before = len(out.read_text(encoding="utf-8").splitlines())
                body = json.loads(json.dumps(body).replace("<work>", json.dumps(str(Path(folder.name) / "work ñ"))[1:-1]))
                status, answer, _ = http_request(url, path, body=body, token=token, timeout=30)
                answers.append(self.settle([status, answer, [str(json.loads(line)) for line in out.read_text(encoding="utf-8").splitlines()[before:]]], home))
            both.append(answers)
        return both

    def test_every_command_of_the_table(self):
        given = {"task": "T-1", "attempt": "A-1", "name": "web ñ", "int": 7, "bool": True, "area": "--two\nlines ñ", "text": " --a text ", "folder": "<work>"}
        def value(field):
            choices = PROVIDERS if field.get("choices") == "providers" else field.get("choices")
            if field["t"] in ("choice", "multi"):
                one = choices[-1] if choices else "3" if field["flag"] == "--step" else " a, b"
                return one if field["t"] == "choice" else [one, " ", choices[0] if choices else "4"]
            return given[field["t"]]
        steps, words = [], {"text": "x\ny", "name": "a/b", "task": "x", "attempt": "T-1", "int": -1, "bool": 1, "choice": "nothing", "folder": "<work>/none", "area": "a\0", "multi": ["\1"]}
        run = lambda command, args, **more: steps.append(("/api/run", {"id": command["id"], "args": args, **more}))
        left = []
        for command in CATALOG:
            fields = command["fields"]
            everything = {field["n"]: value(field) for field in fields if (command["id"], field["n"]) not in (("ask", "model"), ("delegate", "tests"))}
            run(command, everything, confirm=True)
            run(command, {field["n"]: value(field) for field in fields if field["req"]}, confirm=True)
            left += [("/api/run", {"id": command["id"], "args": {**everything, field["n"]: words[field["t"]]}, "confirm": True}) for field in fields]
            left += [("/api/run", {"id": command["id"], "args": {name: given for name, given in everything.items() if name != field["n"]}, "confirm": True}) for field in fields if field["req"]][:1]
            if command["preview"] in ("dry", "estimar"):
                run(command, everything)
        act = lambda name, confirm=True, **args: ("/api/run", {"id": name, "args": args, "confirm": confirm})
        steps += [act("ask", prompt="x", model="m", provider=["agy"]), act("agente", carpeta="<work>", tarea_txt="x"), act("list", n="12"), act("list", n="", pendientes=False, desde=None), act("orchestrator", cadena="claude\nagy"), act("plan", objetivo="runs"), act("orchestrator", cadena=[" "]), act("init", False, carpeta="<work>"), act("init", False, carpeta="<work>", aprobar="a.txt"), act("agent", carpeta="<work>/../work ñ", tarea_txt="x"), act("follow", False, tarea="T-1", op="compare"), ("/api/run", {"id": "today"}), ("/api/run", {"id": "today", "args": None})]
        left += [act("ask", prompt="x", model="m"), act("ask", prompt="x", model="m", provider=["agy", "claude"]), act("plan", objetivo=" run x"), act("nothing"), act("list", other=1), act("list", n=10_000_001), act("list", n="1.5"), act("show", tarea="T-" + "x" * 41), act("search", texto="x" * 501), act("ask", prompt="x" * 20_001), act("ask", prompt="x", y=["a"] * 13), act("plan-run", tarea="T-1", paso=["x"]), act("brief", accion="view"), ("/api/run", {"args": {}}), ("/api/run", {"id": "today", "args": [1]})]
        python, rust = self.said([*steps, *left])
        for at, (step, one, other) in enumerate(zip((*steps, *left), python, rust, strict=True)):
            with self.subTest(step=str(step)[:300]):
                if at < len(steps):
                    self.assertEqual(other, one)
                    self.assertEqual((one[0] in (200, 202), len(one[2])), (True, 1))
                else:
                    self.assertEqual(other, one)
                    self.assertEqual(other[2], [])
                    self.assertNotIn(one[0], (200, 202))

    def test_the_table_and_what_a_command_would_spend(self):
        def measured(home):
            verdicts("claude", 3, 0)(home)
            verdicts("agy", 2, 0)(home)
            with Store(home / "chorastra.db").tx() as c:
                c.execute("UPDATE attempts SET usage='{\"input_total\": 15000}'")
        act = lambda name, **args: ("/api/run", {"id": name, "args": args})
        folder = str(Path(__file__).parent)
        steps = [("/api/commands", None), act("agent", carpeta=folder, tarea_txt="x" * 999, provider="claude"), act("agent", carpeta=folder, tarea_txt="x"), act("duel", folder=folder, task="ñ", provider=["claude", "agy", "mine"]), act("plan", objetivo="x"), act("plan", objetivo="x", project="own", cadena=["agy"]), act("plan", objetivo="x", project="own"),
                 act("reassign", tarea="T-1", to="codex"), act("approve-plan", tarea="T-1"), act("plan-run", tarea="T-1"), act("delegate", repo=folder, file="a", function="f", instruction="x", provider=["mine"]),
                 act("follow", tarea="T-1", op="critique", by="claude"), act("delegate", repo=folder, file="a", function="f", instruction="x", tests="python -m unittest")]
        for language in ("en", "es"):
            home = self.home(quota_auto_s=0, language=language, local_models=TestSettings.LOCAL)
            measured(home)
            (home / "orquestacion.json").write_text('{"own": {"cadena": ["claude"], "ejecutores": ["agy"]}}')
            servers = [self.start(home, rust=rust, engine=NO_ENGINE if rust else sys.executable) for rust in (False, True)]
            for path, body in steps:
                with self.subTest(language=language, body=str(body)[:200]):
                    python, rust = support_expected.both(self, None, lambda is_rust: http_request(servers[is_rust][1], path, body=body, token=servers[is_rust][2])[:2])
                    self.assertEqual(rust, python)
                    self.assertEqual(python[0], 200)

    def test_the_same_commands(self):
        ask = lambda prompt="What?", providers=("claude",), **more: ("/api/ask", {"prompt": prompt, "providers": list(providers), **more})
        agent = lambda **more: ("/api/agent", {"folder": "<work>", "task": " Fix -- it ", "provider": "claude", **more})
        act = lambda path, **body: (f"/api/{path}", body)
        image, text = "0123456789abcdef", "00000000000000ff"
        chat = {"session": "s", "project": "web"}
        good = [ask(" --año \n🎵 "), ask(providers=("claude", "agy")), ask(data="public"), ask(data=""), ask(providers=["auto"], prefer="local"), ask(find=1, map=True, repo="<work>"), ask(effort="xhigh"), ask(effort="other"), ask(effort=""), ask(model="a:b/c-1.0_x"),
                ask(auditor="agy", auditor_model="m"), ask(auditor="", auditor_model=""), ask(y=[" one ", "--two"]), ask(y=None), ask(use_reserve=True), ask(use_reserve=1), ask(**chat), ask(session="s", memory=1, presupuesto="deep"), ask(**chat, presupuesto="other"), ask(memory=1), ask(session="", project="a/b"),
                ask(images=[image, "00000000000000aa"]), ask(images=[]), ask(files=[text, text, "00000000000000ee"]), ask(files=[text], exclude=["memory", "history", "memory"]), ask(files=["none"], exclude=["files"]), ask(exclude=[]), ask("x" * 20_000),
                ask("THREE", auditor="agy"), agent(), agent(data="work", effort="high"), agent(data=None, effort=None), agent(effort=""), act("approve-plan", task="T-1"), act("approve-plan", task="T-1", confirmo_gasto=True), act("approve-plan", task="T-1", confirmo_gasto=1),
                *(act("verdict", task="T-1", value=value) for value in ("aceptada", "rejected")), act("verdict", task="T-1", value="accepted", attempt="A-1"), act("verdict", task="T-1", value="accepted", attempt=""), act("cancel", task="T-1"),
                act("memory", action="close", id=3), act("memory", action="accept", id=4), act("memory", action="reject", id=-1), act("memory", action="add", text=" use ñ "), act("memory", action="add", text="--x", kind="rule", project="web")]
        # The command is the same, and it ends with an error.
        bad = [ask("FAIL"), ask("THREE"), agent(task="FAIL"), act("memory", action="add", text="FAIL")]
        # Refused before there is any command.
        left = [ask(" "), ask("x" * 20_001), ask(providers=[]), ask(providers=["A"]), ask(providers=["claude"] * 7), ask(data="other"), ask(prefer="local"), ask(providers=["auto"], prefer="x"), ask(repo="<work>/none"), ask(model="-x"), ask(model="x" * 61), ask(auditor="auto"), ask(auditor="A"), ask(providers=("claude", "agy"), auditor="agy"), ask(auditor_model="m"), ask(auditor="agy", auditor_model="-"),
                ask(y=[" "]), ask(y=["x"] * 9), ask(y=["x" * 4001]), ask(session="a/b"), ask(session="s", project="a/b"), ask(images=["x"]), ask(images=["00000000000000bb"]), ask(images=[image] * 5), ask(files=["00000000000000dd"]), ask(files=["x"]), ask(files=[text] * 6), ask(exclude=["x"]),
                agent(folder=""), agent(folder="<work>/none"), agent(task=" "), agent(task="x" * 20_001), agent(data=""), agent(effort="xhigh"), act("approve-plan", task="x"), act("approve-plan", task="T-" + "x" * 63), act("approve-plan"), act("verdict", task="x", value="accepted"), act("verdict", task="T-1", value="x"),
                act("verdict", task="T-1", value="accepted", attempt="x"), act("cancel", task="T-" + "x" * 39), act("cancel"), act("memory", action="close", id=0), act("memory", action="close", id="1"), act("memory", action="accept"), act("memory", action="x", id=1), act("memory", action="add", text=" "), act("memory", action="add", text="x" * 2001), act("memory", action="add", text="x", kind="x"), act("memory", action="add", text="x", project="a/b")]
        for step, python, rust in zip((*good, *bad, *left), *self.said([*good, *bad, *left]), strict=True):
            with self.subTest(step=str(step)[:300]):
                if step in left:
                    self.assertIn(python[0], (400, 404))
                    self.assertEqual(rust, python)
                    self.assertEqual([python[2], rust[2]], [[], []])
                else:
                    self.assertEqual(rust, python)
                    self.assertEqual((python[0] < 300, len(python[2])), (step in good, 1))


class TestCommandLogs(RustServerCase):
    """Each launched command keeps its own stderr log so concurrent rejections never mix reasons."""

    HOOK = textwrap.dedent("""\
        import os, sys, time
        from pathlib import Path

        said = sys.orig_argv[sys.orig_argv.index("-m") + 1:] if "-m" in sys.orig_argv else []
        if said[:1] == ["chorastra.app_worker"]:
            os._exit(1)
        if said[:1] == ["chorastra"] and len(said) > 1 and said[1] != "ui":
            signals = Path(os.environ["CMD_LOG_SIGNALS"])
            prompt = said[-1]

            def wait_for(name: str, limit: float) -> bool:
                deadline = time.monotonic() + limit
                target = signals / name
                while time.monotonic() < deadline:
                    if target.exists():
                        return True
                    time.sleep(0.005)
                return False

            if prompt == "ORDER_A":
                (signals / "a_ready").write_text("1", encoding="utf-8")
                wait_for("sigue", 2.0)
                sys.stderr.write("FIRST_A_LINE\\nREASON_FROM_A\\n")
                sys.stderr.flush()
                (signals / "hecho").write_text("1", encoding="utf-8")
                os._exit(2)
            if prompt == "ORDER_B":
                sys.stderr.write("FIRST_B_LINE\\nREASON_FROM_B\\nwarning: trailing warning\\n")
                sys.stderr.flush()
                (signals / "sigue").write_text("1", encoding="utf-8")
                wait_for("hecho", 1.5)
                os._exit(2)
            if prompt == "CONC_1":
                (signals / "c1_ready").write_text("1", encoding="utf-8")
                wait_for("c2_ready", 1.5)
                sys.stderr.write("FIRST_C1\\nREASON_CONC_1\\n")
                sys.stderr.flush()
                (signals / "c1_written").write_text("1", encoding="utf-8")
                wait_for("c2_written", 1.5)
                os._exit(2)
            if prompt == "CONC_2":
                (signals / "c2_ready").write_text("1", encoding="utf-8")
                wait_for("c1_ready", 1.5)
                sys.stderr.write("FIRST_C2\\nREASON_CONC_2\\n")
                sys.stderr.flush()
                (signals / "c2_written").write_text("1", encoding="utf-8")
                wait_for("c1_written", 1.5)
                os._exit(2)
            if prompt == "WARN_ONLY":
                sys.stderr.write("warning: one\\n   \\nwarning: two\\n")
                sys.stderr.flush()
                os._exit(2)
            if prompt == "EMPTY_ERR":
                os._exit(7)
            if prompt == "LONG_UNICODE":
                line = ("áñ🎵🌟é" * 120) + "TAIL_END"
                sys.stderr.write("ignored first line\\n" + line + "\\nwarning: tail\\n")
                sys.stderr.flush()
                os._exit(2)
            if prompt == "BAD_UTF8":
                sys.stderr.buffer.write(b"first\\nbad \\xff\\xfe bytes \\xc3( end\\n")
                sys.stderr.buffer.flush()
                os._exit(2)
            if prompt == "OK_CMD":
                sys.stdout.write("STDOUT_SECRET_OK\\n")
                sys.stdout.flush()
                sys.stderr.write("STDERR_OK_ONCE\\n")
                sys.stderr.flush()
                os._exit(0)
            if prompt == "FAIL_CMD":
                sys.stdout.write("STDOUT_SECRET_FAIL\\n")
                sys.stdout.flush()
                sys.stderr.write("STDERR_FAIL_ONCE\\n")
                sys.stderr.flush()
                os._exit(2)
            if prompt == "AUDIT_FAIL":
                sys.stdout.write("STDOUT_SECRET_AUDIT\\n")
                sys.stdout.flush()
                sys.stderr.write("STDERR_AUDIT_ONCE\\n")
                sys.stderr.flush()
                os._exit(3)
            if prompt == "SILENT_OK":
                sys.stdout.write("STDOUT_SECRET_SILENT\\n")
                sys.stdout.flush()
                os._exit(0)
            if prompt == "LONG_CMD":
                sys.stdout.write("STDOUT_SECRET_LONG\\n")
                sys.stdout.flush()
                (signals / "long_started").write_text("1", encoding="utf-8")
                wait_for("release_long", 10.0)
                sys.stderr.write("STDERR_LONG_ONCE\\n")
                sys.stderr.flush()
                (signals / "long_exiting").write_text("1", encoding="utf-8")
                os._exit(0)
            if prompt == "KEEP_OWN":
                sys.stderr.write("KEEP_OWN_LOG_REASON\\n")
                sys.stderr.flush()
                os._exit(2)
            if prompt == "LATER_ORDER":
                sys.stderr.write("FIRST_LATER\\nREASON_FROM_LATER\\n")
                sys.stderr.flush()
                (signals / "sigue").write_text("1", encoding="utf-8")
                wait_for("hecho", 1.5)
                os._exit(2)
            os._exit(0)
    """)

    def _start_hooked(self, is_rust: bool, *, language: str = "en", setup=None):
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        signals = Path(folder.name) / "signals"
        signals.mkdir()
        bins = Path(folder.name) / "bins"
        bins.mkdir()
        install_program(bins / "codex", "import sys\nsys.exit(0)\n")
        (Path(folder.name) / "sitecustomize.py").write_text(self.HOOK, encoding="utf-8")
        first, body = self.HOOK.split("said = ", 1)
        program = first + 'said = ["chorastra", *sys.argv[1:]]\n' + body.split("\n", 1)[1]
        self.assertTrue(install_program(Path(folder.name) / "recorder", program))
        recorder = Path(folder.name) / ("recorder.exe" if os.name == "nt" else "recorder")
        home = self.home(quota_auto_s=0, language=language, allow_commercial=True)
        store = Store(home / "chorastra.db")
        now = time.time()
        with store.tx() as c:
            c.execute("INSERT INTO accounts(provider,label,confirmed,observed_at,source) VALUES('codex','test',1,?,'user')", (now,))
            c.execute(
                "INSERT INTO quota_obs(provider,window,unit,remaining,state,source,observed_at) VALUES('codex','Codex / Weekly','%',80,'available','codex',?)",
                (now,),
            )
        if setup is not None:
            setup(home, Path(folder.name))
        path_env = f"{bins}{os.pathsep}{os.environ.get('PATH', '')}"
        with patch.dict(os.environ, {"PYTHONPATH": folder.name, "CMD_LOG_SIGNALS": str(signals), "PATH": path_env, "CHORASTRA_TEST_COMMAND": str(recorder)}):
            proc, url, token = self.start(home, rust=is_rust)
        return proc, url, token, home, signals

    @staticmethod
    def _own_logs(home: Path) -> list[Path]:
        return sorted(p for p in home.iterdir() if re.fullmatch(r"ui-ask-[0-9a-f]{16}\.log", p.name))

    @staticmethod
    def _ask(url: str, token: str, prompt: str, **extra):
        return http_request(
            url,
            "/api/ask",
            method="POST",
            token=token,
            body={"prompt": prompt, "providers": ["codex"], **extra},
            timeout=15,
        )

    def test_interleaved_rejections_keep_each_reason_apart(self):
        for label, is_rust in SERVERS:
            with self.subTest(server=label):
                _, url, token, home, signals = self._start_hooked(is_rust)
                res_a: list = []

                def run_a():
                    res_a.append(self._ask(url, token, "ORDER_A"))

                t_a = threading.Thread(target=run_a, daemon=True)
                t_a.start()
                deadline = time.monotonic() + 5.0
                while not (signals / "a_ready").exists():
                    self.assertLess(time.monotonic(), deadline, f"{label}: ORDER_A did not start")
                    time.sleep(0.01)

                status_b, body_b, _ = self._ask(url, token, "ORDER_B")
                t_a.join(timeout=10)
                self.assertEqual(len(res_a), 1, f"{label}: ORDER_A did not finish")
                payload_b = json.loads(body_b)
                payload_a = json.loads(res_a[0][1])
                self.assertEqual((status_b, res_a[0][0]), (400, 400))
                self.assertEqual(payload_b["error"], "REASON_FROM_B", f"{label}: {payload_b}")
                self.assertNotIn("REASON_FROM_A", payload_b["error"])
                self.assertEqual(payload_a["error"], "REASON_FROM_A", f"{label}: {payload_a}")
                common = (home / "ui-ask.log").read_text(encoding="utf-8")
                self.assertEqual(common.count("REASON_FROM_A"), 1)
                self.assertEqual(common.count("REASON_FROM_B"), 1)
                self.assertEqual(self._own_logs(home), [])

    def test_two_concurrent_rejections_each_get_own_reason(self):
        for label, is_rust in SERVERS:
            with self.subTest(server=label):
                _, url, token, home, _ = self._start_hooked(is_rust)
                out: dict[str, tuple] = {}

                def run(tag: str):
                    out[tag] = self._ask(url, token, tag)

                t1 = threading.Thread(target=run, args=("CONC_1",), daemon=True)
                t2 = threading.Thread(target=run, args=("CONC_2",), daemon=True)
                t1.start()
                t2.start()
                t1.join(timeout=10)
                t2.join(timeout=10)
                self.assertEqual((out["CONC_1"][0], out["CONC_2"][0]), (400, 400))
                self.assertEqual(json.loads(out["CONC_1"][1])["error"], "REASON_CONC_1")
                self.assertEqual(json.loads(out["CONC_2"][1])["error"], "REASON_CONC_2")
                common = (home / "ui-ask.log").read_text(encoding="utf-8")
                self.assertEqual(common.count("REASON_CONC_1"), 1)
                self.assertEqual(common.count("REASON_CONC_2"), 1)
                self.assertEqual(self._own_logs(home), [])

    def test_warning_only_and_empty_stderr_fall_back_to_code_message(self):
        from chorastra import messages

        for language in ("en", "es"):
            for label, is_rust in SERVERS:
                with self.subTest(language=language, server=label):
                    _, url, token, home, _ = self._start_hooked(is_rust, language=language)
                    status_w, body_w, _ = self._ask(url, token, "WARN_ONLY")
                    status_e, body_e, _ = self._ask(url, token, "EMPTY_ERR")
                    self.assertEqual((status_w, status_e), (400, 400))
                    self.assertEqual(json.loads(body_w)["error"], messages.text("err_command_code", {"language": language}, code=2))
                    self.assertEqual(json.loads(body_e)["error"], messages.text("err_command_code", {"language": language}, code=7))
                    self.assertEqual(self._own_logs(home), [])

    def test_long_unicode_emoji_and_invalid_utf8_reason(self):
        results: dict[str, dict[str, str]] = {}
        for label, is_rust in SERVERS:
            _, url, token, home, _ = self._start_hooked(is_rust)
            st_l, body_l, _ = self._ask(url, token, "LONG_UNICODE")
            st_u, body_u, _ = self._ask(url, token, "BAD_UTF8")
            self.assertEqual((st_l, st_u), (400, 400))
            err_l = json.loads(body_l)["error"]
            err_u = json.loads(body_u)["error"]
            self.assertEqual(len(err_l), 500)
            self.assertEqual(err_l, ("áñ🎵🌟é" * 100))
            self.assertIn("\ufffd", err_u)
            self.assertTrue(err_u.startswith("bad ") and err_u.endswith(" end"))
            self.assertEqual(self._own_logs(home), [])
            results[label] = {"long": err_l, "utf8": err_u}
        self.assertEqual(results["rust"], results.get("python", results["rust"]))

    def test_ok_rejected_audited_and_long_commands_fold_once_and_clean_up(self):
        for label, is_rust in SERVERS:
            with self.subTest(server=label):
                def seed_big_log(home: Path, _tmp: Path):
                    (home / "ui-ask.log").write_bytes(b"X" * 300_000)

                _, url, token, home, signals = self._start_hooked(is_rust, setup=seed_big_log)

                # Empty stderr still trims an oversized common ui-ask.log and drops stdout.
                st_s, _, _ = self._ask(url, token, "SILENT_OK")
                self.assertEqual(st_s, 202)
                self.assertLess((home / "ui-ask.log").stat().st_size, 100_000)
                self.assertEqual(self._own_logs(home), [])

                # Succeeded, rejected, and auditor-failed (code 3 -> 202) commands.
                self.assertEqual(self._ask(url, token, "OK_CMD")[0], 202)
                st_f, body_f, _ = self._ask(url, token, "FAIL_CMD")
                self.assertEqual((st_f, json.loads(body_f)["error"]), (400, "STDERR_FAIL_ONCE"))
                self.assertEqual(self._ask(url, token, "AUDIT_FAIL", auditor="fake")[0], 202)
                self.assertEqual(self._own_logs(home), [])

                # Long command that outlives the 2.5 s wait window.
                st_long, body_long, _ = self._ask(url, token, "LONG_CMD")
                self.assertEqual((st_long, json.loads(body_long)), (202, {"started": True}))
                self.assertTrue((signals / "long_started").exists())
                # While alive, its own log exists on disk.
                self.assertEqual(len(self._own_logs(home)), 1)
                (signals / "release_long").write_text("1", encoding="utf-8")

                deadline = time.monotonic() + 10.0
                while time.monotonic() < deadline:
                    if not is_rust:
                        http_request(url, "/api/state", method="GET", token=token, timeout=5)
                    common_bytes = (home / "ui-ask.log").read_bytes()
                    if b"STDERR_LONG_ONCE" in common_bytes and not self._own_logs(home):
                        break
                    time.sleep(0.05)

                self.assertEqual(self._own_logs(home), [], f"{label}: leftover own log after long command")
                common = (home / "ui-ask.log").read_text(encoding="utf-8", errors="replace")
                for marker in ("STDERR_OK_ONCE", "STDERR_FAIL_ONCE", "STDERR_AUDIT_ONCE", "STDERR_LONG_ONCE"):
                    self.assertEqual(common.count(marker), 1, f"{label}: {marker} count mismatch")
                # Trigger another reap/request to verify nothing gets appended twice.
                http_request(url, "/api/state", method="GET", token=token, timeout=5)
                common_again = (home / "ui-ask.log").read_text(encoding="utf-8", errors="replace")
                self.assertEqual(common_again.count("STDERR_LONG_ONCE"), 1)
                # Stdout must never appear in any file inside home.
                for path in home.iterdir():
                    if path.is_file():
                        self.assertNotIn(b"STDOUT_SECRET_", path.read_bytes(), f"{label}: stdout leaked into {path.name}")

    def test_unwritable_common_log_preserves_own_log_and_still_answers(self):
        for label, is_rust in SERVERS:
            with self.subTest(server=label):
                def block_common_log(home: Path, _tmp: Path):
                    # A directory at ui-ask.log forces append to fail on every OS (even as root on Linux).
                    (home / "ui-ask.log").mkdir()

                _, url, token, home, _ = self._start_hooked(is_rust, setup=block_common_log)
                st, body, _ = self._ask(url, token, "KEEP_OWN")
                self.assertEqual(st, 400)
                self.assertEqual(json.loads(body)["error"], "KEEP_OWN_LOG_REASON")
                kept = self._own_logs(home)
                self.assertEqual(len(kept), 1, f"{label}: own log should stay when common append fails")
                self.assertIn("KEEP_OWN_LOG_REASON", kept[0].read_text(encoding="utf-8"))

    def test_startup_sweeps_only_old_regular_own_logs(self):
        for label, is_rust in SERVERS:
            with self.subTest(server=label):
                symlink_created: list[bool] = [False]
                outside_holder: list[Path] = []

                def plant_leftovers(home: Path, tmp: Path):
                    old_ts = time.time() - 2 * 86_400
                    recent_ts = time.time() - 60

                    stale = home / "ui-ask-0123456789abcdef.log"
                    stale.write_text("STALE_TWO_DAYS\n", encoding="utf-8")
                    os.utime(stale, (old_ts, old_ts))

                    recent = home / "ui-ask-fedcba9876543210.log"
                    recent.write_text("RECENT_STAY\n", encoding="utf-8")
                    os.utime(recent, (recent_ts, recent_ts))

                    similar_1 = home / "ui-ask-similar.log"
                    similar_1.write_text("SIMILAR_STAY\n", encoding="utf-8")
                    os.utime(similar_1, (old_ts, old_ts))

                    similar_2 = home / "ui-ask-0123456789abcdef.log.bak"
                    similar_2.write_text("BACKUP_STAY\n", encoding="utf-8")
                    os.utime(similar_2, (old_ts, old_ts))

                    folder_named = home / "ui-ask-aaaaaaaaaaaaaaaa.log"
                    folder_named.mkdir()
                    (folder_named / "inside.txt").write_text("DIR_STAY\n", encoding="utf-8")
                    os.utime(folder_named, (old_ts, old_ts))

                    outside = tmp / "outside_secret.txt"
                    outside.write_text("OUTSIDE_SYMLINK_SECRET\n", encoding="utf-8")
                    os.utime(outside, (old_ts, old_ts))
                    outside_holder.append(outside)
                    link = home / "ui-ask-bbbbbbbbbbbbbbbb.log"
                    try:
                        os.symlink(outside, link)
                        symlink_created[0] = True
                    except OSError:
                        pass

                _, _, _, home, _ = self._start_hooked(is_rust, setup=plant_leftovers)
                self.assertFalse((home / "ui-ask-0123456789abcdef.log").exists(), f"{label}: stale own log not removed")
                common = (home / "ui-ask.log").read_text(encoding="utf-8")
                self.assertEqual(common.count("STALE_TWO_DAYS"), 1)
                self.assertNotIn("RECENT_STAY", common)
                self.assertNotIn("SIMILAR_STAY", common)
                self.assertNotIn("BACKUP_STAY", common)
                self.assertNotIn("OUTSIDE_SYMLINK_SECRET", common)
                self.assertTrue((home / "ui-ask-fedcba9876543210.log").is_file())
                self.assertTrue((home / "ui-ask-similar.log").is_file())
                self.assertTrue((home / "ui-ask-0123456789abcdef.log.bak").is_file())
                self.assertTrue((home / "ui-ask-aaaaaaaaaaaaaaaa.log").is_dir())
                self.assertTrue((home / "ui-ask-aaaaaaaaaaaaaaaa.log" / "inside.txt").is_file())
                if symlink_created[0]:
                    self.assertTrue((home / "ui-ask-bbbbbbbbbbbbbbbb.log").is_symlink())
                    self.assertTrue(outside_holder[0].is_file())

    def test_scheduled_message_rejection_keeps_its_own_reason(self):
        for label, is_rust in SERVERS:
            with self.subTest(server=label):
                _, url, token, home, signals = self._start_hooked(is_rust)
                store = Store(home / "chorastra.db")
                future = time.time() + 3600
                body_json = json.dumps({"prompt": "LATER_ORDER", "providers": ["codex"], "use_reserve": True})
                with store.tx() as c:
                    c.execute(
                        "INSERT INTO scheduled(project,session,kind,body,objective,provider,due_at,first_due_at,created_at,state) "
                        "VALUES('general','s','ask',?,'LATER_ORDER',NULL,?,?,?,'waiting')",
                        (body_json, future, future, time.time()),
                    )
                    sched_id = c.execute("SELECT last_insert_rowid()").fetchone()[0]

                res_a: list = []
                t_a = threading.Thread(target=lambda: res_a.append(self._ask(url, token, "ORDER_A")), daemon=True)
                t_a.start()
                deadline = time.monotonic() + 5.0
                while not (signals / "a_ready").exists():
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(0.01)

                st, ans, _ = http_request(
                    url,
                    "/api/later",
                    method="POST",
                    token=token,
                    body={"action": "now", "id": sched_id},
                    timeout=15,
                )
                t_a.join(timeout=10)
                self.assertEqual(st, 200, ans)
                (row,) = store.query("SELECT state, error FROM scheduled WHERE id=?", (sched_id,))
                self.assertEqual(row["state"], "failed", f"{label}: {row}")
                self.assertEqual(row["error"], "REASON_FROM_LATER", f"{label}: {row}")
                self.assertNotIn("REASON_FROM_A", row["error"])
                self.assertEqual(self._own_logs(home), [])


class TestReview(RustServerCase):
    """An agent's changes, reviewed from the window, each program with the same folder."""
    def both(self, steps: list, **options) -> list:
        out = support_expected.Sides(self)
        root = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(clean, root)
        for is_rust in out.of(False, True):
            world, said = World(root / "w", **options), []
            server = self.start(world.home, rust=is_rust, engine=NO_ENGINE if is_rust else sys.executable)
            for step in steps:
                if callable(step):
                    step(world)
                    continue
                path, body = step
                status, answer, _ = http_request(server[1], path, body=body, token=server[2], timeout=60)
                said.append((step, status, steady(answer)))
            self.stop(server[0])
            left = world.left()
            left["files"] = [file for file in left["files"] if not file[0].endswith(".zip")]      # the daily safety copy
            out.append((said, left))
            clean(world.root)
        return out

    def compare(self, steps, engine=(), **options):
        """Every step has the same answer. The ones that only the engine can answer leave everything as it was."""
        (python, left), (rust, own) = self.both(steps, **options)
        for n, (one, other) in enumerate(zip(python, rust, strict=True)):
            with self.subTest(step=one[0], options=options.keys()):
                if n in engine:
                    self.assertEqual((other[1], one[1] == 503), (503, False))
                else:
                    self.assertEqual(other, one)
        self.assertEqual(own, left)

    def test_changes_are_read_applied_undone_and_discarded(self):
        see, back = ("/api/changes?task=T-1", None), ("/api/undo?task=T-1", None)
        apply = lambda **chosen: ("/api/apply", {"task": "T-1", "selection": {name.replace("__", "."): blocks for name, blocks in chosen.items()}})
        undo, discard = ("/api/undo", {"task": "T-1", "confirm": True}), ("/api/discard", {"task": "T-1"})
        everything = ("/api/apply", {"task": "T-1", "selection": dict.fromkeys(AFTER)})
        web = {"project": "web", "commit": "abc", "pruebas": {"copia": {"rc": 0}}}
        rules = {"web": {"allow_paths": ["*.txt", "src/**"], "deny_paths": [".\\src/deep/B*"], "modo": "edicion"}}
        mine = lambda world: write(world.repo, {"lf.txt": b"mine\n", "crlf.txt": None})
        with patch.dict(os.environ, {"CHORASTRA_FICHA_AUTO": "0"}):
            self.compare([see, everything, see, back, undo, see, back, discard, see], brief=BRIEF, meta=web)
            self.compare([see, apply(lf__txt=[2, 0], crlf__txt=[1], gone__txt=None, nothing=None, end__txt=[9]), back, mine, back, undo, see], config={"language": "es"}, is_git=False)
            self.compare([see, everything, see, undo], rules=rules, meta=web)
            self.compare([see, apply(data__bin=None), apply(), apply(lf__txt=["0"]), apply(lf__txt=[True]), apply(lf__txt=[-1]), ("/api/apply", {"task": "T-2", "selection": {"a": None}}), ("/api/undo", {"task": "T-1"}), ("/api/undo", {"task": "T-1", "confirm": True}),
                          ("/api/changes?task=T-2", None), ("/api/changes", None), ("/api/discard", {"task": "T-2"}), ("/api/undo?task=T-1", None)], after=FEW, rules=rules, meta=web)
            self.compare([everything, ("/api/undo", {"task": "T-1"}), see])


if __name__ == "__main__":
    unittest.main()
