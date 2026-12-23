"""Local persistence in SQLite (WAL). Each transition is committed before the next stage."""
from __future__ import annotations

import json
import os
import sqlite3
import threading
import time
import uuid
from contextlib import closing, contextmanager
from pathlib import Path

from . import messages

SCHEMA = """
CREATE TABLE IF NOT EXISTS tasks (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,              -- ask | council | delegate | dev
  objective TEXT NOT NULL,
  status TEXT NOT NULL,            -- queued|running|completed|partial|failed|cancelled|waiting_quota
  parent_id TEXT,
  created_at REAL NOT NULL,
  updated_at REAL NOT NULL,
  cancel_requested INTEGER NOT NULL DEFAULT 0,
  meta TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS attempts (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id),
  provider TEXT NOT NULL,
  model TEXT,
  simulated INTEGER NOT NULL DEFAULT 0,
  status TEXT NOT NULL,            -- queued|running|succeeded|failed|rate_limited|timeout|cancelled|interrupted
  prompt_sha TEXT, prompt_chars INTEGER,
  native_id TEXT, pid INTEGER, owner_pid INTEGER, superseded_by TEXT,
  started_at REAL, ended_at REAL, duration_s REAL,
  output TEXT, error_class TEXT, error TEXT, exit_code INTEGER,
  usage TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS events (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  ts REAL NOT NULL, task_id TEXT, attempt_id TEXT, type TEXT NOT NULL, data TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS quota_obs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  provider TEXT NOT NULL, scope TEXT, window TEXT, unit TEXT,
  remaining REAL, resets_at TEXT, state TEXT NOT NULL,   -- available|limited|unavailable|unknown
  source TEXT NOT NULL, observed_at REAL NOT NULL, raw TEXT
);
CREATE TABLE IF NOT EXISTS accounts (   -- etiqueta declarada por el usuario; nunca credenciales
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  provider TEXT NOT NULL, label TEXT, fingerprint TEXT, confirmed INTEGER NOT NULL,
  source TEXT NOT NULL, observed_at REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_compaction (
  project TEXT NOT NULL, session TEXT NOT NULL, task_id TEXT NOT NULL REFERENCES tasks(id),
  PRIMARY KEY (project, session)
);
CREATE TABLE IF NOT EXISTS project_model_preferences (
  project TEXT NOT NULL, mode TEXT NOT NULL, selection TEXT NOT NULL,
  PRIMARY KEY (project, mode)
);
CREATE TABLE IF NOT EXISTS project_templates (
  project TEXT NOT NULL, name_key TEXT NOT NULL, name TEXT NOT NULL, body TEXT NOT NULL,
  PRIMARY KEY (project, name_key)
);
CREATE TABLE IF NOT EXISTS scheduled (   -- messages to send later (later.py)
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project TEXT NOT NULL, session TEXT NOT NULL, kind TEXT NOT NULL, body TEXT NOT NULL, objective TEXT NOT NULL,
  provider TEXT, due_at REAL NOT NULL, first_due_at REAL NOT NULL, created_at REAL NOT NULL,
  state TEXT NOT NULL DEFAULT 'waiting',   -- waiting|sent|failed|cancelled
  error TEXT
);
CREATE TABLE IF NOT EXISTS notes (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  kind TEXT NOT NULL,              -- objective|rule|decision|next|blocker|evidence (memory.py)
  text TEXT NOT NULL, ref TEXT, created_at REAL NOT NULL, closed_at REAL
);
"""

TERMINAL_ATTEMPT = {"succeeded", "failed", "rate_limited", "timeout", "cancelled", "interrupted"}


def default_db() -> Path:
    from .policy import database_path, state_home

    return database_path(state_home())


def new_id(prefix: str) -> str:
    return f"{prefix}-{time.strftime('%Y%m%d-%H%M%S')}-{uuid.uuid4().hex[:6]}"


OPENING_S = 20
_opening = threading.Lock()


def _being_prepared(error: sqlite3.Error) -> bool:
    """Another thread or process is creating or updating the same database right now."""
    return "locked" in str(error) or "duplicate column name" in str(error)


