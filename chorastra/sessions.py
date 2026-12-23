"""Projects and sessions: group requests as a conversation without resending the full history.

Each task carries meta.project and meta.session. The full history stays local; when continuing a session,
the layered package (`layers.py`) is attached: project memory, summary made by a local model, literal
turns, and older retrieved turns. What is attached, layer by layer, is recorded on the task for measurement.
"""
from __future__ import annotations

import json
import re
import subprocess

from . import messages

NAME_RE = re.compile(r"^[\w][\w .:-]{0,59}$", re.UNICODE)


def valid(name: str | None) -> bool:
    return bool(name) and bool(NAME_RE.match(name))


def answer_of(store, task_id: str) -> tuple[str | None, str | None]:
    """Effective answer: that of the single succeeded attempt; in council, the first succeeded by arrival order."""
    rows = store.query("SELECT provider, output FROM attempts WHERE task_id=? AND status='succeeded' AND "
                       "superseded_by IS NULL ORDER BY ended_at", (task_id,))
    return (rows[0]["provider"], rows[0]["output"] or "") if rows else (None, None)


def turns(store, project: str, session: str) -> list[dict]:
    """Session turns in order. If it is a branch, prepends those inherited from its parent with `from_session`."""
    from .branches import heredados

    def propios(s):
        return store.query("SELECT id, kind, status, objective, meta, created_at FROM tasks WHERE "
                           "json_extract(meta,'$.project')=? AND json_extract(meta,'$.session')=? ORDER BY created_at",
                           (project, s))
    return heredados(store, project, session, propios) + propios(session)


def auto_title(message: str) -> str:
    """Name a chat after its first message: the opening line without list marks, cut at a word."""
    line = next((" ".join(ln.split()) for ln in (message or "").splitlines() if ln.strip()), "").lstrip("#*-> ")
    return line if len(line) <= 60 else line[:60].rsplit(" ", 1)[0].rstrip(",.;:") + "…"


def listing(store) -> list[dict]:
    """Projects with their sessions, most recent first, with the brief history of each."""
    rows = store.query(
        "SELECT json_extract(meta,'$.project') project, json_extract(meta,'$.session') session, count(*) n, "
        "min(created_at) first, max(created_at) last FROM tasks WHERE json_extract(meta,'$.session') IS NOT NULL "
        "GROUP BY project, session ORDER BY last DESC")
    for r in rows:
        objs = store.query("SELECT objective, status FROM tasks WHERE json_extract(meta,'$.project')=? AND "
                           "json_extract(meta,'$.session')=? ORDER BY created_at", (r["project"], r["session"]))
        r["title"] = auto_title(objs[0]["objective"]) if objs else r["session"]
        r["recent"] = [{"objective": o["objective"][:80], "status": o["status"]} for o in reversed(objs[-3:])]
    vistos = {(r["project"], r["session"]) for r in rows}
    for f in store.query("SELECT project, session, parent, created_at FROM session_fork ORDER BY created_at DESC"):
        if (f["project"], f["session"]) not in vistos:       # newly created branch, still without its own turns
            rows.insert(0, {"project": f["project"], "session": f["session"], "n": 0, "first": f["created_at"],
                            "last": f["created_at"], "title": f["session"], "recent": []})
    parents = {(f["project"], f["session"]): f["parent"] for f in store.query("SELECT project, session, parent FROM session_fork")}
    for r in rows:
        r["parent"] = parents.get((r["project"], r["session"]))
    return rows


# --- Layered memory --------------------------------------------------------------------------------------------
RESUMIDOR_RULE = (
    "Update the working conversation summary in its primary language. Use short bullets and at most "
    "{max} characters. Include decisions, verified facts, file and function names, numbers, and open items. "
    "Use only the supplied turns and previous summary. Return only the updated summary.\n\n"
    "Previous summary:\n{previo}\n\nNew turns:\n{turnos}"
)


