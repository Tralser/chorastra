"""Change review and agent launch backend for the web interface."""
from __future__ import annotations

import json
import sys
from pathlib import Path
from pathlib import PurePosixPath

from . import agent, messages, permissions, workcopy
from .policy import DATA_CLASSES, PolicyError

AGENT_PROVIDERS = tuple(agent.AGENTS)
AGENT_EFFORTS = ("", "low", "medium", "high")


def _info_or_404(store, tid: str) -> dict:
    if not isinstance(tid, str) or not tid.strip():
        raise LookupError(messages.text("err_task_missing"))
    try:
        return agent.info_of(store, tid)
    except PolicyError as e:
        raise LookupError(str(e)) from e


def get_changes(store, tid: str) -> dict:
    """Return working copy metadata and changes relative to the base."""
    info = _info_or_404(store, tid)
    task, _ = store.task(tid)
    meta = json.loads((task or {}).get("meta") or "{}")
    discarded = bool(meta.get("discarded"))
    work = Path(info["work"])
    files = [] if (discarded or not work.exists()) else workcopy.changes(info)
    applied = meta.get("applied") if isinstance(meta.get("applied"), dict) else meta.get("applied")
    undone = meta.get("undone") if isinstance(meta.get("undone"), dict) else None
    undo_available = bool(isinstance(applied, dict) and applied.get("checkpoint") and not (undone and undone.get("undone")))
    project = meta.get("project") or meta.get("proyecto") or "general"
    scope = agent._effective_scope(store.path.parent, project, task_meta=meta)
    scope_violations = workcopy.check_scope([f["path"] for f in files], scope["allow"], scope["deny"]) if files else []
    return {
        "task": tid,
        "mode": info.get("mode", ""),
        "folder": info.get("folder", ""),
        "dirty": list(info.get("dirty") or []),
        "applied": applied,
        "undone": undone,
        "undo_available": undo_available,
        "discarded": discarded,
        "pruebas": meta.get("pruebas"),
        "scope": scope,
        "scope_violations": scope_violations,
        "objective": (task or {}).get("objective"),
        "commit": meta.get("commit"),
        "files": files,
    }


def own_python_changes(data: dict, root: Path) -> bool:
    if not data.get("folder") or Path(data["folder"]).resolve() != root.resolve():
        return False
    return any(Path(name).suffix == ".py" and PurePosixPath(name).parts[:1] == ("chorastra",)
               for name in (data.get("applied") or {}).get("applied", []))


def restart_check(store, home: Path, root: Path, tid: str, force: bool) -> dict:
    from . import project_tests
    data = get_changes(store, tid)
    if not own_python_changes(data, root):
        raise PolicyError(messages.text("err_restart_not_own"))
    if store.query("SELECT id FROM attempts WHERE status IN ('starting', 'running') LIMIT 1"):
        raise PolicyError(messages.text("err_restart_attempts"))
    if force:
        previous = (data.get("pruebas") or {}).get("real")
        if previous is None or previous["rc"] == 0:
            raise PolicyError(messages.text("err_restart_test_first"))
    else:
        result = project_tests.task_tests(store, home, tid, "real")
        if not result.get("resultado"):
            return {"restart": False, "error": messages.text("err_restart_command")}
        if result["resultado"]["rc"] != 0:
            return {"restart": False, "force_allowed": True, "error": messages.text("err_restart_tests_failed"),
                    "resultado": result["resultado"]}
    return {"restart": True}


def get_stream(store, home: Path, tid: str, offset: int) -> dict:
    """Read new lines from the agent attempt event stream and report whether it is still running."""
    if isinstance(offset, bool) or not isinstance(offset, int) or offset < 0:
        raise ValueError(messages.text("err_offset"))
    if not isinstance(tid, str) or not tid.strip():
        raise LookupError(messages.text("err_task_missing"))
    task, attempts = store.task(tid)
    if not task or task.get("kind") != "agent":
        raise LookupError(messages.text("err_not_agent_task", task=tid))
    if not attempts:
        return {"lines": [], "offset": offset, "live": False}
    att = attempts[-1]
    live = att.get("status") in ("running", "starting", "queued")
    lines, new_offset = agent.stream_events(Path(home) / "runs" / att["id"], offset)
    return {"lines": lines, "offset": new_offset, "live": live}


