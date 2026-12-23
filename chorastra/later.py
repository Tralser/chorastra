"""Send later: a message the user wrote and approved, sent once at a chosen time or when a plan renews.

Messages go out only while Chorastra is open; one that came due meanwhile goes out at the next start. The usual
checks still apply when it is sent. If the plan has no quota yet, the message waits for the next renewal.
"""
from __future__ import annotations

import json
import sqlite3
import threading
import time
from pathlib import Path

from . import access, adapters as ad, messages, sessions
from .policy import PolicyError, load_config

ACTIONS = ("plan", "agent", "duel")          # besides "ask", what the composer can send
MAX_WAITING = 20
MAX_AHEAD_S = 14 * 86400
GIVE_UP_S = 86400                            # after this long past its time without quota, it stops trying
MARGIN_S = 60                                # providers renew a little after the published minute
RETRY_S = 300


def argv_of(kind: str, body: dict, home: Path, cfg: dict) -> list[str]:
    """The command that sends it, validated again each time."""
    if kind == "ask":
        from .ui_actions import ask_argv
        return ask_argv(body, home)
    if kind not in ACTIONS:
        raise ValueError(messages.text("later_err_kind", cfg))
    from . import ui_cmds
    return ui_cmds.build(kind, body, set(ad.registry(cfg)), True, lang=messages.language(cfg))


def _providers(kind: str, body: dict) -> list[str]:
    named = body.get({"ask": "providers", "plan": "cadena"}.get(kind, "provider")) or []
    return [named] if isinstance(named, str) else list(named)


def renewal(store, cfg: dict, name: str, now: float) -> float | None:
    """When the provider can answer again; when it already can, its nearest renewal."""
    from .models import windows
    from .router import _ts
    adapter = ad.registry(cfg).get(name)
    if not adapter or not adapter.commercial:
        return None
    reserve = cfg.get("quota_reserve_pct", 5)
    known = [(w["remaining"], _ts(w["resets_at"])) for w in windows(store, adapter.account_key, adapter.family, now)
             if w["resets_at"]]
    spent = [t for left, t in known if t and left <= reserve]
    return max(spent) if spent else min((t for _, t in known if t), default=None)


def add(store, cfg: dict, home: Path, project: str, session: str, kind: str, body: dict, when: dict) -> dict:
    now = time.time()
    if not (isinstance(project, str) and isinstance(session, str) and sessions.valid(project) and sessions.valid(session)):
        raise PolicyError(messages.text("cli_err_invalid_project_or_session", cfg))
    if not isinstance(body, dict) or not isinstance(when, dict):
        raise ValueError(messages.text("err_expect_object", cfg))
    argv_of(kind, body, home, cfg)
    provider = when.get("provider")
    if provider is not None:
        moment = renewal(store, cfg, provider, now) if isinstance(provider, str) else None
        if moment is None:
            raise PolicyError(messages.text("later_err_no_renewal", cfg))
        due = moment + MARGIN_S
    else:
        due = when.get("at")
        if isinstance(due, bool) or not isinstance(due, (int, float)) or not now - 60 <= due <= now + MAX_AHEAD_S:
            raise ValueError(messages.text("later_err_time", cfg))
    text = str(body.get({"ask": "prompt", "plan": "objetivo", "duel": "task"}.get(kind, "tarea_txt")) or "")
    with store.tx() as c:
        if c.execute("SELECT count(*) FROM scheduled WHERE state='waiting'").fetchone()[0] >= MAX_WAITING:
            raise PolicyError(messages.text("later_err_full", cfg, limit=MAX_WAITING))
        cur = c.execute("INSERT INTO scheduled(project, session, kind, body, objective, provider, due_at, first_due_at, "
                        "created_at) VALUES(?,?,?,?,?,?,?,?,?)",
                        (project, session, kind, json.dumps(body, ensure_ascii=False), text, provider, due, due, now))
        return {"id": cur.lastrowid, "due_at": due}


def pending(store) -> list[dict]:
    """Waiting messages, and the failed ones until the user dismisses them."""
    return store.query("SELECT id, project, session, kind, objective, provider, due_at, state, error FROM scheduled "
                       "WHERE state IN ('waiting','failed') ORDER BY due_at, id")


def _set(store, mid: int, state: str, before: tuple[str, ...], error: str | None = None) -> bool:
    with store.tx() as c:
        return c.execute(f"UPDATE scheduled SET state=?, error=? WHERE id=? AND state IN ({','.join('?' * len(before))})",
                         (state, error, mid, *before)).rowcount == 1


def cancel(store, mid) -> bool:
    return _set(store, mid, "cancelled", ("waiting", "failed"))


def send_now(store, mid) -> bool:
    with store.tx() as c:
        return c.execute("UPDATE scheduled SET state='waiting', error=NULL, provider=NULL, due_at=?, first_due_at=? "
                         "WHERE id=? AND state IN ('waiting','failed')", (time.time(), time.time(), mid)).rowcount == 1


def _postponed(store, cfg: dict, row: dict, now: float) -> float | None:
    """The next moment to try when a provider it needs has no quota or no session yet."""
    from .router import reserve_state
    registry, body = ad.registry(cfg), json.loads(row["body"])
    if row["kind"] == "ask" and body.get("use_reserve") is True:
        return None
    reserve = cfg.get("quota_reserve_pct", 5)
    for name in _providers(row["kind"], body):
        x = registry.get(name)
        if not x or not x.commercial:
            continue
        left, _ = reserve_state(store, cfg, x, now)
        if left is not None and left <= reserve:
            return max(now + RETRY_S, (renewal(store, cfg, name, now) or 0) + MARGIN_S)
        if access.blocked(store, x):
            return now + RETRY_S
    return None


def tick(store, home: Path, launch, now: float | None = None) -> list[int]:
    """Send what is due. `launch(argv)` returns an error text or None. Each message is claimed before it goes out,
    so it is never sent twice, not even with two windows open."""
    now = time.time() if now is None else now
    sent = []
    rows = store.query("SELECT * FROM scheduled WHERE state='waiting' AND due_at<=? ORDER BY due_at, id", (now,))
    if not rows:
        return sent
    cfg = load_config(home)
    for row in rows:
        try:
            later = _postponed(store, cfg, row, now)
            if later and now - row["first_due_at"] < GIVE_UP_S:
                with store.tx() as c:
                    c.execute("UPDATE scheduled SET due_at=? WHERE id=? AND state='waiting'", (later, row["id"]))
                continue
            argv = argv_of(row["kind"], json.loads(row["body"]), home, cfg)
        except (PolicyError, ValueError) as exc:
            _set(store, row["id"], "failed", ("waiting",), str(exc)[:500])
            continue
        if not _set(store, row["id"], "sent", ("waiting",)):
            continue
        try:
            error = launch(argv)
        except OSError as exc:
            error = str(exc) or type(exc).__name__
        if error:
            _set(store, row["id"], "failed", ("sent",), error[:500])
        else:
            sent.append(row["id"])
    return sent


class Sender(threading.Thread):
    """Daemon thread of the app that sends what is due."""

    def __init__(self, store_factory, home: Path, launch, every: float = 15):
        super().__init__(name="chorastra-later", daemon=True)
        self.store_factory, self.home, self.launch, self.every = store_factory, home, launch, every
        self.stop = threading.Event()

    def run(self):
        while not self.stop.wait(self.every) and self.home.is_dir():
            try:
                tick(self.store_factory(), self.home, self.launch)
            except (OSError, RuntimeError, ValueError, sqlite3.Error):       # a busy database: the next pass tries again
                continue
