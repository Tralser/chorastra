"""Today: what waits for the user in every project, what is working, and the last two weeks. Zero tokens, local reads only."""
from __future__ import annotations

import json
import sys
import time
from datetime import date, datetime, timedelta
from pathlib import Path

from . import later, messages, projects, term, workcopy
from .permissions import writes
from .sessions import auto_title
from .task_metadata import legacy_agent_mode

DAY = 86400
RECENT_S = 14 * DAY
FAILED_S = 7 * DAY
MAX_ITEMS = 12
DAYS_SHOWN = 14
LIVE = ("queued", "starting", "running")
_changed: dict[tuple[str, float], bool] = {}         # a finished copy is compared with the folder only once


def _has_changes(tid: str, updated_at: float, info: dict) -> bool:
    key = (tid, updated_at)
    if key not in _changed:
        if len(_changed) > 500:
            _changed.clear()
        try:
            _changed[key] = bool(workcopy.changes(info))
        except (OSError, ValueError, RuntimeError):
            _changed[key] = False
    return _changed[key]


def _tasks(store, since: float) -> list[dict]:
    rows = store.query("SELECT id, kind, status, objective, created_at, updated_at, meta FROM tasks WHERE created_at>=? "
                       "ORDER BY created_at DESC", (since,))
    hidden = {k for k, m in projects.meta_sesiones(store).items() if m["estado"]}
    out = []
    for t in rows:
        t["meta"] = json.loads(t["meta"] or "{}")
        t["project"], t["session"] = t["meta"].get("project"), t["meta"].get("session")
        if t["project"] and t["session"] and (t["project"], t["session"]) not in hidden:
            out.append(t)
    return out


def _item(kind: str, t: dict, **extra) -> dict:
    return {"kind": kind, "project": t["project"], "session": t["session"], "task": t["id"],
            "text": auto_title(t["objective"]), "at": t["updated_at"], **extra}


def waiting(store, now: float) -> list[dict]:
    """Plans to approve, changes to review, turns that failed and messages that could not go out, newest first."""
    out, latest, duels = [], set(), {}
    proposals = {r["ref"]: r["n"] for r in store.query(
        "SELECT ref, count(*) n FROM notes WHERE state='proposed' AND closed_at IS NULL AND ref IS NOT NULL GROUP BY ref")}
    for t in _tasks(store, now - RECENT_S):
        meta, chat = t["meta"], (t["project"], t["session"])
        last, seen = chat not in latest, meta.get("dismissed")
        latest.add(chat)
        if t["status"] in LIVE:
            continue
        if t["id"] in proposals and not seen:
            out.append(_item("memory", t, count=proposals[t["id"]]))
        info = meta.get("workcopy")
        settled = meta.get("applied") or meta.get("discarded")
        if t["kind"] == "agent" and meta.get("duel"):
            duels.setdefault(meta["duel"], []).append((t, bool(settled or seen or meta.get("verdict") == "aceptada")))
        elif seen:
            continue
        elif t["kind"] == "plan" and last and t["status"] == "completed" and not meta.get("step_results"):
            steps = sum(1 for s in (meta.get("plan") or {}).get("pasos") or [] if s.get("valido"))
            if steps:
                out.append(_item("plan", t, steps=steps))
        elif t["kind"] == "agent" and t["status"] == "completed" and not settled and isinstance(info, dict) and info.get("work"):
            if Path(info["work"]).is_dir() and writes(legacy_agent_mode(meta)):
                tests = (meta.get("pruebas") or {}).get("copia")
                if len(out) < MAX_ITEMS and _has_changes(t["id"], t["updated_at"], info):
                    out.append(_item("changes", t, tests=None if tests is None else tests.get("rc") == 0))
        elif last and t["status"] in ("failed", "waiting_quota") and now - t["updated_at"] < FAILED_S:
            why = store.query("SELECT provider, status, error_class FROM attempts WHERE task_id=? ORDER BY rowid DESC LIMIT 1", (t["id"],))
            out.append(_item("failed", t, provider=why[0]["provider"] if why else None,
                             status=why[0]["status"] if why else t["status"]))
    for entries in duels.values():
        if not any(done for _, done in entries) and any(t["status"] == "completed" for t, _ in entries):
            out.append(_item("duel", entries[0][0], count=len(entries)))
    for m in later.pending(store):
        if m["state"] == "failed":
            out.append({"kind": "unsent", "project": m["project"], "session": m["session"], "task": None, "later": m["id"],
                        "text": auto_title(m["objective"]), "at": m["due_at"]})
    return sorted(out, key=lambda x: -x["at"])


