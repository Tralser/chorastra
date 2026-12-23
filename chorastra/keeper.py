"""Housekeeping of the open app: close work whose process is gone, and make the daily safety copy. Zero tokens."""
from __future__ import annotations

import sqlite3
import threading
import time
import zipfile
from pathlib import Path

from . import backup, messages
from .policy import PolicyError
from .runner import pid_alive, process_started

EVERY_S = 60
COPY_EVERY_S = 3600
QUEUE_LOST_S = 1800


def close_lost(store, now: float | None = None) -> list[str]:
    """Without this, a chat would say "working" forever after the computer turns off in the middle of an answer.
    Nothing is sent again: the turn shows as interrupted and the user decides."""
    now = time.time() if now is None else now
    closed = store.reconcile(pid_alive, process_started)
    waiting = store.query(          # queued work with nobody left to start it
        "SELECT a.id FROM attempts a WHERE a.status='queued' AND NOT EXISTS (SELECT 1 FROM attempts b WHERE "
        "b.task_id=a.task_id AND b.status IN ('starting','running')) AND "
        "(SELECT max(ts) FROM events e WHERE e.task_id=a.task_id) < ?", (now - QUEUE_LOST_S,))
    for row in waiting:
        store.attempt_finish(row["id"], "interrupted", error_class="interrupted", error=messages.text("err_process_lost"))
        closed.append(row["id"])
    return closed


class Keeper(threading.Thread):
    def __init__(self, store_factory, home: Path, every: float = EVERY_S):
        super().__init__(name="chorastra-keeper", daemon=True)
        self.store_factory, self.home, self.every = store_factory, home, every
        self.stop = threading.Event()

    def run(self):
        next_copy = 0.0
        while self.home.is_dir():
            try:
                close_lost(self.store_factory())
                if time.monotonic() >= next_copy:
                    next_copy = time.monotonic() + COPY_EVERY_S
                    backup.daily(self.home)
            except (OSError, PolicyError, sqlite3.Error, zipfile.BadZipFile):    # a busy database or a full disk: next pass
                pass
            if self.stop.wait(self.every):
                return
