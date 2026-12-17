"""V5b (note 89): chat branches to edit, retry, and fork, without copying or rewriting history.

A branch is a new session of the same project that inherits turns from its parent up to a point (`upto`, the
`created_at` of the last inherited turn, inclusive). Inherited turns are not duplicated: `sessions.turns` reads them
from the parent and prepends them, so the layered package, export, and view see the whole conversation.
History is append-only (D31): editing or retrying turn N creates a branch up to N-1 and sends the new message
there; the original session remains intact. All local, 0 tokens.
"""
from __future__ import annotations

import re
import time

from .policy import PolicyError

MAX_DEPTH = 20          # chain of branches of branches; beyond this it stops (protects against cycles in a tampered database)


def migrate(c) -> None:
    c.execute("""CREATE TABLE IF NOT EXISTS session_fork (
        project TEXT NOT NULL, session TEXT NOT NULL, parent TEXT NOT NULL, upto REAL NOT NULL,
        from_task TEXT, include INTEGER NOT NULL, created_at REAL NOT NULL,
        PRIMARY KEY(project, session))""")


def origen(store, project: str, session: str) -> dict | None:
    rows = store.query("SELECT parent, upto, from_task, include FROM session_fork WHERE project=? AND session=?",
                       (project, session))
    return rows[0] if rows else None


def ramas_de(store, project: str) -> list[dict]:
    return store.query("SELECT session, parent, upto, from_task, include, created_at FROM session_fork "
                       "WHERE project=? ORDER BY created_at", (project,))


def _nombre_libre(store, project: str, session: str) -> str:
    base = re.sub(r"(-r\d+)+$", "", session)[:50] or session[:50]     # branches of branches: s-r2, s-r3…
    usados = {r["s"] for r in store.query(
        "SELECT json_extract(meta,'$.session') s FROM tasks WHERE json_extract(meta,'$.project')=?", (project,))}
    usados |= {r["session"] for r in store.query("SELECT session FROM session_fork WHERE project=?", (project,))}
    n = 2
    while f"{base}-r{n}" in usados:
        n += 1
    return f"{base}-r{n}"


def bifurcar(store, project: str, session: str, task_id: str, incluir: bool) -> dict:
    """Creates a branch of `session` at turn `task_id`: with `incluir`, it inherits it (fork and continue from there);
    without it, it inherits only the previous ones (edit or retry that turn). Returns the new session and its title."""
    from . import proyectos
    from .sessions import turns, valid
    if not (valid(project) and valid(session)):
        raise PolicyError("Proyecto o sesión inválidos.")
    if not isinstance(task_id, str) or not task_id.startswith("T-") or len(task_id) > 40:
        raise PolicyError("Tarea inválida.")
    linea = turns(store, project, session)
    idx = next((i for i, t in enumerate(linea) if t["id"] == task_id), None)
    if idx is None:
        raise PolicyError(f"{task_id} no es un turno de {project}/{session}.")
    previos = linea[: idx + 1] if incluir else linea[:idx]
    upto = previos[-1]["created_at"] if previos else 0.0
    nueva = _nombre_libre(store, project, session)
    with store.tx() as c:
        c.execute("INSERT INTO session_fork (project, session, parent, upto, from_task, include, created_at) "
                  "VALUES (?,?,?,?,?,?,?)", (project, nueva, session, upto, task_id, int(bool(incluir)), time.time()))
        store.event(c, "chat.rama", task_id, project=project, session=nueva, parent=session,
                    include=bool(incluir), heredados=len(previos))
    madre = (proyectos.meta_sesiones(store).get((project, session)) or {}).get("title") or session
    madre = re.sub(r"( · rama \d+)+$", "", madre)          # branch of branch: «Caché · rama 3», not «· rama 2 · rama 3»
    titulo = f"{madre[:64]} · rama {nueva.rsplit('-r', 1)[1]}"
    proyectos.renombrar(store, project, nueva, titulo)
    return {"project": project, "session": nueva, "parent": session, "title": titulo, "heredados": len(previos)}


def heredados(store, project: str, session: str, propios_fn, depth: int = 0) -> list[dict]:
    """Turns from the parent (and its ancestors) up to `upto`, tagged with the session they come from."""
    o = origen(store, project, session)
    if not o or depth >= MAX_DEPTH:
        return []
    madre = heredados(store, project, o["parent"], propios_fn, depth + 1) + propios_fn(o["parent"])
    out = []
    for t in madre:
        if t["created_at"] <= o["upto"]:
            out.append({**t, "from_session": t.get("from_session") or o["parent"]})
    return out
