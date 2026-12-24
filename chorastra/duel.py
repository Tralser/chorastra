"""Duel: the same task for several agents, each in its own copy, compared by the project's tests and by size.

Nothing is applied. The user reviews the copies and applies the one they prefer.
"""
from __future__ import annotations

import json
import sys
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from . import access, agent, messages, term, workcopy
from .policy import PolicyError, admit

MIN_AGENTS, MAX_AGENTS = 2, 3


def run(store, cfg: dict, home: Path, folder: Path, task: str, providers: list[str], *, data: str = "personal",
        project: str = "general", session: str | None = None, timeout_s: float = 1800, confirm_spend: bool = False,
        allow_paths=None, deny_paths=None) -> tuple[str, dict[str, str]]:
    """Run every agent at once. Returns the duel id and the agents that could not start, with the reason."""
    names = list(dict.fromkeys(providers))
    if not MIN_AGENTS <= len(names) <= MAX_AGENTS:
        raise PolicyError(messages.text("duel_err_count", cfg, low=MIN_AGENTS, high=MAX_AGENTS))
    for name in names:                                  # all of them can start, or none spends anything
        adapter, _ = agent._resolve_agent_adapter(cfg, name)
        admit(cfg, adapter, data)
        reason = access.blocked(store, adapter)
        if reason:
            raise PolicyError(f"{name}: {messages.text(f'access_{reason}', cfg)}")
    duel_id = "D-" + uuid.uuid4().hex[:10]

    def one(name: str) -> str | None:
        """Why it could not work, if it could not."""
        try:
            agent.run_agent(store, cfg, home, folder, task, name, data=data, timeout_s=timeout_s, proyecto=project,
                            modo="edicion", confirmo_gasto=confirm_spend, session=session, progress=False,
                            allow_paths=allow_paths, deny_paths=deny_paths, duel=duel_id)
        except (PolicyError, OSError, RuntimeError, ValueError) as exc:
            return str(exc)
        return None

    with ThreadPoolExecutor(max_workers=len(names)) as pool:
        failed = {name: why for name, why in zip(names, pool.map(one, names)) if why is not None}
    if len(failed) == len(names):
        raise PolicyError("; ".join(f"{name}: {why}" for name, why in failed.items()))
    return duel_id, failed


def _tasks(store, duel_id: str) -> list[dict]:
    return store.query("SELECT id, status, meta FROM tasks WHERE kind='agent' AND json_extract(meta,'$.duel')=? "
                       "ORDER BY created_at, id", (duel_id,))


def compare(store, duel_id: str) -> dict:
    """One row per agent and the suggested one: it passes the tests with the smallest change."""
    rows = []
    for t in _tasks(store, duel_id):
        meta = json.loads(t["meta"] or "{}")
        a = store.query("SELECT provider, status, duration_s, usage FROM attempts WHERE task_id=? "
                        "ORDER BY rowid DESC LIMIT 1", (t["id"],))[0]
        usage = json.loads(a["usage"] or "{}")
        files = []
        info = meta.get("workcopy") or {}
        if a["status"] == "succeeded" and not meta.get("discarded") and info.get("work") and Path(info["work"]).exists():
            files = workcopy.changes(info)
        verify = (meta.get("pruebas") or {}).get("copia")
        rows.append({"task": t["id"], "provider": a["provider"], "status": a["status"],
                     "tests": None if verify is None else verify["rc"] == 0,
                     "files": len(files), "plus": sum(f.get("plus") or 0 for f in files),
                     "minus": sum(f.get("minus") or 0 for f in files),
                     "tokens": (usage.get("input_total") or 0) + (usage.get("output") or 0),
                     "duration_s": a["duration_s"], "chosen": meta.get("verdict") == "aceptada",
                     "applied": bool(meta.get("applied")), "discarded": bool(meta.get("discarded"))})
    live = any(r["status"] in ("queued", "starting", "running") for r in rows)
    passing = [r for r in rows if r["tests"] and r["files"]]
    best = min(passing, key=lambda r: (r["plus"] + r["minus"], r["tokens"]), default=None)
    return {"duel": duel_id, "live": live, "rows": rows, "tested": any(r["tests"] is not None for r in rows),
            "suggested": best["task"] if best and not live else None}


