"""Migrate saved agent and plan metadata while keeping legacy fields readable."""
from __future__ import annotations

from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
import tempfile

_TASK_METADATA_VERSION = 1
_AGENT_MODES = {"preguntar": "ask", "lectura": "read", "edicion": "edit", "plan": "plan"}
_LEGACY_MODES = {canonical: old for old, canonical in _AGENT_MODES.items()}


def canonical_agent_mode(mode: str) -> str:
    return _AGENT_MODES.get(mode, mode)


def legacy_agent_mode(meta: dict) -> str:
    """Return the mode expected by the permission policy's existing adapters."""
    legacy = meta.get("modo")
    if isinstance(legacy, str) and legacy in _AGENT_MODES:
        return legacy
    mode = meta.get("mode")
    return _LEGACY_MODES.get(mode, "edicion") if isinstance(mode, str) else "edicion"


def _backup_database(path: Path) -> None:
    backup = path.with_name(path.name + ".before-task-metadata")
    descriptor, temp_name = tempfile.mkstemp(prefix=".task-metadata-", dir=path.parent)
    os.close(descriptor)
    temporary = Path(temp_name)
    try:
        with (
            closing(sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)) as source,
            closing(sqlite3.connect(temporary)) as target,
        ):
            source.backup(target)
            target.execute("PRAGMA journal_mode=DELETE")
        temporary.replace(backup)
    finally:
        temporary.unlink(missing_ok=True)


def canonical_plan(plan: dict) -> dict:
    """Give saved plan steps English keys while preserving the original plan."""
    old_steps = plan.get("pasos")
    if "steps" in plan or not isinstance(old_steps, list):
        return plan
    mapping = {
        "n": "number",
        "ejecutor": "executor",
        "ejecutor_asignado": "executor_assigned",
        "tipo": "type",
        "tarea": "task",
        "valido": "valid",
        "motivo": "reason",
    }
    if any(not isinstance(step, dict) for step in old_steps):
        return plan
    steps = [{field: step[key] for key, field in mapping.items() if key in step} for step in old_steps]
    return {**plan, "steps": steps}


def _pending_changes(connection):
    for row in connection.execute("SELECT id, kind, meta FROM tasks WHERE kind IN ('agent', 'plan')"):
        try:
            meta = json.loads(row["meta"])
        except (TypeError, ValueError):
            continue
        if not isinstance(meta, dict):
            continue
        if row["kind"] == "plan":
            old_plan = meta.get("plan")
            if isinstance(old_plan, dict):
                plan = canonical_plan(old_plan)
                if plan is not old_plan:
                    yield json.dumps({**meta, "plan": plan}, ensure_ascii=False), row["id"]
            continue
        fields = {}
        project = meta.get("proyecto")
        if "project" not in meta and isinstance(project, str) and project:
            fields["project"] = project
        mode = meta.get("modo")
        if "mode" not in meta and isinstance(mode, str) and mode in _AGENT_MODES:
            fields["mode"] = canonical_agent_mode(mode)
        if fields:
            yield json.dumps({**meta, **fields}, ensure_ascii=False), row["id"]


def migrate_task_metadata(connection, path: Path) -> None:
    if connection.execute("PRAGMA user_version").fetchone()[0] >= _TASK_METADATA_VERSION:
        return
    connection.execute("BEGIN IMMEDIATE")
    try:
        if connection.execute("PRAGMA user_version").fetchone()[0] < _TASK_METADATA_VERSION:
            changes = list(_pending_changes(connection))
            if changes:
                try:
                    _backup_database(path)
                except (OSError, sqlite3.DatabaseError) as error:
                    from . import messages
                    from .policy import PolicyError

                    raise PolicyError(messages.text(
                        "task_metadata_backup_error", home=path.parent, error=error
                    )) from error
                connection.executemany("UPDATE tasks SET meta = ? WHERE id = ?", changes)
            connection.execute(f"PRAGMA user_version = {_TASK_METADATA_VERSION}")
        connection.execute("COMMIT")
    except BaseException:
        connection.execute("ROLLBACK")
        raise
