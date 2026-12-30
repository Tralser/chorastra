"""Safety copies of what cannot be made again: the database, each project's instructions, brief and knowledge, and
the images and files attached to messages.

A copy is one zip inside the state folder. Attachments never change, so each one is saved once, next to the copies, and
every copy lists the ones it needs. The app makes one a day by itself; making or restoring one uses no tokens.
Restoring keeps a copy of the present state first, so it can always be undone. Settings of this computer are not included.
"""
from __future__ import annotations

import hashlib
import json
import os
import re
import sqlite3
import sys
import tempfile
import threading
import time
import zipfile
from contextlib import closing, contextmanager, suppress
from datetime import datetime
from pathlib import Path, PurePosixPath

from . import messages, term
from .policy import PolicyError, atomic_write_bytes, clock_shift, database_path, harden_posix, is_link
from .store import Store

DATABASE = "chorastra.db"
FILES = ("proyectos", "orquestacion.json")           # what the database refers to and is not in it
ATTACHED, LIST = "adjuntos", "adjuntos.json"
# an image is <hash>.<ext>; a text file is <hash>/<its name>
ATTACHED_RE = re.compile(r"([0-9a-f]{16})(?:\.(?:png|jpg|webp)|/(?!\.{1,2}$)[^/\\:\x00-\x1f]{1,120})")
NAME_RE = re.compile(r"^chorastra-(\d{8}-\d{6})(-before-restore)?\.zip$")
EVERY_S = 86400
KEEP_NEWEST, KEEP_DAYS, KEEP_WEEKS = 3, 7, 4
_making = threading.Lock()
LIVE = ("queued", "starting", "running")


def folder(home: Path) -> Path:
    return home / "backups" / "copies"


def saved(home: Path) -> Path:
    return home / "backups" / "attachments"


def _describe(path: Path) -> dict:
    found = NAME_RE.match(path.name)
    return {"name": path.name, "made_at": datetime.strptime(found.group(1), "%Y%m%d-%H%M%S").timestamp(),
            "bytes": path.stat().st_size, "before_restore": bool(found.group(2))}


def listing(home: Path) -> list[dict]:
    """Copies, newest first."""
    out = []
    for path in folder(home).glob("chorastra-*.zip"):
        if NAME_RE.match(path.name):
            with suppress(FileNotFoundError):         # an old copy can go away meanwhile
                out.append(_describe(path))
    return sorted(out, key=lambda c: (c["made_at"], c["name"]), reverse=True)


def _check(path: Path) -> None:
    """Raise when the file is not a whole Chorastra database."""
    with closing(sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)) as c:
        if c.execute("PRAGMA quick_check").fetchone()[0] != "ok":
            raise sqlite3.DatabaseError("quick_check")
        c.execute("SELECT count(*) FROM tasks").fetchone()
        c.execute("SELECT count(*) FROM attempts").fetchone()


def _temporary(directory: Path) -> Path:
    handle, name = tempfile.mkstemp(prefix=".copy-", dir=directory)
    os.close(handle)
    return Path(name)


def _state_files(home: Path):
    for name in FILES:
        root = home / name
        for path in sorted(root.rglob("*")) if root.is_dir() else [root]:
            if path.is_file() and not is_link(path):
                yield path, path.relative_to(home).as_posix()


def _intact(path: Path, name: str) -> bool:
    """The name of an attachment starts with the hash of its contents."""
    try:
        return hashlib.sha256(path.read_bytes()).hexdigest()[:16] == name[:16]
    except OSError:
        return False


def _save_attachments(home: Path) -> list[str]:
    """Save the attachments that were not saved yet and return the names of all of them."""
    root, names = home / ATTACHED, []
    for path in sorted(root.rglob("*")) if root.is_dir() and not is_link(root) else []:
        name = path.relative_to(root).as_posix()
        if not ATTACHED_RE.fullmatch(name) or is_link(path) or is_link(path.parent) or not path.is_file():
            continue
        copy = saved(home) / name
        if not copy.is_file() or copy.stat().st_size != path.stat().st_size:
            if not _intact(path, name):
                continue
            atomic_write_bytes(copy, path.read_bytes(), mode=0o600)
        names.append(name)
    return names


