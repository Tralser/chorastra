"""What an agent changed must be shown, applied, undone and discarded the same by the Rust program: every case starts twice
from the same folder, once for each program, and at the end the answers, the files and the database are compared."""
from __future__ import annotations

import json
import os
import re
import shutil
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path

from chorastra import workcopy
from chorastra.store import Store
from tests.test_rust_parity import PYTHON, ROOT, RUST

LINES = "".join(f"line {n}\n" for n in range(40))
BEFORE = {
    "lf.txt": LINES.encode(), "crlf.txt": LINES.replace("\n", "\r\n").encode(), "mixed.txt": b"a\r\nb\nc\r\n\nd\n", "end.txt": b"one\ntwo", "empty.txt": b"",
    "two words.txt": b"x\n", "a\u00f1o \u661f.txt": "\u00f1\n".encode(), "latin.txt": b"caf\xe9\nb\n", "breaks.txt": "a\x0cb\u2028c\rd\ne\n\nf\n".encode(), "dash.txt": b"-- a\n++ b\n",
    "gone.txt": LINES.encode(), "gone away.bin": b"\0\1", "data.bin": b"\0a\r\n", "src/deep/a.py": b"def f():\n    return 1\n", "src/deep/b.py": b"x = 1\n", "same.txt": b"same\n", "x b/y b": b"1\n",
}
AFTER = {
    "lf.txt": LINES.replace("line 2\n", "LINE 2\n").replace("line 20\n", "line 20\nmore\nand more\n").replace("line 39\n", "").encode(),
    "crlf.txt": LINES.replace("line 5\n", "").replace("line 30\n", "LINE 30 \U0001f3b5 " + "long " * 60 + "\n").replace("\n", "\r\n").encode(),
    "mixed.txt": b"a\nB\nc\n\nd\n", "end.txt": b"one\ntwo\nthree", "empty.txt": b"full\n", "two words.txt": b"y\n", "a\u00f1o \u661f.txt": "\u00d1\n".encode(), "latin.txt": b"caf\xe9\nB\xff\n",
    "breaks.txt": "a\x0cb\u2028C\rd\ne\n\nF\n".encode(), "dash.txt": b"-- A\n++ b\n@@ -1 +1 @@\n\\ No\ndiff --git a/x b/x\n", "gone.txt": None, "gone away.bin": None, "data.bin": b"\0b\r\n",
    "src/deep/a.py": b"def f():\n\treturn 2\n", "src/deep/b.py": None, "x b/y b": b"2\n", "new/dir/n.txt": b"n\r\n", "new file.txt": b"n", "new.bin": b"\0\n", "none.txt": b"",
}
FEW = {name: AFTER[name] for name in ("lf.txt", "crlf.txt", "gone.txt", "new/dir/n.txt", "data.bin")}
BRIEF = "## Goal\nA garden\n\n## Hecho\n- agente: \u00c1rboles primero.\n- agente: other\n\n## Reglas\n- none\n"
GIT = {"GIT_AUTHOR_DATE": "2026-01-01T00:00:00Z", "GIT_COMMITTER_DATE": "2026-01-01T00:00:00Z"}


def write(folder: Path, files: dict[str, bytes | None]) -> None:
    for name, content in files.items():
        path = folder / name
        if content is None:
            path.unlink()
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)


