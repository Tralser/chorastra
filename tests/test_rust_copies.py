"""Safety copies, exported chats and project bundles must have the same inside when the Rust program makes them, and each program
must be able to read what the other one wrote."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import hashlib
import io
import json
import os
import re
import shutil
import sqlite3
import sys
import tempfile
import time
import unittest
import zipfile
from contextlib import closing, suppress
from pathlib import Path

from chorastra import backup
from chorastra.store import Store
from tests.blackbox._harness import http_request
from tests.test_rust_parity import PYTHON, RUST
from tests.test_rust_server import NO_ENGINE, RustServerCase
from tests.test_rust_upkeep import SameSteps, tables

KEY = "ghp_" + "a1B2" * 10
IMAGE = b"\x89PNG not really"
PRINT = hashlib.sha256(IMAGE).hexdigest()[:16]
NOTE = "nota de año\n".encode()
NOTE_PRINT = hashlib.sha256(NOTE).hexdigest()[:16]
OLD = "chorastra-20260101-101500.zip"
DAY = 86400


def secret_texts(home: Path) -> list[str]:
    """Texts with what must not leave the computer, and others that only look like it."""
    me, data = str(Path.home()), str(home).replace("-first", "")          # the steps run in a copy of the folder that is filled
    return [f"see {data}\\x and {data.upper()}/y, {data.replace(os.sep, '/')}", f"in {me} or {me.lower()}\\Desktop; {me.replace(os.sep, '/')}/a", f"/{me[0].lower()}{me[2:].replace(os.sep, '/')}/b",
            f"token {KEY} and api_key = 'hunter2hunter2', password:short, PASSWORD=“año año año”", f"Bearer {KEY[4:]}xyz== eyJ{KEY[4:]}.{KEY[4:]}.{KEY[4:]} xoxb" + f"-1234567890ab hf_{KEY[4:]} _hf_{KEY[4:]} npm_{KEY[4:]}",
            r"D:\Users\ana b, D:/Users/ana/x /home/ana. /home/ana! /Users/a-b) /Users/x", "-----BEGIN RSA " + "PRIVATE KEY and AKIA" + "0123456789ABCDEF sk-" + KEY[4:] + " AIza" + KEY[4:], "nada\r\nque ver 🎵\x1f"]


def fill_project(home: Path) -> None:
    """A project with something of everything, and secrets in all of it."""
    texts = secret_texts(home)
    place = home / "proyectos" / "web"
    known = place / "conocimiento"
    known.mkdir(parents=True)
    (place / "ficha.md").write_text("## Objetivo\n" + texts[0] + "\n\n## Hecho\n- " + texts[3] + "\n", encoding="utf-8")
    (place / "instrucciones.md").write_text("Año\n" + texts[1], encoding="utf-8")
    for name, content in (("a.md", texts[0].encode()), ("b.MD", b"one\r\ntwo\n"), ("empty.md", b""), ("nul.txt", b"a\0b"), ("latin.txt", b"a\xf1o"), ("pass.py", f"password = '{KEY}'".encode()), ("my-token.md", b"x"),
                          (".hidden.md", b"x"), ("c.exe", b"x"), ("big.txt", b"x" * (512 * 1024 + 1)), ("año.csv", b"1,2")):
        (known / name).write_bytes(content)
    with closing(sqlite3.connect(home / "chorastra.db")) as c, c:
        ids = [row[0] for row in c.execute("SELECT id FROM tasks WHERE json_extract(meta,'$.project')='web' ORDER BY id")]
        for n, tid in enumerate(ids[:12]):
            c.execute("UPDATE tasks SET objective=? WHERE id=?", (texts[n % len(texts)], tid))
            c.execute("UPDATE attempts SET output=output||? WHERE task_id=?", ("\n" + texts[(n + 3) % len(texts)], tid))
        verdicts = {"A-two-0": {"value": "aceptada", "by": "humano", "note": texts[3]}, "A-two-1": "loose"}
        c.execute("UPDATE tasks SET meta=json_set(meta,'$.session','two','$.attempt_verdicts',json(?),'$.effort','high','$.automatic_audit',json('true'),'$.data','public','$.other',1,'$.verdict',null) WHERE id='T-two'", (json.dumps(verdicts),))
        c.execute("INSERT INTO attempts(id,task_id,provider,status,output,superseded_by,started_at,ended_at) VALUES('A-old','T-two','claude','succeeded','an answer asked again','A-two-0',1,1)")
        c.execute("UPDATE tasks SET status='' WHERE id=(SELECT id FROM tasks WHERE json_extract(meta,'$.project')='web' AND json_extract(meta,'$.session')='one' AND id NOT IN (SELECT task_id FROM attempts WHERE status='succeeded') LIMIT 1)")
        c.execute("UPDATE session_meta SET title=? WHERE project='web' AND session='one'", (f"Árbol {texts[5]}"[:80],))
        c.execute("UPDATE session_meta SET pinned=1 WHERE project='web'")
        for n, (kind, text) in enumerate((("rule", texts[3]), ("next", "plain"), ("rule", "x"), ("next", texts[5]))):
            c.execute("INSERT INTO notes(kind,text,created_at,project) VALUES(?,?,?,'web')", (kind, text, 1000.5 + n))
        c.execute("INSERT INTO project_templates VALUES('web','plan','Plan','{{what}} ' || ?)", (texts[0],))


def fill_files(home: Path) -> None:
    fill_project(home)
    (home / "orquestacion.json").write_text('{"año": 1}', encoding="utf-8")
    (home / "adjuntos" / NOTE_PRINT).mkdir(parents=True)
    (home / "adjuntos" / NOTE_PRINT / "list of año.txt").write_bytes(NOTE)
    (home / "adjuntos" / f"{PRINT}.png").write_bytes(IMAGE)
    (home / "adjuntos" / f"{'0' * 16}.png").write_bytes(b"its name tells another content")
    (home / "adjuntos" / "loose.txt").write_bytes(b"x")


def with_copy(change=lambda home: None, name: str = OLD):
    """Data with a copy made before some changes."""
    def prepare(home: Path) -> None:
        fill_files(home)
        made = backup.make(home)
        (backup.folder(home) / made["name"]).rename(backup.folder(home) / name)
        with closing(sqlite3.connect(home / "chorastra.db")) as c, c:
            c.execute("UPDATE tasks SET objective='changed'")
            c.execute("DELETE FROM notes")
        (home / "proyectos" / "web" / "ficha.md").write_text("changed", encoding="utf-8")
        (home / "proyectos" / "web" / "new.md").write_text("only now", encoding="utf-8")
        (home / "adjuntos" / f"{PRINT}.png").unlink()
        (home / "adjuntos" / NOTE_PRINT / "list of año.txt").write_bytes(b"damaged")
        change(home)
    return prepare


def add_to_copy(name: str, content: bytes):
    def change(home: Path) -> None:
        with zipfile.ZipFile(backup.folder(home) / OLD, "a") as z:
            z.writestr(name, content)
    return change


def in_copy(sql: str):
    """Change the database inside the copy."""
    def change(home: Path) -> None:
        path = backup.folder(home) / OLD
        with zipfile.ZipFile(path) as z:
            files = {info.filename: z.read(info) for info in z.infolist()}
        inside = home / "inside.db"
        inside.write_bytes(files["chorastra.db"])
        with closing(sqlite3.connect(inside)) as c:
            c.executescript(sql)
        files["chorastra.db"] = inside.read_bytes()
        inside.unlink()
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
            for name, content in files.items():
                z.writestr(name, content)
    return change


def in_sql(sql: str):
    def change(home: Path) -> None:
        with closing(sqlite3.connect(home / "chorastra.db")) as c, c:
            c.execute(sql)
    return change


def bundle(**files) -> bytes:
    """A bundle written by hand."""
    out = io.BytesIO()
    entries = {"manifest.json": {"format": "chorastra-project-bundle", "schema_version": 1, "project": "web"}} | files
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        for name, content in entries.items():
            if content is not None:
                z.writestr(name, content if isinstance(content, (bytes, str)) else json.dumps(content))
    return out.getvalue()


def settled(value):
    """Without what changes every time: sizes, moments and new identifiers."""
    ids: dict[str, str] = {}

    def text(found: str) -> str:
        found = re.sub(r"\b[TA]-\d{8}-\d{6}-[0-9a-f]{6}", lambda m: ids.setdefault(m[0], f"<{len(ids)}>"), found)
        found = re.sub(r"chorastra-(?!20260101-)\d{8}-\d{6}", "chorastra-<moment>", found)
        found = re.sub(r'"exported_at": [\d.]+', '"exported_at": <moment>', found)
        found = re.sub(r'"made_at": [\d.]+, "bytes": \d+|"made_at": [\d.]+,\s+"bytes": \d+', "<made>", found)
        found = re.sub(r"\b\d{8}-\d{6}-\d{6}\.md", "<version>.md", found)
        return re.sub(r"\b\d+(\.\d)? (KB|MB)\b|\(\d+ B\)(?=\.)", "<size>", found)

    def every(value):
        if isinstance(value, (bytes, str)):
            return text(value.decode("utf-8", "backslashreplace") if isinstance(value, bytes) else value)
        if isinstance(value, dict):
            return {name: every(item) for name, item in value.items()}
        return [every(item) for item in value] if isinstance(value, (list, tuple)) else value
    return every(value)


def inside(content: bytes):
    """What a ZIP has, with the rows of its database."""
    out = {}
    with zipfile.ZipFile(io.BytesIO(content)) as z:
        assert z.testzip() is None
        for info in z.infolist():
            raw = z.read(info)
            if info.filename == "chorastra.db":
                with tempfile.TemporaryDirectory() as folder:
                    path = Path(folder) / "x.db"
                    path.write_bytes(raw)
                    with closing(sqlite3.connect(path)) as c:
                        raw = repr((c.execute("PRAGMA journal_mode").fetchone(), c.execute("PRAGMA user_version").fetchone(), {name: len(rows) if name == "events" else rows for name, rows in tables(c).items()})).encode()
            elif info.filename == "adjuntos.json":
                with suppress(ValueError):
                    raw = json.dumps(sorted(json.loads(raw))).encode()
            out[info.filename] = raw
    return [sorted(out.items()), "sorted" if list(out) == sorted(out) else "as written"]


class Zipped(SameSteps):
    def content(self, path: Path):
        try:
            return repr(inside(path.read_bytes())) if path.suffix == ".zip" else path.read_bytes()
        except zipfile.BadZipFile:
            root = self.tmp / self._testMethodName
            number, *rest = path.relative_to(root).parts
            before = root.joinpath(f"{number}-first", *rest)
            return b"damaged as it was" if before.is_file() and before.read_bytes() == path.read_bytes() else path.read_bytes()

    def left(self, root, home, said):
        return settled(super().left(root, home, said))


class TestCopies(Zipped):
    def test_copies_are_made_and_listed(self):
        def old(home):
            """Copies of many days. The ones that go away were the last with an attachment."""
            with_copy(name="chorastra-20250101-000000.zip")(home)
            (home / "adjuntos" / f"{PRINT}.png").write_bytes(IMAGE)
            folder = backup.folder(home)
            with zipfile.ZipFile(folder / "chorastra-20250101-000000.zip") as z:
                database = z.read("chorastra.db")
            now = time.time()
            for days in (0.2, 0.4, 1, 1.1, 2, 3, 4, 5, 6, 7, 8, 9, 12, 20, 21, 30, 40):
                with zipfile.ZipFile(folder / f"chorastra-{time.strftime('%Y%m%d-120000', time.localtime(now - days * DAY))}{'-before-restore' if days == 3 else ''}.zip", "w") as z:
                    z.writestr("chorastra.db", database)
            (folder / "chorastra-1.zip").write_bytes(b"x")
            (backup.saved(home) / "old.png").write_bytes(b"x")
        narrow = {"COLUMNS": "50", "FORCE_COLOR": "1"}
        self.compare(
            {"steps": [["backup"], ["backup", "--json"], ["backup", "now"], ["backup", "list", narrow], ["backup", "now", "--json"]], "prepare": fill_files},
            {"steps": [["backup", "now"]], "config": {"language": "es"}}, {"steps": [["backup", "--json"], ["backup", "now"], ["backup", "list"]], "config": {"language": "es"}, "prepare": old},
            {"steps": [["backup", "now"], ["backup"]], "prepare": with_copy(lambda home: (backup.folder(home) / OLD).write_bytes(b"not a zip"))})

    def test_a_copy_is_brought_back(self):
        back = ["backup", "restore", OLD, "--yes"]
        self.compare(
            {"steps": [["backup", "restore", OLD], back, ["backup"], ["list"]], "prepare": with_copy()}, {"steps": [["backup", "--yes", "restore", OLD, {"COLUMNS": "50", "FORCE_COLOR": "1"}]], "prepare": with_copy(), "config": {"language": "es"}},
            {"steps": [back], "prepare": with_copy(add_to_copy("../outside.txt", b"x"))}, {"steps": [back], "prepare": with_copy(add_to_copy("config.json", b"{}"))},
            {"steps": [back], "prepare": with_copy(add_to_copy("proyectos/other/x.md", b"new"))}, {"steps": [["backup", "restore", "missing"]]})

    def test_a_copy_that_cannot_be_brought_back_is_for_the_engine(self):
        back = [["backup", "restore", OLD, "--yes"]]
        damaged = lambda home: (backup.folder(home) / OLD).write_bytes((backup.folder(home) / OLD).read_bytes()[:-500])
        self.compare(
            {"steps": [["backup", "restore"], ["backup", "restore", "chorastra-20260101-101501.zip", "--yes"], ["backup", "restore", "../../config.json", "--yes"], ["backup", "other"]]},
            *({"steps": back, "prepare": with_copy(change)} for change in (
                damaged, in_sql("INSERT INTO attempts(id,task_id,provider,status) VALUES('A-now','T-done','claude','queued')"), in_copy("PRAGMA user_version=0"), in_copy("ALTER TABLE attempts DROP COLUMN superseded_by"),
                in_copy("DROP TABLE attempts"), add_to_copy("adjuntos.json", b"not json"))))

    @support_expected.only_with_python
    def test_each_program_reads_the_copies_of_the_other(self):
        for n, (writer, reader) in enumerate((([str(RUST)], PYTHON), (PYTHON, [str(RUST)]))):
            with self.subTest(writer=writer):
                home = self.start(self.tmp / f"crossed{n}", {"prepare": fill_files})
                before = self.contents(home)
                run = lambda program, *args: self.run_one(program, home, args)
                run(writer, "backup", "now")
                name = backup.listing(home)[0]["name"]
                with Store(home / "chorastra.db").tx() as c:
                    c.execute("DELETE FROM attempts")
                shutil.rmtree(home / "adjuntos")
                shutil.rmtree(home / "proyectos")
                run(reader, "backup", "restore", name, "--yes")
                self.assertEqual(self.contents(home), before)

    def run_one(self, program, home, args):
        import subprocess
        env = os.environ | {"CHORASTRA_HOME": str(home), "PYTHONPATH": str(Path(__file__).parent.parent), "CHORASTRA_PYTHON": "no-such-python"}
        done = subprocess.run([*program, *args], capture_output=True, env=env, timeout=60, stdin=subprocess.DEVNULL)
        self.assertEqual(done.returncode, 0, done.stderr)

    @staticmethod
    def contents(home):
        with closing(sqlite3.connect(home / "chorastra.db")) as c:
            found = tables(c)
        named = lambda path: path.relative_to(home).as_posix()
        attached = {f"adjuntos/{PRINT}.png", f"adjuntos/{NOTE_PRINT}/list of año.txt"}
        return found, {named(path): path.read_bytes() for part in ("proyectos", "adjuntos") for path in (home / part).rglob("*") if path.is_file() and (part == "proyectos" or named(path) in attached)}


class TestExports(Zipped):
    def test_a_chat_can_be_read_elsewhere(self):
        export = lambda chat, *more: ["chat", "web", chat, *more]
        steps = [export("one", "--export", "@/one.md"), export("two", "--exportar=two.md", "--title", f"Nuevo {KEY}"), export("nobody", "--export", "@/none.md", "--pin", {"COLUMNS": "60", "FORCE_COLOR": "1"}),
                 ["chat", "odd", "año", "--export", "x.md"]]
        refused = [export("one", "--export", "@/one.md"), export("one", "--title", "No", "--export", "@/no/such/folder.md"), export("one", "--title", "No", "--export", "@/other.md", "--branch", "T-none")]
        self.compare({"steps": [*steps, *refused], "prepare": fill_project}, {"steps": steps, "prepare": fill_project, "config": {"language": "es"}},
                     {"steps": [export("two", "--export", "@/two.md", "--branch", "T-two", "--include")], "prepare": fill_project})

    def test_a_project_is_taken_to_another_place(self):
        project = lambda name, *more: ["project", name, *more]
        steps = [project("web", "--export-bundle", "@/web.zip"), project("web", "--export-bundle", "@/web.zip", "--yes"), project("web", "--exportar-paquete=./b.zip", "--si", {"COLUMNS": "46", "FORCE_COLOR": "1"}),
                 project("star", "--export-bundle", "@/star.zip"), project("other", "--import-bundle", "@/web.zip"), project("other", "--importar-paquete", "@/web.zip"), project("web", "--import-bundle", "@/web.zip")]
        refused = [project("web", "--export-bundle", "@/web.zip", "--yes"), project("star", "--export-bundle", "@/star.zip", "--yes"), project("web", "--import-bundle", "@/none.zip"), project("web", "--import-bundle", "@/data/config.json")]
        chosen = "INSERT INTO project_model_preferences VALUES('web','chat','{\"providers\": [\"mine\"], \"model\": \"\"}')"
        self.compare({"steps": [*steps, *refused], "prepare": fill_project}, {"steps": steps[:5], "prepare": fill_project, "config": {"language": "es"}},
                     {"steps": [*steps[:2], [*steps[4]]], "prepare": lambda home: (fill_project(home), in_sql(chosen)(home))})

    def test_what_somebody_else_wrote_is_checked(self):
        chat = lambda *turns, **more: [{"session": "s", "turns": list(turns)} | more]
        turn = lambda **more: {"objective": "hi", "created_at": 1000.04, "attempts": []} | more
        attempt = lambda **more: {"provider": "claude", "output": f"x {KEY}"} | more
        fine = [
            {"chats.json": chat(turn(), turn(created_at=1000.0), turn(objective=5), turn(objective="é", created_at=7, updated_at=0, status="odd", kind="agent", meta={"data": "work", "effort": "odd", "verdict": "accepted", "verdict_by": "human", "automatic_audit": 1, "x": 2}), title=" Un \ttítulo ", pinned=1, state="odd")},
            {"chats.json": [5, {}, {"session": "/bad"}, *chat(turn(attempts=[5, {}, attempt(model=f" {KEY} ", simulated="yes", status="odd", duration_s=2, started_at=5, usage={"output": 3, "reasoning": True, "input_total": 1.5, "x": 1}, verdict={"value": "aceptada", "by": "x", "note": " n ", "ts": 5}),
                                                                       attempt(provider="p" * 30, model="  ", status="timeout", verdict={"value": 1}, usage=[], output=None)], meta={"data": "public", "automatic_audit": True}, kind="council", status="partial"), pinned=True, state="archivado")]},
            {"notes.json": [5, {"kind": "rule", "text": " a "}, {"kind": "rule", "text": "a"}, {"kind": "odd", "text": "a"}, {"kind": "rule", "text": " "}, {"kind": "next", "text": f"key {KEY}"}]},
            {"brief.md": "lost\n## Goal\r\nx\n", "instructions.md": "a\r\nb", "knowledge/a.md": "a\r\nb", "knowledge/b/c.md": "x", "knowledge/secret.md": "x", "knowledge/c.md": f"password = '{KEY}'", "knowledge/d.md": b"\xff", "knowledge/e.md": "", "knowledge/f.exe": "x", "other.txt": "x"},
            {"brief.md": "x" * 5000, "templates.json": [{"name": " Uno ", "body": f"b {KEY}"}, {"name": "uno", "body": "other"}, {"name": "Año", "body": "x"}]}, {"brief.md": " "}, {}]
        wrong = [
            {"manifest.json": None}, {"manifest.json": {"format": "other", "schema_version": 1}}, {"manifest.json": {"format": "chorastra-project-bundle", "schema_version": 2}}, {"notes.json": {}}, {"chats.json": {}},
            {"chats.json": chat(turn(), title="x" * 90)}, {"../a.md": "x"}, {"a:b": "x"}, {"instructions.md": "/home/a " * 2600}, {"templates.json": [{"name": "", "body": "x"}]}, {"templates.json": [5]}, {"instructions.md": b"\xff"}, {"big.txt": b"0" * (10 * 1024 * 1024 + 1)},
            {f"f{n}": "x" for n in range(201)}, {"model_preferences.json": {"chat": {"providers": ["mine"]}, "odd": 1}}]
        put = lambda files: {"files": {"b.zip": bundle(**files)}}
        step = ["project", "new", "--import-bundle", "@/b.zip"]
        self.compare(*({"steps": [step, step], **put(files)} for files in fine), *({"steps": [[*step]], **put(files)} for files in wrong))


class TestWindow(RustServerCase):
    def test_the_window_asks_for_the_same(self):
        zipped = bundle(**{"notes.json": [{"kind": "rule", "text": "a"}], "chats.json": [{"session": "s", "turns": [{"objective": "hi", "created_at": 5}]}]})
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
            keep, last = SameSteps("compare"), time.strftime("chorastra-%Y%m%d-%H%M%S.zip", time.localtime(time.time() - 60))      # recent: the app makes no other by itself
            homes = [keep.start(Path(folder).resolve() / str(n), {"config": {"quota_auto_s": 0}, "prepare": with_copy(name=last)}) for n in range(2)]
            servers = [self.start(home, rust=n > 0, engine=NO_ENGINE if n else sys.executable) if n or support_expected.ANSWERS else None for n, home in enumerate(homes)]
            asks = [("/api/export?project=web&session=one", None), ("/api/export?project=od%20d&session=nobody", None), ("/api/project-bundle/preview?project=web", None), ("/api/project-bundle/preview?project=web&exclude=chats,%20templates,odd,knowledge", None),
                    ("/api/project-bundle?project=web&confirm=1", None), ("/api/project-bundle?project=web&confirm=1&exclude=chats,templates,preferences", None), ("/api/backup", None), ("/api/project-bundle/import?project=new", zipped), ("/api/project-bundle/import", zipped),
                    ("/api/backup", {"action": "now"}), ("/api/backup", {"action": "restore", "name": last, "confirm": True}), ("/api/backup", None), ("/api/sessions", None)]
            refused = [("/api/project-bundle?project=web", None), ("/api/project-bundle?project=none&confirm=1", None), ("/api/export?project=/&session=x", None), ("/api/backup", {"action": "restore", "name": last}), ("/api/backup", {"action": "restore", "name": "x", "confirm": True}), ("/api/backup", {"action": "x"}),
                       ("/api/project-bundle/import?project=new", b"not a zip")]

            def answer(n, path, body):
                status, content, headers = http_request(servers[n][1], path, token=servers[n][2], body=body, timeout=60)
                same = {name: headers.get(name) for name in ("content-type", "content-disposition", "cache-control")}
                if (path, body) == ("/api/backup", None):       # two copies can be of the same second
                    content = json.dumps(sorted(json.loads(content), key=lambda copy: copy["before_restore"])).encode()
                return without(n, [status, same, repr(inside(content)) if content[:2] == b"PK" else content.decode()])

            def without(n, value):
                """The data was filled at another moment for each server, and in another folder."""
                text = re.sub(r"\b1[78]\d{8}(\.\d+)?\b", "<at>", repr(settled(value)))
                text = re.sub(re.escape(str(homes[n].parent)).replace(r"\\", r"(\\+|/)"), "<root>", text, flags=re.IGNORECASE)
                return text
            for path, body in asks + refused:
                with self.subTest(path=path, body=body):
                    said = support_expected.both(self, None, lambda is_rust: answer(int(is_rust), path, body))
                    self.assertEqual(said[1], said[0])
                    self.assertEqual(said[0].startswith("[200,"), (path, body) in asks, said[0])
            left = support_expected.Sides(self)
            for n in left.of(0, 1):
                with closing(sqlite3.connect(homes[n] / "chorastra.db")) as c:
                    left.append(without(n, [tables(c)[name] for name in ("tasks", "attempts", "notes", "session_meta")]))
            self.assertEqual(left[1], left[0])


if __name__ == "__main__":
    unittest.main()