def _listed(path: Path) -> list[str]:
    """Attachments that one copy needs. Copies made before attachments were saved have no list."""
    with zipfile.ZipFile(path) as z:
        try:
            names = json.loads(z.read(LIST))
        except KeyError:
            return []
    return [n for n in names if isinstance(n, str) and ATTACHED_RE.fullmatch(n)] if isinstance(names, list) else []


@contextmanager
def _explained(cfg=None):
    """A full disk or a file in use ends with its reason."""
    try:
        yield
    except (OSError, sqlite3.Error, zipfile.BadZipFile) as exc:
        raise PolicyError(messages.text("backup_err_failed", cfg, error=exc)) from exc


def make(home: Path, *, before_restore: bool = False, now: float | None = None) -> dict:
    """Write one copy, verified before it gets its name. One at a time, so two never take the same name."""
    with _making, _explained():
        Store(database_path(home))                    # on the very first start there may be no database yet
        return _make(home, before_restore, now)


def _make(home: Path, before_restore: bool, now: float | None) -> dict:
    target = folder(home)
    target.mkdir(parents=True, exist_ok=True, mode=0o700)
    harden_posix(target, 0o700)
    moment = time.time() if now is None else now
    while (path := target / f"chorastra-{datetime.fromtimestamp(moment):%Y%m%d-%H%M%S}{'-before-restore' if before_restore else ''}.zip").exists():
        moment += 1
    snapshot, packed = _temporary(target), _temporary(target)
    try:
        with closing(sqlite3.connect(database_path(home), timeout=30)) as source, closing(sqlite3.connect(snapshot)) as copy:
            source.backup(copy)                       # consistent even while something is being written
            copy.execute("PRAGMA journal_mode=DELETE")
        _check(snapshot)
        attached = _save_attachments(home)
        with zipfile.ZipFile(packed, "w", zipfile.ZIP_DEFLATED) as z:
            z.write(snapshot, DATABASE)
            for file, name in _state_files(home):
                z.write(file, name)
            if attached:
                z.writestr(LIST, json.dumps(attached))
        harden_posix(packed, 0o600)
        packed.replace(path)
    finally:
        snapshot.unlink(missing_ok=True)
        packed.unlink(missing_ok=True)
    return _describe(path)


def surplus(copies: list[dict]) -> list[dict]:
    """Copies that are no longer needed: beyond the newest three, one per day for a week and one per week for a month."""
    keep, days, weeks = {c["name"] for c in copies[:KEEP_NEWEST]}, set(), set()
    for c in copies:
        day = datetime.fromtimestamp(c["made_at"]).date()
        if day in days:
            continue
        if len(days) < KEEP_DAYS:
            days.add(day)
        elif (week := day.isocalendar()[:2]) in weeks or len(weeks) == KEEP_WEEKS:
            continue
        else:
            weeks.add(week)
        keep.add(c["name"])
    return [c for c in copies if c["name"] not in keep]


def prune(home: Path) -> None:
    with _making:
        for c in surplus(listing(home)):
            (folder(home) / c["name"]).unlink(missing_ok=True)
        needed = set()
        for c in listing(home):
            try:
                needed.update(_listed(folder(home) / c["name"]))
            except (OSError, ValueError, zipfile.BadZipFile):
                return                                # without every list, nothing can be called unneeded
        root = saved(home)
        for path in sorted(root.rglob("*"), reverse=True) if root.is_dir() else []:
            if path.is_dir():
                with suppress(OSError):               # only empty ones go
                    path.rmdir()
            elif path.relative_to(root).as_posix() not in needed:
                path.unlink(missing_ok=True)


def due(home: Path, now: float | None = None) -> bool:
    """A day has passed since the last copy, and something changed since then."""
    now = time.time() if now is None else now
    database = database_path(home)
    if not database.is_file():
        return False
    last = next((c["made_at"] for c in listing(home)), None)
    if last is None:
        return True
    changed = max(p.stat().st_mtime for p in (database, Path(f"{database}-wal")) if p.exists()) + clock_shift()
    return now - last >= EVERY_S and changed > last


def daily(home: Path, now: float | None = None) -> dict | None:
    """What the app does by itself while it is open."""
    if not due(home, now):
        return None
    copy = make(home, now=now)
    prune(home)
    return copy