class World:
    """A folder, the copy where an agent has worked, and the data of Chorastra."""
    def __init__(self, root: Path, *, before=BEFORE, after=AFTER, is_git=True, config=None, meta=None, rules=None, sub="", eol="false", brief=None, plan=None, later=None, status="completed"):
        self.root, self.home, self.repo = root, root / "home", root / "my repo"
        self.home.mkdir(parents=True)
        (self.home / "config.json").write_text(json.dumps(config or {"language": "en"}), encoding="utf-8")
        if rules:
            (self.home / "permisos.json").write_text(json.dumps(rules), encoding="utf-8")
        write(self.repo, before)
        if is_git:
            self.git("init", "-q")
            self.git("config", "core.autocrlf", eol)
            self.git("add", ".")
            self.git("commit", "-qm", "start")
        info = workcopy.prepare(self.repo / sub, self.home, "T-1")
        write(Path(info["work"]), after)
        self.work = Path(info["work"])
        store = Store(self.home / "chorastra.db")
        with store.tx() as c:
            tasks = [("T-1", "agent", "\u00c1rboles primero. Luego agua", {"workcopy": info, **(meta or {})}), ("T-2", "ask", "x", {}), *([("P-1", "plan", "p", plan)] if plan else [])]
            for tid, kind, objective, data in tasks:
                c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,?,?,1,1,?)", (tid, kind, objective, status, json.dumps(data)))
            c.execute("INSERT INTO attempts(id,task_id,provider,status) VALUES('A-1','T-1','claude','succeeded')")
        if brief:
            folder = self.home / "proyectos" / "web"
            (folder / "ficha_hist").mkdir(parents=True)
            (folder / "ficha.md").write_bytes(brief.encode())
            for n in range(32):
                (folder / "ficha_hist" / f"20250101-000000-{n:06}.md").write_text("old", encoding="utf-8")
        if later:
            later(self)

    def git(self, *args, cwd=None):
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.org", "-c", "commit.gpgsign=false", *args], cwd=cwd or self.repo, check=True, capture_output=True, env=os.environ | GIT)

    def left(self) -> dict:
        """Everything that was written, without what is never the same twice."""
        files = {str(path.relative_to(self.root)): path.read_bytes() if path.is_file() else None for path in self.root.rglob("*")
                 if ".git" not in path.parts and "chorastra.db" not in path.name}
        rules = files.pop(str(Path("home", "permisos.json")), b"{}")
        with closing(sqlite3.connect(self.home / "chorastra.db")) as db:
            rows = [db.execute("SELECT id, status, meta FROM tasks ORDER BY id").fetchall(), db.execute("SELECT task_id, attempt_id, type, data FROM events ORDER BY seq").fetchall()]
        trees = subprocess.run(["git", "worktree", "list"], cwd=self.repo, capture_output=True).stdout
        return {"files": sorted((steady(name), steady(content) or b"") for name, content in files.items()), "rows": steady(repr(rows)), "rules": json.loads(rules), "trees": steady(trees)}


def steady(text):
    """The same text with every moment, random name and base commit changed for a fixed one."""
    if isinstance(text, bytes):
        text = re.sub(rb"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d", b"NOW", text)
        return re.sub(rb'("(?:ts|applied_at|undone_at)": )[0-9.e+]+', rb"\1T", re.sub(rb"\d{8}T\d{6}-[0-9a-f]{6}|\b[0-9a-f]{40}\b", b"ID", text))
    if text is None:
        return None
    text = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d", "NOW", text)
    text = re.sub(r"(ficha_hist.)2026.*|(ficha_hist.)20[3-9].*", r"\1NEW", text)
    return re.sub(r'("(?:ts|applied_at|undone_at)": )[0-9.e+]+', r"\1T", re.sub(r"\d{8}T\d{6}-[0-9a-f]{6}|\b[0-9a-f]{40}\b", "ID", text))


