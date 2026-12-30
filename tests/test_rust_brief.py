"""The brief of a project must be read, brought up to date and undone the same by the Rust program."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import random
import re
import sqlite3
import subprocess
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path

from chorastra import brief
from chorastra.brief_cli import actualizar_pendientes, quitar_hecho_tarea
from chorastra.store import Store
from tests.test_rust_ask import LocalServer, Sending
from tests.test_rust_parity import RUST
from tests.test_rust_review import FEW, World, clean

TEXT = "## Goal\nA garden, año 1\n\n## Decisions\n- Wood\n* Stone\n\n  ## Done \n- plan: Dig.\n- chat: Ask\n\n## Pending\n- Water\n\n## Rules\n- Be kind\n"
WRITTEN = {
    "scribe": "<think>\n## Goal\nno\n</think>\nHere it is:\n\n## Goal\nA garden, año 1\n## Decisions\n- Wood\n* Stone\n## Done\n- plan: Dig.\n- chat: Ask\n- Water\n## Rules\n- Be kind\n",
    "short": "## Goal\nA garden\n", "most": "## Goal\nA garden, año 1\n## Decisions\n- Wood\n* Stone\n## Done\n- plan: Dig.\n- chat: Ask\n", "long": "## Goal\nA garden, año 1\n## Decisions\n- Wood\n- Stone\n## Done\n" + "- something else was done\n" * 200,
}


class Scribes(LocalServer):
    """A server with models that write briefs."""
    asked: list = []                # not the one of the other tests

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        type(self).asked.append(body)
        text = WRITTEN.get(body["model"], "Nothing to say")
        raw = "".join(json.dumps(line) + "\n" for line in ({"message": {"content": text}}, {"message": {"content": ""}, "done": True, "prompt_eval_count": 1, "eval_count": 1})).encode()
        self.send_response(404 if body["model"] == "missing" else 200)
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)


def add(home: Path, tasks, project="web") -> None:
    """Each task is (id, kind, objective, meta) and maybe its answer."""
    with Store(home / "chorastra.db").tx() as c:
        for n, (tid, kind, objective, meta, *answer) in enumerate(tasks):
            c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,?,?,?,1,?)", (tid, kind, objective, meta.get("status", "completed"), 100 - n // 2, json.dumps({"project": project} | meta, ensure_ascii=False)))
            c.execute("INSERT INTO attempts(id,task_id,provider,status,output,simulated,ended_at) VALUES(?,?,'claude','succeeded',?,?,2)", (f"A{tid}", tid, *(answer or ["done"]), meta.get("simulated", 0)))


def written(home: Path, name="ficha.md", text=TEXT, project="web") -> Path:
    path = home / "proyectos" / project / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")
    return path


GOOD = {"verdict": "aceptada"}
SIMPLE = [("T-c", "ask", "¿Qué? Second", GOOD, "It is ñ" * 900), ("T-a", "agent", "Previous step summary: x\n\nTask:\nPlant a tree. Then another", {"applied": {"applied": ["a.py"]}}), ("T-d", "council", "dig", GOOD),
          ("T-p", "plan", "Do it all", {"ejecutado": True, "plan": {"pasos": [{"n": 1, "ejecutor": "mine", "tarea": "Say", "valido": True, "tipo": "texto"}]}}),
          ("T-x1", "ask", "no", {}), ("T-x2", "ask", "no", {**GOOD, "ficha": {}}), ("T-x3", "ask", "no", {**GOOD, "automatic_audit": True}), ("T-x4", "ask", "no", {**GOOD, "simulated": 1}), ("T-x5", "agent", "no", {"applied": {"applied": ["a"]}, "undone": {"undone": ["a"]}}),
          ("T-x6", "agent", "no", {"applied": {"applied": ["a"]}, "verdict": "rechazada"}), ("T-x7", "agent", "no", {"applied": {"applied": []}}), ("T-x8", "agent", "no", {"status": "failed", "applied": {"applied": ["a"]}}), ("T-x9", "ask", "no", {**GOOD, "project": "other"})]


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestBrief(Sending):
    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls.server.RequestHandlerClass = Scribes

    def home(self, *args, **config):
        port = self.server.server_address[1]
        models = [{"name": name, "model": model, "style": "ollama", "vision": False, "url": f"http://127.0.0.1:{port}"} for name, model in (("qwen-4b", "scribe"), ("short", "short"), ("most", "most"), ("long", "long"), ("mute", "mute"), ("missing", "missing"))]
        down = {"name": "down", "model": "m", "style": "ollama", "vision": False, "url": "http://127.0.0.1:9"}
        return super().home(*args, **{"local_models": [*models, down], **config})

    def trace(self, home, code, out, err):
        found = super().trace(home, code, out, err)
        for part in ("out", "err"):
            found[part] = re.sub(r"\b20[3-9]\d{5}-\d{6}-\d{6}|\b2026\d{4}-\d{6}-\d{6}", "<version>", found[part])
        files = [path for path in (home / "proyectos").rglob("*") if path.is_file()]
        found["brief"] = sorted((re.sub(r"\b20[2-9]\d{5}-\d{6}-\d{6}", "<version>", path.relative_to(home).as_posix()), path.read_bytes().decode()) for path in files)
        return found

    @staticmethod
    def brief(*words, **options):
        return {"command": ["brief"], "args": list(words), "owned": False, **options}

    def test_it_is_read_and_its_versions_too(self):
        brief, engine = self.brief, {"code": 2}

        def full(home):
            written(home)
            written(home, "ficha_propuesta.md", "## Goal\nA garden, año 1\n")
            for n in range(3):
                written(home, f"ficha_hist/20250101-00000{n}-000000.md", "old ñ\r\n" * n)
            written(home, "ficha_hist/notes.md", "other")
        looks = [{}, {"env": {"COLUMNS": "42", "FORCE_COLOR": "1"}}, {"config": {"language": "es"}}]
        self.compare([brief("web", *more, before=before, **look) for before in (None, full) for more in ((), ("history",)) for look in looks] + [brief("web", "view", "--json", before=before) for before in (None, full)]
                     + [brief("web", "historial", "--json", before=full), brief("año", "ver"), brief("web", "--version", "20250101-000001-000000", before=full), brief("web", "--json", "--version=20250101-000002-000000", before=full), brief("web", before=lambda home: written(home, text="nothing known\r\n")),
                        brief("web", "accept", before=full), brief("web", "aceptar", "--json", before=full), brief("web", "discard", before=full, config={"language": "es"}), brief("web", "descartar", "--json", before=full),
                        *(brief(*words, before=full, **engine) for words in (("web", "--version", "20250101-000009-000000"), ("web", "--version", "../ficha"), ("web", "history", "--version", "20250101-000001-000000"), ("a/b",), ("web", "other"))),
                        brief("web", "accept", **engine), brief("web", "discard", **engine)])

    def test_it_is_brought_up_to_date(self):
        def ready(*tasks, text=TEXT, lock=None):
            def before(home):
                add(home, tasks or SIMPLE)
                if text is not None:
                    written(home, text=text)
                if lock is not None:
                    path = written(home, "ficha.lock", "")
                    os.utime(path, (time.time() - lock,) * 2)
            return before
        many = [(f"T-{n}", "ask", f"Task {n}", GOOD) for n in range(13)]
        writers = [{}, {"ficha_resumidor": None}, {"ficha_resumidor": "short"}, {"ficha_resumidor": "most"}, {"session_summarizer": "long"}, {"ficha_resumidor": "mute", "language": "es"}, {"ficha_resumidor": "missing"}, {"ficha_resumidor": "claude"}, {"ficha_resumidor": "nobody", "session_summarizer": "short"}, {"ficha_resumidor": ""}]
        alone = {"config": {"ficha_resumidor": None}}
        self.compare([self.brief("web", "update", before=ready(), config=config) for config in writers] + [self.brief("web", "update", "--json", before=ready(), config=config) for config in writers[:7]]
                     + [self.brief("web", "actualizar", before=ready(text=None), **look) for look in (alone, {"config": {"ficha_resumidor": None, "language": "es"}, "env": {"COLUMNS": "40"}}, {})]
                     + [self.brief("web", "update", before=before, **alone) for before in (None, ready(*many), ready(("T-1", "ask", "Ask", GOOD), text=brief.render(brief.parse(TEXT))), ready(text=brief.render(brief.parse(TEXT + "- line\n" * 400))), ready(lock=10), ready(lock=700))])
        half = [body for body in Scribes.asked if body["model"] == "scribe"]
        self.assertGreater(len(support_expected.asked_the_same(self, half)), 1)

    def test_plans_tell_only_what_was_applied(self):
        """Many plans at random, told in turn by each program from the same data."""
        pick, home = random.Random(11), self.home(ficha_resumidor=None)
        projects = [f"p{n}" for n in range(240)]
        for n, project in enumerate(projects):
            add(home, some_plan(pick, n) if n % 2 else some_parts(pick, n), project)
        other = Path(tempfile.mkdtemp(dir=self.tmp))
        with closing(sqlite3.connect(home / "chorastra.db")) as one, closing(sqlite3.connect(other / "chorastra.db")) as two:
            one.backup(two)
        config = json.loads((home / "config.json").read_text(encoding="utf-8"))
        (other / "config.json").write_text(json.dumps(config), encoding="utf-8")
        store, env = Store(home / "chorastra.db"), self.environment(other, CHORASTRA_PYTHON="no-such-python")

        def update(project):
            done = subprocess.run([str(RUST), "brief", project, "update", "--json"], capture_output=True, env=env, timeout=60)
            return json.loads(done.stdout or b"null"), done.stderr
        with ThreadPoolExecutor(6) as pool:
            rust = list(pool.map(update, projects))
        kinds = set()
        for project, answer in zip(projects, rust):
            with self.subTest(project=project):
                def in_python():
                    return actualizar_pendientes(home, store, config, project), brief.leer(home, project)
                expected, text = support_expected.python_says(self, project, in_python)
                self.assertEqual(answer, (expected, b""))
                self.assertEqual(support_expected.steady(brief.leer(other, project)), text)
                kinds |= {expected["estado"], *(("partial",) if "parcialmente" in text else ("steps",) if "plan: Step" in text else ("whole",) if "plan: Whole" in text else ())}
        marks = support_expected.both(self, None, lambda is_rust: [
            tuple(row) for row in Store((home, other)[is_rust] / "chorastra.db").query("SELECT id, json_extract(meta,'$.ficha') AS told FROM tasks ORDER BY id")])
        self.assertEqual(*marks)
        self.assertEqual(kinds, {"aplicada", "sin_eventos", "partial", "steps", "whole"})


def some_plan(pick, n: int) -> list:
    """A plan with its agents, which may share a copy, may have been applied in part, undone, or be missing."""
    names, tasks, files = [f"T{n}-{m}" for m in range(4)], [], ["a", "b", "c", "año"]
    for name in names[:pick.randint(0, 4)]:
        applied = pick.sample(files, pick.randint(0, 4))
        meta = {"workcopy": {"work": pick.choice([f"/w{n}", f"/w{n}", f"/{name}", ""])}} if pick.random() < .8 else {}
        if pick.random() < .8:
            meta["applied"] = {"applied": applied}
            if pick.random() < .5:
                meta["applied"] |= pick.choice([{"partial": True}, {"conflicts": ["z"]}, {"partial": False, "conflicts": []}]) | {"full_applied": pick.sample(files, pick.randint(0, 4))}
        if pick.random() < .15:
            meta["undone"] = {"undone": pick.choice([["a"], []])}
        if pick.random() < .7:
            meta["local_agent_edits"] = {"written": pick.sample(files, pick.randint(0, 2)), "deleted": pick.sample(files, pick.randint(0, 1))}
        tasks.append((name, "agent", f"Agent {name}", meta))
    kinds = ["edit", "code", "editar", "text", "texto"] if pick.random() < .8 else ["text"]
    steps = [{"n": m, "ejecutor": "mine", "tarea": f"Step {m}. More", "valido": pick.random() < .9, "tipo": pick.choice(kinds)} for m in range(1, pick.randint(2, 5))]
    results = [{"step": pick.randint(1, 4), "status": pick.choice(["succeeded", "completed", "completed", "failed"]), "task_id": pick.choice([*names, None])} for _ in range(pick.randint(0, 5))]
    plan = {"ejecutado": pick.random() < .9, "plan": {"pasos": steps}, "step_results": results} | ({"agent_copy_task": pick.choice(names)} if pick.random() < .4 else {})
    return [*tasks, (f"P{n}", "plan", f"Whole {n}", plan)]


def some_parts(pick, n: int) -> list:
    """A plan whose steps changed a few files each, and only some of them are applied."""
    files, count = ["a", "b", "c", "año"], pick.randint(1, 3)
    complete = pick.sample(files, pick.randint(2, 4))
    tasks = []
    for m in range(count):
        edits = {"written": pick.sample(files, pick.randint(0, 1)), "deleted": pick.sample(files, pick.randint(0, 1))}
        applied = {"applied": pick.sample(files, 3), "partial": True, "full_applied": complete if pick.random() < .7 else pick.sample(files, 1)}
        tasks.append((f"T{n}-{m}", "agent", "x", {"workcopy": {"work": pick.choice(["/w", f"/{m}"])}, "applied": applied, "local_agent_edits": edits}))
    steps = [{"n": m, "ejecutor": "mine", "tarea": f"Step {m}. More", "valido": True, "tipo": "edit"} for m in range(count)]
    results = [{"step": m, "status": "succeeded", "task_id": f"T{n}-{m}"} for m in range(count)]
    return [*tasks, (f"P{n}", "plan", f"Whole {n}", {"ejecutado": True, "plan": {"pasos": steps}, "step_results": results})]


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestForgetting(unittest.TestCase):
    """Undoing what an agent of a plan changed: the brief stops telling it, and the plan can be told again."""
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(clean, self.tmp)

    def test_a_plan_is_told_again_after_undoing(self):
        text = ("## Hecho\n- agente: Árboles primero.\n- plan: Do.\n- plan: Other\n- plan: p\n- plan: q\n- plan: aplicado parcialmente: lf.txt, crlf.txt\n- plan: aplicado parcialmente: crlf.txt, data.bin, gone.txt, lf.txt, new/dir/n.txt\n- chat: p\n")
        steps = {"plan": {"pasos": [{"n": 1, "tarea": "Do. It", "valido": True, "tipo": "edit"}, {"n": 2, "tarea": "Other"}, {"n": 3, "tarea": ""}]}, "project": "web", "ficha": {"estado": "aplicada"}}
        ways = {"own": {"step_results": [{"step": 1, "task_id": "T-1", "status": "succeeded"}]}, "copy": {"agent_copy_task": "T-1"}, "shared": {"agent_copy_task": "T-3"}, "other": {"agent_copy_task": "T-2", "step_results": [{"step": 1, "task_id": "T-none"}]}, "elsewhere": {"agent_copy_task": "T-1", "project": "x"}}
        for name, way in ways.items():
            with self.subTest(way=name):
                def later(world):
                    meta = {"project": "web", "workcopy": {"work": str(world.work)}}
                    add(world.home, [("T-3", "agent", "x", meta), ("P-2", "plan", "q", steps | way)])
                left = support_expected.Sides(self, name)
                for own in left.of(False, True):
                    world = World(self.tmp / "w", after=FEW, meta={"project": "web"}, plan=steps | way, brief=text, later=later)
                    env = os.environ | {"CHORASTRA_HOME": str(world.home), "CHORASTRA_PYTHON": "no-such-python", "CHORASTRA_FICHA_AUTO": "0"}
                    self.assertEqual(subprocess.run([str(RUST), "apply", "T-1", "--yes"], env=env, capture_output=True, timeout=60).returncode, 0)
                    if own:
                        done = subprocess.run([str(RUST), "undo", "--yes"], env=env, capture_output=True, timeout=60)
                        self.assertEqual(done.returncode, 0, done.stderr)
                    else:
                        quitar_hecho_tarea(Store(world.home / "chorastra.db"), world.home, "T-1")
                    folder = world.home / "proyectos" / "web"
                    new = [path.read_text(encoding="utf-8") for path in sorted((folder / "ficha_hist").iterdir()) if not path.name.startswith("2025")]
                    left.append([(folder / "ficha.md").read_text(encoding="utf-8"), new, Store(world.home / "chorastra.db").query("SELECT id, json_extract(meta,'$.ficha') AS told FROM tasks ORDER BY id")])
                    clean(world.root)
                self.assertEqual(*left)
                told = {row["id"]: row["told"] for row in left[1][2]}
                self.assertEqual(told["P-1"] is None, name in ("own", "copy", "shared"))
                self.assertNotIn("agente", left[1][0])


if __name__ == "__main__":
    unittest.main()