def _members(z: zipfile.ZipFile) -> list[zipfile.ZipInfo]:
    """Only the files Chorastra writes, and never a path that leaves the state folder."""
    out = []
    for info in z.infolist():
        parts = PurePosixPath(info.filename).parts
        if (not info.is_dir() and parts and parts[0] in FILES and ".." not in parts and ":" not in info.filename
                and "\\" not in info.filename and not info.filename.startswith("/")):
            out.append(info)
    return out


def restore(store, home: Path, name: str, cfg=None) -> dict:
    """Bring back a copy. The present state is copied first; files that only exist now stay where they are."""
    if not isinstance(name, str) or not NAME_RE.match(name) or not (folder(home) / name).is_file():
        raise PolicyError(messages.text("backup_err_missing", cfg))
    if store.query(f"SELECT 1 FROM attempts WHERE status IN ({','.join('?' * len(LIVE))}) LIMIT 1", LIVE):
        raise PolicyError(messages.text("backup_err_busy", cfg))
    snapshot = _temporary(folder(home))
    try:
        try:
            with zipfile.ZipFile(folder(home) / name) as z:
                snapshot.write_bytes(z.read(DATABASE))
                files = [(info.filename, z.read(info)) for info in _members(z)]
            attached = _listed(folder(home) / name)
            _check(snapshot)
        except (zipfile.BadZipFile, KeyError, ValueError, sqlite3.DatabaseError) as exc:
            raise PolicyError(messages.text("backup_err_damaged", cfg)) from exc
        undo = make(home, before_restore=True)
        with _explained(cfg):
            with closing(sqlite3.connect(snapshot)) as source, closing(sqlite3.connect(database_path(home), timeout=30)) as target:
                source.backup(target)
            for relative, data in files:
                path = home / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                atomic_write_bytes(path, data)
            for relative in attached:                 # only the ones that are gone or damaged
                path, copy = home / ATTACHED / relative, saved(home) / relative
                if not _intact(path, relative) and _intact(copy, relative):
                    atomic_write_bytes(path, copy.read_bytes())
    finally:
        snapshot.unlink(missing_ok=True)
    type(store)(store.path)                           # an older copy is brought up to date at once
    return {"restored": name, "undo": undo["name"]}


# --- command line ---------------------------------------------------------------------------------------------
def _size(count: int) -> str:
    return f"{count / 1048576:.1f} MB" if count >= 1048576 else f"{max(1, round(count / 1024))} KB"


def _cmd_backup(args) -> int:
    from .cli_common import ctx
    home, store, cfg = ctx()
    th = term.current(sys.stdout)
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    if args.action == "restore":
        if not args.name:
            raise PolicyError(t("backup_err_missing"))
        if not args.yes:
            print("\n".join([th.header(t("backup_title"), args.name), "", *th.summary_lines(t("backup_restore_preview"), color="warn")]))
            return 0
        done = restore(store, home, args.name, cfg)
        print("\n".join([th.header(t("backup_title"), args.name), "",
                         *th.summary_lines(t("backup_restored_cli", undo=done["undo"]), color="cyan")]))
        return 0
    if args.action == "now":
        make(home)
        prune(home)
    copies = listing(home)
    if args.json:
        print(json.dumps(copies, ensure_ascii=False, indent=2))
        return 0
    out = [th.header(t("backup_title"), t("cli_zero_tokens")), ""]
    for c in copies:
        note = t("backup_before_restore") if c["before_restore"] else ""
        out.extend(th.wrap_item(th.icon("local"), c["name"], " · ".join(x for x in (_size(c["bytes"]), note) if x)))
    out.extend(["", *th.summary_lines(t("backup_cli_next" if copies else "backup_none"), color="cream")])
    print("\n".join(out))
    return 0


def register(sub, labels: dict[str, str]) -> None:
    p = sub.add_parser("backup", help=labels["cli_help_backup"])
    p.add_argument("action", nargs="?", choices=["list", "now", "restore"], default="list", help=labels["cli_help_backup_action"])
    p.add_argument("name", nargs="?", metavar="NAME", help=labels["cli_help_backup_name"])
    p.add_argument("--yes", action="store_true", help=labels["cli_help_backup_yes"])
    p.add_argument("--json", action="store_true", help=labels["cli_help_common_json"])
    p.set_defaults(fn=_cmd_backup)