def agent_argv(body: dict, home: Path | None = None) -> list[str]:
    """Validate the /api/agent request and build the `chorastra agente` argv."""
    if not isinstance(body, dict):
        raise ValueError(messages.text("err_expect_object"))
    raw_folder = body.get("folder")
    folder_s = raw_folder.strip() if isinstance(raw_folder, str) else ""
    if not folder_s or "\x00" in folder_s:
        raise ValueError(messages.text("err_folder_invalid"))
    folder_p = Path(folder_s)
    if not folder_p.exists() or not folder_p.is_dir():
        raise ValueError(messages.text("err_folder_missing"))

    raw_task = body.get("task")
    task = raw_task.strip() if isinstance(raw_task, str) else ""
    if not task or len(task) > 20000 or "\x00" in task:
        raise ValueError(messages.text("err_task_text"))

    prov = body.get("provider")
    allowed_provs = set(AGENT_PROVIDERS)
    if home is not None:
        from . import adapters as ad
        from .policy import load_config
        allowed_provs |= {name for name, item in ad.registry(load_config(home)).items() if not item.commercial}
    if prov not in allowed_provs:
        raise ValueError(messages.text("err_agent_provider"))

    data = "personal" if ("data" not in body or body.get("data") is None) else body.get("data")
    if data not in DATA_CLASSES:
        raise ValueError(messages.text("err_data_class"))

    effort = "" if ("effort" not in body or body.get("effort") is None) else body.get("effort")
    if effort not in AGENT_EFFORTS:
        raise ValueError(messages.text("err_effort_choice"))

    argv = [
        sys.executable, "-B", "-m", "chorastra", "agent",
        "-p", prov,
        "--data", data,
    ]
    if effort:
        argv += ["--effort", effort]
    return argv + ["--", str(folder_p.resolve()), task]


def post_apply(store, tid: str, selection) -> dict:
    """Validate the selection, apply changes to the real folder, and record the result."""
    info = _info_or_404(store, tid)
    if not isinstance(selection, dict):
        raise ValueError(messages.text("err_selection"))
    clean_sel: dict[str, list[int] | None] = {}
    for path, sel in selection.items():
        if not isinstance(path, str) or not path:
            raise ValueError(messages.text("err_selection_entry"))
        if sel is None:
            clean_sel[path] = None
        elif isinstance(sel, list) and all(isinstance(x, int) and not isinstance(x, bool) and x >= 0 for x in sel):
            clean_sel[path] = sel
        else:
            raise ValueError(messages.text("err_selection_hunks", path=path))
    task, _ = store.task(tid)
    meta = json.loads((task or {}).get("meta") or "{}")
    project = meta.get("project") or meta.get("proyecto") or "general"
    scope = agent._effective_scope(store.path.parent, project, task_meta=meta)
    violations = workcopy.check_scope(list(clean_sel), scope["allow"], scope["deny"])
    blocked = {v["path"]: v for v in violations}
    allowed_sel = {p: s for p, s in clean_sel.items() if p not in blocked}
    cp_dir = workcopy.new_checkpoint_dir(store.path.parent, tid)[1] if allowed_sel else None
    res = workcopy.apply(info, allowed_sel, checkpoint_dir=cp_dir) if allowed_sel else {
        "applied": [], "conflicts": [], "plus": 0, "minus": 0,
    }
    for v in violations:
        res["conflicts"].append({"path": v["path"], "reason": agent._scope_violation_text(v, None)})
    if violations:
        res["partial"] = True
    if res["applied"]:
        store.set_meta(tid, "agent.applied", applied=res, undone=None)      # same shape as `chorastra apply`
        permissions.record(store, tid, "aplicar", "ui", archivos=res["applied"])
        from .brief_cli import al_terminar
        al_terminar(store, store.path.parent, tid)
    return res


def get_undo_preview(store, home: Path, tid: str) -> dict:
    """Preview reverting the latest saved apply checkpoint for `tid` without modifying files."""
    if not isinstance(tid, str) or not tid.strip():
        raise LookupError(messages.text("err_task_missing"))
    try:
        tid_res, info, cp_rel = agent._undo_target(store, home, tid)
    except PolicyError as exc:
        raise LookupError(str(exc)) from exc
    preview = workcopy.preview_undo(info, home, cp_rel)
    preview["task"] = tid_res
    return preview


def post_undo(store, home: Path, tid: str) -> dict:
    """Revert the latest saved apply checkpoint for `tid` while preserving user modifications."""
    if not isinstance(tid, str) or not tid.strip():
        raise LookupError(messages.text("err_task_missing"))
    try:
        tid_res, info, cp_rel = agent._undo_target(store, home, tid)
    except PolicyError as exc:
        raise LookupError(str(exc)) from exc
    res = workcopy.undo_apply(info, home, cp_rel)
    store.set_meta(tid_res, "agent.undone", undone=res)
    permissions.record(store, tid_res, "deshacer", "ui", archivos=res["reverted"])
    if res.get("undone") or res.get("reverted"):
        from .brief_cli import quitar_hecho_tarea
        quitar_hecho_tarea(store, home, tid_res)
    return {"task": tid_res, **res}


def post_discard(store, tid: str) -> dict:
    """Remove an agent task's working copy and record the discard."""
    info = _info_or_404(store, tid)
    workcopy.discard(info, home=store.path.parent)
    store.set_meta(tid, "agent.discarded", discarded=True)
    permissions.record(store, tid, "descartar", "ui")
    return {"discarded": True, "task": tid}


def approve_plan_argv(body: dict) -> list[str]:
    """Run `chorastra approve-plan` as a child process: execution takes minutes and must not block the request."""
    tid = body.get("task") if isinstance(body, dict) else None
    if not isinstance(tid, str) or not tid.startswith("T-") or len(tid) > 64:
        raise ValueError(messages.text("err_task"))
    argv = [sys.executable, "-B", "-m", "chorastra", "approve-plan", tid]
    return argv + (["--confirm-spend"] if body.get("confirmo_gasto") is True else [])