def record(store, project: str | None = None) -> dict[str, int]:
    """Duels won by each provider: the user's own choices."""
    rows = store.query(
        "SELECT a.provider, count(DISTINCT t.id) n FROM tasks t JOIN attempts a ON a.task_id=t.id WHERE t.kind='agent' "
        "AND json_extract(t.meta,'$.duel') IS NOT NULL AND json_extract(t.meta,'$.verdict')='aceptada' "
        "AND (? IS NULL OR json_extract(t.meta,'$.project')=?) GROUP BY a.provider ORDER BY n DESC, a.provider",
        (project, project))
    return {r["provider"]: r["n"] for r in rows}


def render(data: dict, failed: dict[str, str], cfg, th: term.Theme) -> str:
    from .models import display_name
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    out = [th.header(t("duel_title"), data["duel"]), ""]
    for r in data["rows"]:
        ok = r["status"] == "succeeded"
        tests = "" if r["tests"] is None else t("duel_tests_ok" if r["tests"] else "duel_tests_bad")
        detail = ", ".join(x for x in (
            t("duel_changes", files=r["files"], plus=r["plus"], minus=r["minus"]) if ok else r["status"], tests,
            t("duel_tokens", count=f"{r['tokens']:,}") if r["tokens"] else "") if x)
        icon = "error" if not ok or r["tests"] is False else "paid"
        out.extend(th.wrap_item(th.icon(icon), display_name(r["provider"]), f"{detail} · {r['task']}",
                                detail_color="cream" if ok else "error"))
        if r["task"] == data["suggested"]:
            out.append(th.subitem(th.style(t("duel_suggested"), "cyan")))
    for name, why in failed.items():
        out.extend(th.wrap_item(th.icon("error"), display_name(name), why, detail_color="error"))
    out.append("")
    if not data["tested"]:
        out.extend(th.wrap(t("duel_no_tests"), indent=2, color="muted"))
    task = data["suggested"] or next((r["task"] for r in data["rows"] if r["files"]), None)
    if task:
        out.extend(th.summary_lines(t("duel_next", task=task), color="cream"))
    return "\n".join(out)


def _cmd_duel(args) -> int:
    from .cli_common import ctx
    from .sessions import valid
    home, store, cfg = ctx()
    if not valid(args.project) or (args.session and not valid(args.session)):
        raise PolicyError(messages.text("cli_err_invalid_project_or_session", cfg))
    duel_id, failed = run(store, cfg, home, Path(args.folder), args.task, args.provider, data=args.data,
                          project=args.project, session=args.session, timeout_s=args.timeout,
                          confirm_spend=args.confirm_spend, allow_paths=args.allow_path, deny_paths=args.deny_path)
    data = compare(store, duel_id)
    if args.json:
        print(json.dumps({**data, "failed": failed}, ensure_ascii=False, indent=2))
    else:
        print(render(data, failed, cfg, term.current(sys.stdout)))
    return 0 if any(r["status"] == "succeeded" for r in data["rows"]) else 1


def register(sub, labels: dict[str, str]) -> None:
    p = sub.add_parser("duel", help=labels["cli_help_duel"])
    p.add_argument("folder", metavar="FOLDER", help=labels["cli_help_agent_folder"])
    p.add_argument("task", metavar="TASK", help=labels["cli_help_agent_task"])
    p.add_argument("-p", "--provider", action="append", required=True, metavar="PROVIDER", help=labels["cli_help_duel_provider"])
    p.add_argument("--data", default="personal", metavar="LEVEL", help=labels["cli_help_ask_data"])
    p.add_argument("--timeout", type=float, default=1800, metavar="SECONDS", help=labels["cli_help_ask_timeout"])
    p.add_argument("--project", default="general", metavar="PROJECT", help=labels["cli_help_ask_project"])
    p.add_argument("--session", metavar="SESSION", help=labels["cli_help_agent_session"])
    p.add_argument("--allow-path", action="append", default=[], metavar="GLOB", help=labels["cli_help_allow_path"])
    p.add_argument("--deny-path", action="append", default=[], metavar="GLOB", help=labels["cli_help_deny_path"])
    p.add_argument("--confirm-spend", action="store_true", help=labels["cli_help_agent_confirm_spend"])
    p.add_argument("--json", action="store_true", help=labels["cli_help_common_json"])
    p.set_defaults(fn=_cmd_duel)
