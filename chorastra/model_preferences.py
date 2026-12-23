"""Persist the explicitly chosen composer models for each project and mode."""
import json

from . import adapters, messages, sessions
from .policy import PolicyError

MODES = {"chat", "council", "audit", "plan", "agente"}
AGENTS = {"agy", "claude", "codex"}
FIELDS = {"providers", "model", "auditor", "auditor_model"}


def get(store, project):
    return {row["mode"]: json.loads(row["selection"]) for row in store.query(
        "SELECT mode, selection FROM project_model_preferences WHERE project = ?", (project,)
    )}


def update(store, cfg, project, mode, selection):
    def invalid():
        return PolicyError(messages.text("model_pref_invalid", cfg))

    if not isinstance(project, str) or not sessions.NAME_RE.fullmatch(project):
        raise invalid()
    if not isinstance(mode, str) or mode not in MODES:
        raise invalid()
    if selection is None:
        with store.tx() as conn:
            conn.execute("DELETE FROM project_model_preferences WHERE project = ? AND mode = ?", (project, mode))
        return

    if not isinstance(selection, dict) or selection.keys() - FIELDS:
        raise invalid()
    registry = adapters.registry(cfg)
    providers = selection.get("providers")
    low, high = (2, 6) if mode == "council" else (1, 6) if mode == "plan" else (1, 3) if mode == "agente" else (1, 1)
    if (not isinstance(providers, list) or not low <= len(providers) <= high
            or any(not isinstance(p, str) or p not in registry for p in providers)
            or len(set(providers)) != len(providers)):
        raise invalid()
    if mode == "agente" and any(p not in AGENTS and registry[p].commercial for p in providers):
        raise invalid()
    model, auditor, audit_model = (selection.get(field, "") for field in ("model", "auditor", "auditor_model"))
    if not all(isinstance(value, str) for value in (model, auditor, audit_model)):
        raise invalid()
    if model and (len(providers) > 1 or mode not in {"chat", "audit", "agente"} or model not in adapters.model_options(registry[providers[0]])):
        raise invalid()
    if mode == "audit":
        if (auditor not in registry or (audit_model and audit_model not in adapters.model_options(registry[auditor]))
                or (auditor == providers[0] and (not model or not audit_model or model == audit_model))):
            raise invalid()
    elif auditor or audit_model:
        raise invalid()

    with store.tx() as conn:
        conn.execute(
            "INSERT INTO project_model_preferences VALUES (?, ?, ?) "
            "ON CONFLICT(project, mode) DO UPDATE SET selection = excluded.selection",
            (project, mode, json.dumps(selection)),
        )