def clean(folder: Path) -> None:
    def free(call, path, _):
        os.chmod(path, stat.S_IWRITE)
        call(path)
    for _ in range(20):
        try:
            return shutil.rmtree(folder, onexc=free)
        except OSError:                          # something still has a file open, or Windows has not finished deleting it
            time.sleep(0.1)
    shutil.rmtree(folder, onexc=free)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestReview(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(clean, self.tmp)

    def both(self, n: int, steps: list, options: dict) -> tuple:
        """Run the steps with each program. A step is a command, or something that the user does meanwhile."""
        env = {k: v for k, v in os.environ.items() if k not in ("NO_COLOR", "FORCE_COLOR", "COLUMNS", "COLORTERM", "WT_SESSION", "TERM", "TERM_PROGRAM")}
        out = []
        for program in (PYTHON, [str(RUST)]):
            world, said = World(self.tmp / f"w{n}", **options), []
            for step in steps:
                if callable(step):
                    step(world)
                    continue
                args, look = (step[:-1], step[-1]) if isinstance(step[-1], dict) else (step, {})
                engine = look.get("engine")
                more = {"CHORASTRA_HOME": str(world.home), "PYTHONPATH": str(ROOT), "CHORASTRA_FICHA_AUTO": "0", "CHORASTRA_PYTHON": sys.executable if engine or program is PYTHON else "no-such-python"}
                result = subprocess.run([*program, *args], capture_output=True, env=env | more | {k: v for k, v in look.items() if k != "engine"}, cwd=ROOT, timeout=60, stdin=subprocess.DEVNULL)
                said.append((args, result.returncode, steady(result.stdout), steady(result.stderr)))
            out.append((said, world.left()))
            clean(world.root)
        return tuple(out)

    def compare(self, *cases):
        with ThreadPoolExecutor(6) as pool:
            for (python, rust), (steps, options) in zip(pool.map(lambda item: self.both(item[0], *item[1]), enumerate(cases)), cases):
                with self.subTest(steps=[step for step in steps if not callable(step)], options=list(options)):
                    self.maxDiff = 3000
                    for one, other in zip(python[0], rust[0]):
                        self.assertEqual(one, other)
                    self.assertEqual(python[1], rust[1])

    def test_changes_are_shown_the_same(self):
        looks = ({}, {"COLUMNS": "40", "FORCE_COLOR": "1"}, {"COLUMNS": "77", "FORCE_COLOR": "1", "COLORTERM": "truecolor"}, {"COLUMNS": "200"})
        shown = [["changes", "T-1", look] for look in looks] + [["changes", "T-1", "--json"], ["apply", "T-1"], ["apply", "T-1", looks[1]], ["discard", "T-1"], ["discard", "T-1", looks[1]]]
        chosen = [["apply", "T-1", "--file", "src/deep/a.py", "--hunk", "lf.txt:1", "--hunk", "lf.txt:0", "--hunk", "src/deep/a.py:7"], ["apply", "T-1", "--file", "no.txt", "--file", "no.txt", {"COLUMNS": "50"}]]
        odd = self.tmp / "gitconfig"
        odd.write_text("[diff]\n\tsuppressBlankEmpty = true\n\tmnemonicPrefix = true\n\texternal = no-such-program\n[color]\n\tui = always\n", encoding="utf-8")
        ran = {"argv": ["python", "-m", "x"], "rc": 0, "duracion": 1.5}
        self.compare(
            (shown + chosen, {}),
            (shown, {"config": {"language": "es"}, "is_git": False, "meta": {"pruebas": {"copia": ran}}}),
            ([["changes", "T-1", "--json", {"GIT_CONFIG_GLOBAL": str(odd)}], ["apply", "T-1", "--yes", {"GIT_CONFIG_GLOBAL": str(odd)}]], {"eol": "true"}),
            (shown[:1] + shown[5:], {"after": {}, "meta": {"pruebas": {"copia": ran | {"rc": 3, "duracion": 2}}}}),
            (shown[:1], {"sub": "src"}),
        )

    def test_everything_is_applied_undone_and_discarded(self):
        whole = [["apply", "T-1", "--yes"], ["undo"], ["undo", "T-1", "--json"], ["undo", "--yes"], ["undo", "T-1", {"COLUMNS": "45", "FORCE_COLOR": "1"}], ["undo", {"engine": True}],
                 ["changes", "T-1"], ["discard", "T-1", "--yes"], ["changes", "T-1", {"engine": True}], ["approvals"], ["approvals", "--days", "0.5", {"COLUMNS": "60", "FORCE_COLOR": "1"}]]
        self.compare(
            (whole, {"brief": BRIEF, "meta": {"project": "web", "extra": 1.0}}),
            (whole, {"is_git": False, "config": {"language": "es"}}),
            (whole[:4], {"eol": "true", "sub": "src", "meta": {"proyecto": "web"}, "brief": BRIEF.replace("Hecho", "Done").replace("\n", "\r\n")}),
            ([["apply", "T-1", "--yes"], ["undo", "T-1", "--yes", "--json"]], {"after": FEW, "brief": BRIEF.replace("primero", "x"), "meta": {"project": "web"}}),
            ([["apply", "T-1", "--yes"], ["undo", {"engine": True}]], {"after": {}}),
            ([["discard", "T-1", "--yes"]], {"later": lambda world: [os.chmod(world.work / name, stat.S_IREAD) for name in ("lf.txt", "same.txt")]}),
        )

    def test_some_parts_can_be_applied(self):
        one = ["apply", "T-1", "--file", "src/deep/a.py", "--hunk", "crlf.txt:1", "--hunk", "lf.txt:2", "--hunk", "lf.txt:0", "--hunk", "gone.txt:0", "--hunk", "gone away.bin:0", "--hunk", "data.bin:0", "--hunk", "end.txt:9", "--hunk", "nothing:0", "--yes"]
        self.compare(
            ([one, ["undo"], ["apply", "T-1", "--yes"], ["undo", "--yes"]], {}),
            ([["apply", "T-1", "--yes", "--hunk", "lf.txt:0", "--hunk", "lf.txt:1", "--hunk", "lf.txt:2"], ["apply", "T-1", "--yes", "--hunk", "end.txt:0", "--hunk", "mixed.txt:0", "--hunk", "breaks.txt:0", "--hunk", "latin.txt:0"],
              ["apply", "T-1", "--yes", "--hunk", "new file.txt:0", "--file", "./src//deep/a.py"], ["undo", "--yes"]], {"config": {"language": "es"}}),
            ([["apply", "T-1", "--yes", "--file", "lf.txt", "--hunk", "./lf.txt:0"], ["undo", "T-1", "--yes"]], {}),
            ([["apply", "T-1", "--yes", "--hunk", "lf.txt:0", "--hunk", "./lf.txt:2"], ["undo", "T-1"]], {}),
        )

    def test_the_work_of_the_user_is_kept(self):
        def edit(world):
            write(world.repo, {"lf.txt": b"mine\n", "gone.txt": None, "new/dir/n.txt": b"mine\n", "crlf.txt": LINES.encode()})

        def after(world):
            write(world.repo, {"lf.txt": b"mine\n", "crlf.txt": None, "gone.txt": b"again\n", "new/dir/other.txt": b"mine\n"})
            (world.repo / "data.bin").unlink()
            (world.repo / "data.bin").mkdir()

        def lose(world):
            for blob in (world.home / "checkpoints").rglob("blobs/*"):
                blob.write_bytes(b"other")

        def locked(world):
            for name in ("lf.txt", "crlf.txt"):
                os.chmod(world.repo / name, stat.S_IREAD)

        few = {"after": FEW}
        self.compare(
            ([edit, ["apply", "T-1", "--yes"], ["undo"], ["undo", "--yes"]], few),
            ([["apply", "T-1", "--yes"], after, ["undo"], ["undo", "--json"], ["undo", "--yes"], ["undo", "--yes"]], few | {"config": {"language": "es"}}),
            ([["apply", "T-1", "--yes"], lose, ["undo"], ["undo", "--yes"]], few),
            ([locked, ["apply", "T-1", "--yes"], ["undo", "--yes"]], few),
            ([["apply", "T-1", "--yes"], locked, ["undo", "--yes"]], few),
        )

    def test_some_files_are_out_of_reach(self):
        rules = {"web": {"allow_paths": ["*.txt", "src/**"], "deny_paths": [".\\src/deep/B*"], "modo": "edicion"}}
        web = {"project": "web"}
        self.compare(
            ([["changes", "T-1"], ["apply", "T-1"], ["apply", "T-1", "--yes"], ["undo", "--yes"]], {"rules": rules, "meta": web}),
            ([["apply", "T-1", "--deny-path", "**/lf.txt", "--allow-path", "l?.txt", "--allow-path", "data.bin"], ["apply", "T-1", "--deny-path", "**", "--yes"]], {"rules": rules, "meta": web | {"scope": {"allow": [], "deny": ["*.bin"]}}, "after": FEW}),
            ([["changes", "T-1", {"COLUMNS": "50"}]], {"rules": rules, "meta": web | {"scope": {"allow": ["new*"], "deny": []}}, "config": {"language": "es"}}),
        )

    def test_the_engine_answers_what_is_not_certain(self):
        engine = {"engine": True}

        def link(world):
            sha = subprocess.run(["git", "hash-object", "-w", "--stdin"], cwd=world.work, input=b"x", capture_output=True, check=True).stdout.decode().strip()
            world.git("config", "core.symlinks", "false", cwd=world.work)
            (world.work / "link").write_bytes(b"x")
            world.git("update-index", "--add", "--cacheinfo", f"120000,{sha},link", cwd=world.work)

        def damage(world):
            for manifest in (world.home / "checkpoints").rglob("manifest.json"):
                manifest.write_text(manifest.read_text(encoding="utf-8").replace('"path": "', '"path": "../'), encoding="utf-8")

        wrong = [["changes", "T-2", engine], ["changes", "nothing", engine], ["changes", engine], ["apply", "T-1", "--file", "../x", "--yes", engine], ["apply", "T-1", "--file", ".git/config", "--yes", engine], ["apply", "T-1", "--file", "C:/x", "--yes", engine],
                 ["apply", "T-1", "--hunk", "lf.txt", engine], ["apply", "T-1", "--deny-path", "../x", engine], ["apply", "T-1", "--si", "--archivo", "lf.txt", engine], ["undo", "T-2", engine], ["discard", "T-2", "--yes", engine], ["apply", "T-1", "--help", engine]]
        owned = {"project": "web", "step_results": [{"step": 1, "task_id": "T-1", "status": "succeeded"}], "plan": {"pasos": [{"n": 1, "tarea": "Do", "valido": True, "tipo": "code"}]}}
        self.compare(
            (wrong, {"after": FEW}),
            ([link, ["changes", "T-1"], ["apply", "T-1", "--yes", engine]], {"after": {"lf.txt": b"1\n"}}),
            ([["apply", "T-1", "--yes"], damage, ["undo", engine], ["undo", "--yes", engine]], {"after": FEW}),
            ([["apply", "T-1", "--yes", engine], ["undo", "--yes", engine]], {"after": FEW, "meta": {"project": "web"}, "plan": owned, "brief": BRIEF}),
            ([["changes", "T-1", engine]], {"after": FEW, "rules": {"general": {"allow_paths": ["[a-z]*"]}}}),
        )

    def test_permissions_are_read_and_changed(self):
        own = {"web": {"modo": "edicion", "herramientas": ["Read", "Edit"], "umbral_tokens": None, "deny_paths": [".env"], "other": 1}, "general": {"memory_budget": 900}}
        looks = ({}, {"COLUMNS": "40", "FORCE_COLOR": "1"}, {"COLUMNS": "90", "FORCE_COLOR": "1", "COLORTERM": "truecolor"})
        asked = [["permissions", *args, look] for args in ([], ["web"], ["a\u00f1o"]) for look in looks]
        changed = [["permissions", "web", "--mode", "read"], ["permissions", "--tools", "Read,Grep", "--threshold", "12"], ["permissions", "new", "--mode", "ask", "--tools", "all", "--threshold", "none"], ["approvals"]]
        engine = {"engine": True}
        refused = [["permissions", *args, engine] for args in (["a/b"], ["--mode", "x"], ["--tools", "Bash"], ["--threshold", "-1"], ["--threshold", "x"], ["--tools", "Edit", "--mode", "plan"], ["--mode", "lectura"], ["x", "y"])]
        small = {"before": {"a": b"1\n"}, "after": {}}

        def empty(world):
            (world.home / "chorastra.db").unlink()

        self.compare(([empty, ["permissions", "--mode", "edit", engine]], small), (asked + changed + refused, small | {"rules": own}), (asked + changed, small | {"config": {"language": "es"}}))

    def test_the_brief_is_updated_in_the_background(self):
        """Only the engine can do it: here a stand-in tells what it was asked."""
        engine = self.tmp / "engine" / "chorastra"
        engine.mkdir(parents=True)
        (engine / "__main__.py").write_text("import json, os, sys, pathlib\npathlib.Path(os.environ['CHORASTRA_HOME'], 'asked.tmp').write_text(json.dumps(sys.argv[1:]))\n"
                                            "os.replace(pathlib.Path(os.environ['CHORASTRA_HOME'], 'asked.tmp'), pathlib.Path(os.environ['CHORASTRA_HOME'], 'asked'))\n", encoding="utf-8")
        for n, (options, expected) in enumerate((({"meta": {"project": "web"}}, ["brief", "web", "update"]), ({"meta": {"project": "web", "verdict": "rechazada"}}, None), ({"status": "failed", "meta": {"project": "web"}}, None), ({}, None))):
            world = World(self.tmp / f"b{n}", after=FEW, **options)
            env = {k: v for k, v in os.environ.items() if k != "CHORASTRA_FICHA_AUTO"} | {"CHORASTRA_HOME": str(world.home), "CHORASTRA_ENGINE": str(engine.parent), "CHORASTRA_PYTHON": sys.executable}
            result = subprocess.run([str(RUST), "apply", "T-1", "--yes"], capture_output=True, env=env, cwd=self.tmp, timeout=60)
            self.assertEqual(result.returncode, 0, result.stderr)
            until = time.monotonic() + (20 if expected else 1.5)
            while not (world.home / "asked").exists() and time.monotonic() < until:
                time.sleep(0.05)
            self.assertEqual(json.loads((world.home / "asked").read_text()) if (world.home / "asked").exists() else None, expected)


if __name__ == "__main__":
    unittest.main()
