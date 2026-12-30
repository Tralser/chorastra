"""Example data for the tests: what a data folder of Chorastra would have after some use."""
from __future__ import annotations

import functools
import hashlib
import json
import os
import re
import shutil
import sqlite3
import string
import subprocess
import tempfile
import threading
import time
import uuid
from contextlib import closing, contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RUST = Path(os.environ.get("CHORASTRA_RUST") or ROOT / "rust" / "target" / "release" / ("chorastra.exe" if os.name == "nt" else "chorastra"))
_making = threading.Lock()


# --- Texts ---

@functools.cache
def catalog(language: str) -> dict:
    return json.loads((ROOT / "rust" / "assets" / f"messages_{language}.json").read_text(encoding="utf-8"))


def message(key: str, config: dict, **values) -> str:
    """What the program says in the language of a configuration."""
    found = catalog(config["language"])[key]
    return string.Formatter().vformat(found, (), values) if values else found


# --- The database ---

def ask_program(home: Path, *args: str) -> None:
    """Ask the program for something that has to go well."""
    env = os.environ | {"CHORASTRA_HOME": str(home), "CHORASTRA_PYTHON": "no-such-python"}
    subprocess.run([str(RUST), *args], env=env, check=True, capture_output=True, stdin=subprocess.DEVNULL, timeout=60)


@functools.cache
def _empty_database() -> bytes:
    home = Path(tempfile.gettempdir()) / f"empty-{os.getpid()}"          # the names that `tempfile` gives are part of some answers
    home.mkdir()
    try:
        (home / "config.json").write_text('{"language": "en"}', encoding="utf-8")
        ask_program(home, "sessions")
        return (home / "chorastra.db").read_bytes()
    finally:
        shutil.rmtree(home)


class Store:
    """The database of a data folder. A new one is as the program makes it."""
    def __init__(self, path: Path):
        self.path = path
        with _making:
            if not path.exists():
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(_empty_database())

    @contextmanager
    def tx(self):
        """All the changes, or none."""
        with closing(sqlite3.connect(self.path, timeout=30)) as c, c:
            c.row_factory = sqlite3.Row
            c.execute("BEGIN IMMEDIATE")
            yield c

    def query(self, sql: str, args=()) -> list[dict]:
        with closing(sqlite3.connect(self.path, timeout=30)) as c:
            c.row_factory = sqlite3.Row
            return [dict(row) for row in c.execute(sql, args)]

    def task(self, task: str) -> tuple[dict | None, list[dict]]:
        found = self.query("SELECT * FROM tasks WHERE id=?", (task,))
        return found[0] if found else None, self.query("SELECT * FROM attempts WHERE task_id=? ORDER BY rowid", (task,))

    def create_task(self, kind: str, objective: str, attempts: list[dict], meta: dict | None = None, parent_id: str | None = None) -> tuple[str, list[str]]:
        task, now, made = _new_id("T"), time.time(), []
        with self.tx() as c:
            c.execute("INSERT INTO tasks(id,kind,objective,status,parent_id,created_at,updated_at,meta) VALUES(?,?,?,'queued',?,?,?,?)",
                      (task, kind, objective, parent_id, now, now, json.dumps(meta or {}, ensure_ascii=False)))
            _event(c, "task.created", task, kind=kind)
            for given in attempts:
                made.append(_new_id("A"))
                c.execute("INSERT INTO attempts(id,task_id,provider,model,simulated,status,prompt_sha,prompt_chars) VALUES(?,?,?,?,?,'queued',?,?)",
                          (made[-1], task, given["provider"], given.get("model"), bool(given.get("simulated")), given.get("prompt_sha"), given.get("prompt_chars")))
                _event(c, "attempt.queued", task, made[-1], provider=given["provider"])
        return task, made

    def claim(self, attempt: str) -> None:
        """The attempt starts, in this process."""
        with self.tx() as c:
            c.execute("UPDATE attempts SET status='starting', owner_pid=?, started_at=? WHERE id=?", (os.getpid(), time.time(), attempt))
            task, = c.execute("SELECT task_id FROM attempts WHERE id=?", (attempt,)).fetchone()
            _event(c, "attempt.starting", task, attempt, owner_pid=os.getpid())

    def attempt_finish(self, attempt: str, status: str, *, output=None, error_class=None, error=None, exit_code=None, usage=None, native_id=None) -> None:
        now = time.time()
        with self.tx() as c:
            task, started = c.execute("SELECT task_id, started_at FROM attempts WHERE id=?", (attempt,)).fetchone()
            c.execute("UPDATE attempts SET status=?, ended_at=?, duration_s=?, output=?, error_class=?, error=?, exit_code=?, usage=?, native_id=COALESCE(?, native_id) WHERE id=?",
                      (status, now, round(now - started, 3) if started else None, output, error_class, error, exit_code, json.dumps(usage or {}, ensure_ascii=False), native_id, attempt))
            _event(c, f"attempt.{status}", task, attempt, error_class=error_class)
            every = {row[0] for row in c.execute("SELECT status FROM attempts WHERE task_id=? AND superseded_by IS NULL", (task,))}
            if every & {"queued", "starting", "running"}:
                return
            whole = ("completed" if every == {"succeeded"} else "partial" if "succeeded" in every else "cancelled" if every == {"cancelled"}
                     else "waiting_quota" if "rate_limited" in every else "failed")
            c.execute("UPDATE tasks SET status=?, updated_at=? WHERE id=?", (whole, now, task))
            _event(c, f"task.{whole}", task)

    def close_lost(self) -> None:
        """End what nobody is doing, as the app does when it starts. Done before, the data does not change between two questions."""
        for row in self.query("SELECT id FROM attempts a WHERE status IN ('starting','running') OR status='queued' AND (SELECT max(ts) FROM events WHERE task_id=a.task_id) < ? "
                              "AND NOT EXISTS (SELECT 1 FROM attempts WHERE task_id=a.task_id AND status IN ('starting','running'))", (time.time() - 1800,)):
            self.attempt_finish(row["id"], "interrupted", error_class="interrupted", error=catalog("en")["err_process_lost"])

    def observe_quota(self, provider: str, state: str, source: str, *, window=None, unit=None, remaining=None, resets_at=None) -> None:
        with self.tx() as c:
            c.execute("INSERT INTO quota_obs(provider,window,unit,remaining,resets_at,state,source,observed_at) VALUES(?,?,?,?,?,?,?,?)",
                      (provider, window, unit, remaining, resets_at, state, source, time.time()))

    def add_note(self, kind: str, note: str, ref: str | None = None, project: str = "chorastra") -> None:
        with self.tx() as c:
            c.execute("INSERT INTO notes(kind,text,ref,created_at,project,state) VALUES(?,?,?,?,?,'active')", (kind, note, ref, time.time(), project))