def turnos_capas(store, project: str, session: str) -> list[dict]:
    """Useful session turns (excluding rejected and failed), complete, in order: the entire local history."""
    from .policy import DATA_CLASSES

    out = []
    for t in turns(store, project, session):
        meta = json.loads(t["meta"] or "{}")
        if meta.get("verdict") == "rechazada" or t["status"] not in ("completed", "partial"):
            continue
        prov, ans = answer_of(store, t["id"])
        if ans is not None:
            data = meta.get("data", "personal")
            out.append({"id": t["id"], "q": t["objective"], "a": ans.strip(), "prov": prov or "",
                        "data": data if data in DATA_CLASSES else "work"})
    return out


def resumidor_local(adapter, timeout_s: float = 180):
    """Summarizer using a local model (0 commercial tokens). If it fails, capas uses the extractive one and records it."""
    if adapter.commercial:
        raise ValueError(messages.text("err_chat_summary_local"))

    def resumir(previo: str, turnos: list[dict], max_chars: int) -> tuple[str, str]:
        cuerpo = "\n\n".join(f"User: {t['q'][:2000]}\nAssistant: {t['a'][:4000]}" for t in turnos)
        sp = adapter.spec(RESUMIDOR_RULE.format(max=max_chars, previo=previo or "(empty)", turnos=cuerpo), None)
        r = subprocess.run(sp.argv, input=sp.stdin, capture_output=True, text=True, encoding="utf-8",
                           errors="replace", env=sp.env, timeout=timeout_s)
        res = adapter.parse(r.stdout, r.stderr, r.returncode)
        if not res.ok:
            raise RuntimeError(f"{adapter.name}: {res.error_class} {str(res.error)[:200]}")
        texto = re.sub(r"<think>.*?</think>", "", res.output, flags=re.S).strip()
        return texto, f"local:{adapter.name}"
    return resumir


NOTAS_CHARS = 1500     # open project notes (objective, rules, blockers, next actions)


def memoria_partes(home, project: str, store=None, pregunta: str = "") -> dict[str, str]:
    """Return stable project context split into `instructions`, `brief`, and `memory` (open notes)."""
    from .projects import leer_instrucciones
    from .brief import leer as leer_ficha
    inst = leer_instrucciones(home, project).strip()
    fic = leer_ficha(home, project).strip()
    notes_txt = ""
    if store is not None:
        from .memory import brief
        from . import permissions
        try:
            proj_budget = permissions.get(home, project).get("memory_budget") or NOTAS_CHARS
        except Exception:
            proj_budget = NOTAS_CHARS
        b = brief(store, project, pregunta or None, int(proj_budget))
        if b["included"] and b["text"].strip():
            notes_txt = b["text"].strip()
    return {
        "instructions": f"### Project instructions\n{inst}" if inst else "",
        "brief": f"### Project brief (current state)\n{fic}" if fic else "",
        "memory": f"### Project notes\n{notes_txt}" if notes_txt else "",
    }


def memoria_proyecto(home, project: str, store=None, pregunta: str = "", *, exclude=()) -> str:
    """Stable project layer: instructions + live brief + open notes. Goes first in the package, alike
    in Chat, Plan, and Agent, so any project chat knows what was decided in the others. No models."""
    excluded = set(exclude or ())
    parts_map = memoria_partes(home, project, store, pregunta)
    partes = []
    if parts_map["instructions"] and "instructions" not in excluded:
        partes.append(parts_map["instructions"])
    if "memory" not in excluded:
        if parts_map["brief"]:
            partes.append(parts_map["brief"])
        if parts_map["memory"]:
            partes.append(parts_map["memory"])
    return "\n\n".join(partes)


def paquete_sesion(store, cfg: dict, home, project: str, session: str, pregunta: str,
                   presupuesto: str | None = None, *, en_seco: bool = False,
                   exclude=()) -> dict:
    from .layers import paquete
    from .chat_compaction import active, sizes

    turns = turnos_capas(store, project, session)
    budget = presupuesto or cfg.get("session_budget", "normal")
    memory = memoria_proyecto(home, project, store, pregunta, exclude=exclude)
    compacted = active(store, project, session, turns)
    pack = paquete(store, project, session, pregunta, turns, budget, memory,
                   en_seco=en_seco, compaction=compacted)
    if compacted:
        original = paquete(store, project, session, pregunta, turns, budget, en_seco=True)
        pack["compaction"] = sizes(original, pack)
        pack["compaction_data"] = sorted({turn["data"] for turn in turns})
    return pack