def fortnight(store, now: float) -> list[dict]:
    """How many answers each model gave on each of the last days, oldest first."""
    last = date.fromtimestamp(now)
    first = last - timedelta(days=DAYS_SHOWN - 1)
    since = datetime(first.year, first.month, first.day).timestamp()
    days = {first + timedelta(days=i): {} for i in range(DAYS_SHOWN)}
    for a in store.query("SELECT provider, started_at FROM attempts WHERE simulated=0 AND status='succeeded' AND started_at>=?", (since,)):
        voices = days.get(date.fromtimestamp(a["started_at"]))
        if voices is not None:
            voices[a["provider"]] = voices.get(a["provider"], 0) + 1
    return [{"day": d.isoformat(), "voices": v} for d, v in days.items()]


def build(store, now: float | None = None) -> dict:
    now = time.time() if now is None else now
    items = waiting(store, now)
    marks = ",".join("?" * len(LIVE))
    working = store.query(
        "SELECT t.id task, t.objective text, json_extract(t.meta,'$.project') project, json_extract(t.meta,'$.session') session, "
        "a.provider, a.started_at FROM attempts a JOIN tasks t ON t.id=a.task_id WHERE a.status IN "
        f"({marks}) AND json_extract(t.meta,'$.session') IS NOT NULL ORDER BY a.started_at", LIVE)
    for w in working:
        w["text"] = auto_title(w["text"])
    return {"waiting": items[:MAX_ITEMS], "more": max(0, len(items) - MAX_ITEMS), "working": working,
            "later": [m for m in later.pending(store) if m["state"] == "waiting"], "days": fortnight(store, now)}


def dismiss(store, tasks) -> int:
    """Take finished items off the list. The chats, copies and changes stay as they are."""
    if not isinstance(tasks, list) or not tasks or not all(isinstance(t, str) for t in tasks):
        raise ValueError(messages.text("err_task"))
    done = 0
    for tid in tasks:
        task, _ = store.task(tid)
        if task:
            related = [tid]
            duel = json.loads(task["meta"] or "{}").get("duel")
            if duel:
                related = [r["id"] for r in store.query("SELECT id FROM tasks WHERE json_extract(meta,'$.duel')=?", (duel,))]
            for x in related:
                store.set_meta(x, "task.dismissed", dismissed="today")
            done += 1
    return done


# --- command line ---------------------------------------------------------------------------------------------
def _detail(x: dict, t) -> str:
    kind, count = x["kind"], x.get("steps") or x.get("count")
    if kind in ("plan", "memory"):
        return t(f"today_{kind}_{'one' if count == 1 else 'other'}", count=count)
    if kind == "changes":
        return t({None: "today_changes", True: "today_changes_pass", False: "today_changes_fail"}[x["tests"]])
    if kind == "failed":
        from .models import display_name
        key = {"rate_limited": "today_failed_quota", "waiting_quota": "today_failed_quota", "interrupted": "today_failed_cut"}
        return t(key.get(x["status"], "today_failed"), provider=display_name(x["provider"]) if x["provider"] else "")
    return t(f"today_{kind}")


def _cmd_today(args) -> int:
    from .cli_common import ctx
    from .models import display_name
    _, store, cfg = ctx()
    data = build(store)
    if args.json:
        print(json.dumps(data, ensure_ascii=False, indent=2))
        return 0
    th = term.current(sys.stdout)
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    out = [th.header(t("today"), t("cli_zero_tokens")), ""]
    for w in data["working"]:
        out.extend(th.wrap_item(th.icon("paid"), display_name(w["provider"]), f"{w['text']} · {w['project']}"))
    for x in data["waiting"]:
        out.extend(th.wrap_item(th.icon("warn"), x["project"], " · ".join(v for v in (f"{_detail(x, t)} {x['text']}", x["task"]) if v)))
    for m in data["later"]:
        out.extend(th.wrap_item(th.icon("local"), t("today_later"), f"{auto_title(m['objective'])} · {datetime.fromtimestamp(m['due_at']):%d-%m %H:%M}"))
    if len(out) > 2:
        out.append("")
    count = len(data["waiting"]) + data["more"]
    out.extend(th.summary_lines(t("today_none") if not count else t("today_count_one" if count == 1 else "today_count_other", count=count), color="cream"))
    print("\n".join(out))
    return 0


def register(sub, labels: dict[str, str]) -> None:
    p = sub.add_parser("today", help=labels["cli_help_today"])
    p.add_argument("--json", action="store_true", help=labels["cli_help_common_json"])
    p.set_defaults(fn=_cmd_today)