def _new_id(kind: str) -> str:
    return f"{kind}-{time.strftime('%Y%m%d-%H%M%S')}-{uuid.uuid4().hex[:6]}"


def _event(c: sqlite3.Connection, event: str, task: str, attempt: str | None = None, **data) -> None:
    c.execute("INSERT INTO events(ts,task_id,attempt_id,type,data) VALUES(?,?,?,?,?)", (time.time(), task, attempt, event, json.dumps(data, ensure_ascii=False)))


def useful_turns(store: Store, project: str, session: str) -> list[dict]:
    """The turns of a chat that go along with the next question: those that were answered and not rejected."""
    rows = store.query("SELECT id, status, objective, meta, (SELECT provider FROM attempts WHERE task_id=tasks.id AND status='succeeded' ORDER BY ended_at LIMIT 1) provider, "
                       "(SELECT output FROM attempts WHERE task_id=tasks.id AND status='succeeded' ORDER BY ended_at LIMIT 1) output FROM tasks "
                       "WHERE json_extract(meta,'$.project')=? AND json_extract(meta,'$.session')=? ORDER BY created_at", (project, session))
    return [{"id": row["id"], "q": row["objective"], "a": (row["output"] or "").strip(), "prov": row["provider"], "data": json.loads(row["meta"]).get("data", "personal")}
            for row in rows if row["provider"] and row["status"] in ("completed", "partial") and json.loads(row["meta"]).get("verdict") != "rechazada"]


def fingerprint(turns: list[dict]) -> str:
    """What a summary keeps to know later whether the turns that it covers are still the same."""
    return hashlib.sha256(json.dumps(turns, ensure_ascii=True, sort_keys=True).encode()).hexdigest()[:16]


# --- Settings, copies and work folders ---

def permissions(home: Path, project: str, **changes) -> None:
    path = home / "permisos.json"
    every = json.loads(path.read_text(encoding="utf-8")) if path.exists() else {}
    every[project] = {"modo": "preguntar", "herramientas": None, "umbral_tokens": 50000} | every.get(project, {}) | changes
    path.write_text(json.dumps(every, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def template(store: Store, project: str, name: str, body: str) -> None:
    with store.tx() as c:
        c.execute("INSERT INTO project_templates VALUES(?,?,?,?)", (project, name.casefold(), name, body))


def copies(home: Path) -> Path:
    """Where the copies of the data are."""
    return home / "backups" / "copies"


def make_copy(home: Path) -> Path:
    before = set(copies(home).glob("*.zip"))
    ask_program(home, "backup", "now")
    made, = set(copies(home).glob("*.zip")) - before
    return made


def work_folder(folder: Path, home: Path, name: str) -> dict:
    """The copy of a project where an agent works, and what its task keeps about it."""
    def git(where: Path, *args: str) -> str:
        done = subprocess.run(["git", *args], cwd=where, capture_output=True, encoding="utf-8")
        if done.returncode:
            raise RuntimeError(done.stderr)
        return done.stdout.strip("\n")
    folder, work = folder.resolve(), home.resolve() / "work" / name
    work.parent.mkdir(parents=True, exist_ok=True)
    inside = subprocess.run(["git", "rev-parse", "--show-toplevel"], cwd=folder, capture_output=True, encoding="utf-8")
    if inside.returncode == 0:
        top = Path(inside.stdout.strip()).resolve()
        rel = folder.relative_to(top).as_posix().removeprefix(".")
        git(top, "worktree", "add", "--detach", str(work), "HEAD")
        dirty = [line[3:].split(" -> ")[-1].strip('"') for line in git(top, "-c", "core.quotepath=false", "status", "--porcelain").splitlines()]
        return {"work": str(work), "cwd": str(work / rel), "folder": str(top), "rel": rel, "mode": "worktree", "base": git(top, "rev-parse", "HEAD"), "dirty": dirty}
    shutil.copytree(folder, work, ignore=shutil.ignore_patterns(".git"))
    git(work, "init", "-q")
    git(work, "add", "-A")
    git(work, "-c", "user.name=chorastra", "-c", "user.email=chorastra@localhost", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "base", "--allow-empty")
    return {"work": str(work), "cwd": str(work), "folder": str(folder), "rel": "", "mode": "copy", "base": git(work, "rev-parse", "HEAD"), "dirty": []}