class Store:
    def __init__(self, path: Path | str | None = None):
        self.path = Path(path) if path else default_db()
        self.path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        from .policy import harden_posix
        harden_posix(self.path.parent, 0o700)
        deadline = time.monotonic() + OPENING_S
        with _opening:
            while True:
                try:
                    self._prepare()
                    return
                except sqlite3.DatabaseError as e:
                    if _being_prepared(e) and time.monotonic() < deadline:   # every step can be repeated
                        time.sleep(0.05)
                        continue
                    from .policy import PolicyError
                    raise PolicyError(messages.text("cli_err_db_corrupt", path=self.path, error=e)) from e

    def _prepare(self):
        """Create what is missing in the database, or bring an older one up to date."""
        from .policy import harden_posix
        with closing(self._connect()) as c:
            c.executescript(SCHEMA)
            harden_posix(self.path, 0o600)
            cols = {r[1] for r in c.execute("PRAGMA table_info(attempts)")}
            for col in ("owner_pid INTEGER", "superseded_by TEXT"):   # migration from earlier databases
                if col.split()[0] not in cols:
                    c.execute(f"ALTER TABLE attempts ADD COLUMN {col}")
            from .memory import migrate
            migrate(c)
            from .layers import migrate as migrate_capas
            migrate_capas(c)
            from .projects import migrate as migrate_proyectos
            migrate_proyectos(c)
            from .branches import migrate as migrate_ramas
            migrate_ramas(c)
            from .task_metadata import migrate_task_metadata
            migrate_task_metadata(c, self.path)

    def _connect(self):
        c = sqlite3.connect(self.path, timeout=30, isolation_level=None)
        try:
            c.row_factory = sqlite3.Row
            c.execute("PRAGMA journal_mode=WAL")
            c.execute("PRAGMA busy_timeout=30000")
        except sqlite3.DatabaseError:
            c.close()
            raise
        return c

    @contextmanager
    def conn(self):
        try:
            c = self._connect()
        except sqlite3.DatabaseError as e:
            from .policy import PolicyError
            raise PolicyError(messages.text("cli_err_db_corrupt", path=self.path, error=e)) from e
        try:
            yield c
        finally:
            c.close()

    @contextmanager
    def tx(self):
        with self.conn() as c:
            c.execute("BEGIN IMMEDIATE")
            try:
                yield c
                c.execute("COMMIT")
            except BaseException:
                c.execute("ROLLBACK")
                raise

    # --- writes ---
    def event(self, c, type_, task_id=None, attempt_id=None, **data):
        c.execute("INSERT INTO events(ts,task_id,attempt_id,type,data) VALUES(?,?,?,?,?)",
                  (time.time(), task_id, attempt_id, type_, json.dumps(data, ensure_ascii=False)))

    def create_task(self, kind, objective, attempts, meta=None, parent_id=None):
        """Creates task and attempts in a transaction: a task never exists without its attempts."""
        tid, now = new_id("T"), time.time()
        ids = []
        with self.tx() as c:
            c.execute("INSERT INTO tasks(id,kind,objective,status,parent_id,created_at,updated_at,meta)"
                      " VALUES(?,?,?,?,?,?,?,?)",
                      (tid, kind, objective, "queued", parent_id, now, now, json.dumps(meta or {}, ensure_ascii=False)))
            self.event(c, "task.created", tid, kind=kind)
            for a in attempts:
                aid = new_id("A")
                c.execute("INSERT INTO attempts(id,task_id,provider,model,simulated,status,prompt_sha,prompt_chars)"
                          " VALUES(?,?,?,?,?,?,?,?)",
                          (aid, tid, a["provider"], a.get("model"), int(bool(a.get("simulated"))), "queued",
                           a.get("prompt_sha"), a.get("prompt_chars")))
                self.event(c, "attempt.queued", tid, aid, provider=a["provider"])
                ids.append(aid)
        return tid, ids

    def add_attempt(self, tid, provider, model=None, simulated=False, prompt_sha=None, prompt_chars=None):
        aid = new_id("A")
        with self.tx() as c:
            c.execute("INSERT INTO attempts(id,task_id,provider,model,simulated,status,prompt_sha,prompt_chars)"
                      " VALUES(?,?,?,?,?,?,?,?)",
                      (aid, tid, provider, model, int(bool(simulated)), "queued", prompt_sha, prompt_chars))
            c.execute("UPDATE tasks SET status='running', updated_at=? WHERE id=?", (time.time(), tid))
            self.event(c, "attempt.queued", tid, aid, provider=provider)
        return aid

    def supersede(self, old_aid, provider, model=None, simulated=False):
        """Handoff of an unsuccessful attempt: creates its replacement and keeps the original as evidence.
        A 'succeeded' attempt is never repeated."""
        with self.conn() as c:
            row = c.execute("SELECT task_id, status, superseded_by, prompt_sha, prompt_chars FROM attempts "
                            "WHERE id=?", (old_aid,)).fetchone()
        if not row:
            raise LookupError(messages.text("err_missing", id=old_aid))
        if row["status"] not in TERMINAL_ATTEMPT or row["status"] == "succeeded" or row["superseded_by"]:
            key = "err_attempt_replaced" if row["superseded_by"] else "err_attempt_state"
            raise ValueError(messages.text(key, attempt=old_aid, state=row["status"]))
        new = self.add_attempt(row["task_id"], provider, model, simulated, row["prompt_sha"], row["prompt_chars"])
        with self.tx() as c:
            c.execute("UPDATE attempts SET superseded_by=? WHERE id=?", (new, old_aid))
            self.event(c, "attempt.superseded", row["task_id"], old_aid, by=new, provider=provider)
        return row["task_id"], new

    def update_usage(self, aid, usage, reason):
        with self.tx() as c:
            row = c.execute("SELECT task_id FROM attempts WHERE id=?", (aid,)).fetchone()
            c.execute("UPDATE attempts SET usage=? WHERE id=?", (json.dumps(usage, ensure_ascii=False), aid))
            self.event(c, "attempt.usage_corrected", row["task_id"], aid, reason=reason)

    def set_task_status(self, tid, status, **meta):
        with self.tx() as c:
            row = c.execute("SELECT meta FROM tasks WHERE id=?", (tid,)).fetchone()
            merged = {**json.loads(row["meta"]), **meta}
            c.execute("UPDATE tasks SET status=?, meta=?, updated_at=? WHERE id=?",
                      (status, json.dumps(merged, ensure_ascii=False), time.time(), tid))
            self.event(c, f"task.{status}", tid, **{k: v for k, v in meta.items() if k != "diff"})

    def set_meta(self, tid, event_type, **meta):
        """Adds metadata without changing the status (e.g., human verdict) and records its own event."""
        with self.tx() as c:
            row = c.execute("SELECT meta FROM tasks WHERE id=?", (tid,)).fetchone()
            merged = {**json.loads(row["meta"]), **meta}
            c.execute("UPDATE tasks SET meta=?, updated_at=? WHERE id=?",
                      (json.dumps(merged, ensure_ascii=False), time.time(), tid))
            self.event(c, event_type, tid, **meta)

    def claim(self, aid) -> bool:
        """Atomic transition queued->starting. If the task already requested cancellation, closes as 'cancelled'.
        Only the winner of the claim launches the process; records the executor PID for reconciliation."""
        with self.tx() as c:
            row = c.execute("SELECT a.task_id, t.cancel_requested FROM attempts a JOIN tasks t ON t.id=a.task_id "
                            "WHERE a.id=? AND a.status='queued'", (aid,)).fetchone()
            if not row:
                return False
            if row["cancel_requested"]:
                c.execute("UPDATE attempts SET status='starting' WHERE id=?", (aid,))
                cancelled = True
            else:
                c.execute("UPDATE attempts SET status='starting', owner_pid=?, started_at=? WHERE id=?",
                          (os.getpid(), time.time(), aid))
                self.event(c, "attempt.starting", row["task_id"], aid, owner_pid=os.getpid())
                cancelled = False
        if cancelled:
            self.attempt_finish(aid, "cancelled", error_class="cancelled", error=messages.text("err_cancelled_early"))
            return False
        return True

    def attempt_running(self, aid, pid):
        with self.tx() as c:
            c.execute("UPDATE attempts SET status='running', pid=?, started_at=COALESCE(started_at, ?) "
                      "WHERE id=? AND status IN ('queued','starting')", (pid, time.time(), aid))
            row = c.execute("SELECT task_id FROM attempts WHERE id=?", (aid,)).fetchone()
            c.execute("UPDATE tasks SET status='running', updated_at=? WHERE id=? AND status='queued'",
                      (time.time(), row["task_id"]))
            self.event(c, "attempt.running", row["task_id"], aid, pid=pid)

    def attempt_finish(self, aid, status, *, output=None, error_class=None, error=None, exit_code=None,
                       usage=None, native_id=None):
        assert status in TERMINAL_ATTEMPT, status
        now = time.time()
        with self.tx() as c:
            row = c.execute("SELECT task_id, started_at, status FROM attempts WHERE id=?", (aid,)).fetchone()
            if row["status"] in TERMINAL_ATTEMPT:   # idempotent: does not overwrite a previous closure
                return
            dur = round(now - row["started_at"], 3) if row["started_at"] else None
            c.execute("UPDATE attempts SET status=?, ended_at=?, duration_s=?, output=?, error_class=?, error=?,"
                      " exit_code=?, usage=?, native_id=COALESCE(?, native_id) WHERE id=?",
                      (status, now, dur, output, error_class, error, exit_code,
                       json.dumps(usage or {}, ensure_ascii=False), native_id, aid))
            self.event(c, f"attempt.{status}", row["task_id"], aid, error_class=error_class)
            self._roll_up(c, row["task_id"])

    def _roll_up(self, c, tid):
        sts = [r["status"] for r in c.execute("SELECT status FROM attempts WHERE task_id=? AND superseded_by IS NULL",
                                              (tid,))]
        if any(s not in TERMINAL_ATTEMPT for s in sts):
            return
        if all(s == "succeeded" for s in sts):
            new = "completed"
        elif any(s == "succeeded" for s in sts):
            new = "partial"
        elif all(s == "cancelled" for s in sts):
            new = "cancelled"
        elif any(s == "rate_limited" for s in sts):
            new = "waiting_quota"
        else:
            new = "failed"
        c.execute("UPDATE tasks SET status=?, updated_at=? WHERE id=?", (new, time.time(), tid))
        self.event(c, f"task.{new}", tid)

    def request_cancel(self, tid):
        with self.tx() as c:
            n = c.execute("UPDATE tasks SET cancel_requested=1, updated_at=? WHERE id=?", (time.time(), tid)).rowcount
            self.event(c, "task.cancel_requested", tid)
        return n

    def cancel_requested(self, tid) -> bool:
        with self.conn() as c:
            r = c.execute("SELECT cancel_requested FROM tasks WHERE id=?", (tid,)).fetchone()
        return bool(r and r[0])

    def observe_quota(self, provider, state, source, scope=None, window=None, unit=None, remaining=None,
                      resets_at=None, raw=None):
        with self.tx() as c:
            c.execute("INSERT INTO quota_obs(provider,scope,window,unit,remaining,resets_at,state,source,observed_at,raw)"
                      " VALUES(?,?,?,?,?,?,?,?,?,?)",
                      (provider, scope, window, unit, remaining, resets_at, state, source, time.time(), raw))

    def record_account(self, provider, label, fingerprint, confirmed, source):
        with self.tx() as c:
            c.execute("INSERT INTO accounts(provider,label,fingerprint,confirmed,source,observed_at) "
                      "VALUES(?,?,?,?,?,?)", (provider, label, fingerprint, int(confirmed), source, time.time()))
            self.event(c, "account.observed", provider=provider, label=label, confirmed=bool(confirmed),
                       source=source)

    def account(self, provider):
        """Latest account state for the provider: label, non-secret fingerprint, and whether it is confirmed."""
        r = self.query("SELECT * FROM accounts WHERE provider=? ORDER BY id DESC LIMIT 1", (provider,))
        return r[0] if r else None

    def add_note(self, kind, text, ref=None, project="chorastra", state="active", source=None):
        with self.tx() as c:
            c.execute("INSERT INTO notes(kind,text,ref,created_at,project,state,source) VALUES(?,?,?,?,?,?,?)",
                      (kind, text, ref, time.time(), project, state, source))
            return c.execute("SELECT last_insert_rowid()").fetchone()[0]

    def close_note(self, nid):
        with self.tx() as c:
            return c.execute("UPDATE notes SET closed_at=? WHERE id=? AND closed_at IS NULL",
                             (time.time(), nid)).rowcount

    def reconcile(self, alive, born=lambda pid: None) -> list[str]:
        """After a shutdown or restart: 'running' attempts whose process no longer exists become 'interrupted'.
        They are never relaunched automatically; the decision to retry remains with whoever resumes.
        Rule: 'running' needs the provider or the executor (owner_pid) alive, because the executor still has to save the
        answer when the provider ends; 'starting' needs the executor. `born(pid)` tells when a process started: one
        that is younger than the attempt only reuses its number.
        'queued' is never touched: it has no owner yet and another process may be about to claim it."""
        fixed = []
        with self.conn() as c:
            rows = c.execute("SELECT id, status, pid, owner_pid, started_at, (SELECT max(ts) FROM events e WHERE "
                             "e.attempt_id=attempts.id AND e.type='attempt.running') running_at FROM attempts "
                             "WHERE status IN ('running','starting')").fetchall()

        def ours(pid, seen_at):
            if pid is None or not alive(pid):
                return False
            start = born(pid)
            return start is None or seen_at is None or start <= seen_at + 5

        for r in rows:
            if ours(r["owner_pid"], r["started_at"]) or (r["status"] == "running" and ours(r["pid"], r["running_at"])):
                continue
            with self.tx() as c:   # conditional closure: only if nobody changed the state in the meantime
                n = c.execute("UPDATE attempts SET status='reconciling' WHERE id=? AND status=? AND "
                              "COALESCE(pid,-1)=COALESCE(?,-1)", (r["id"], r["status"], r["pid"])).rowcount
            if n:
                self.attempt_finish(r["id"], "interrupted", error_class="interrupted",
                                    error=messages.text("err_process_lost"))
                fixed.append(r["id"])
        return fixed

    # --- reads ---
    def task(self, tid):
        with self.conn() as c:
            t = c.execute("SELECT * FROM tasks WHERE id=?", (tid,)).fetchone()
            a = c.execute("SELECT * FROM attempts WHERE task_id=? ORDER BY rowid", (tid,)).fetchall()
        return (dict(t) if t else None), [dict(x) for x in a]

    def query(self, sql, args=()):
        with self.conn() as c:
            return [dict(r) for r in c.execute(sql, args).fetchall()]
