"""Backend de revisión de cambios y lanzamiento de agentes para la interfaz web (V1)."""
from __future__ import annotations

import json
import sys
from pathlib import Path
from pathlib import PurePosixPath

from . import agent, permisos, workcopy
from .policy import DATA_CLASSES, PolicyError

AGENT_PROVIDERS = tuple(agent.AGENTS)
AGENT_EFFORTS = ("", "low", "medium", "high")


def _info_or_404(store, tid: str) -> dict:
    if not isinstance(tid, str) or not tid.strip():
        raise LookupError("Tarea no encontrada.")
    try:
        return agent.info_of(store, tid)
    except PolicyError as e:
        raise LookupError(str(e)) from e


def get_changes(store, tid: str) -> dict:
    """Devuelve metadatos de la copia de trabajo y los cambios respecto a la base."""
    info = _info_or_404(store, tid)
    task, _ = store.task(tid)
    meta = json.loads((task or {}).get("meta") or "{}")
    discarded = bool(meta.get("discarded"))
    work = Path(info["work"])
    files = [] if (discarded or not work.exists()) else workcopy.changes(info)
    return {
        "task": tid,
        "mode": info.get("mode", ""),
        "folder": info.get("folder", ""),
        "dirty": list(info.get("dirty") or []),
        "applied": meta.get("applied"),
        "discarded": discarded,
        "pruebas": meta.get("pruebas"),
        "objective": (task or {}).get("objective"),
        "commit": meta.get("commit"),
        "files": files,
    }


def own_python_changes(data: dict, root: Path) -> bool:
    if not data.get("folder") or Path(data["folder"]).resolve() != root.resolve():
        return False
    return any(Path(name).suffix == ".py" and PurePosixPath(name).parts[:1] == ("synodia",)
               for name in (data.get("applied") or {}).get("applied", []))


def restart_check(store, home: Path, root: Path, tid: str, force: bool) -> dict:
    from . import pruebas
    data = get_changes(store, tid)
    if not own_python_changes(data, root):
        raise PolicyError("La tarea no aplicó cambios Python en esta instalación de Synodia.")
    if store.query("SELECT id FROM attempts WHERE status IN ('starting', 'running') LIMIT 1"):
        raise PolicyError("Espera a que terminen los intentos en curso.")
    if force:
        previous = (data.get("pruebas") or {}).get("real")
        if previous is None or previous["rc"] == 0:
            raise PolicyError("Primero prueba la carpeta real.")
    else:
        result = pruebas.task_tests(store, home, tid, "real")
        if not result.get("resultado"):
            return {"restart": False, "error": "Configura o confirma el comando con Probar carpeta real."}
        if result["resultado"]["rc"] != 0:
            return {"restart": False, "force_allowed": True, "error": "Las pruebas fallaron. Synodia sigue abierta.",
                    "resultado": result["resultado"]}
    return {"restart": True}


def get_stream(store, home: Path, tid: str, offset: int) -> dict:
    """Lee líneas nuevas del stream de eventos del intento de agente y reporta si sigue vivo."""
    if isinstance(offset, bool) or not isinstance(offset, int) or offset < 0:
        raise ValueError("offset inválido")
    if not isinstance(tid, str) or not tid.strip():
        raise LookupError("Tarea no encontrada.")
    task, attempts = store.task(tid)
    if not task or task.get("kind") != "agent":
        raise LookupError(f"La tarea {tid} no corresponde a un agente.")
    if not attempts:
        return {"lines": [], "offset": offset, "live": False}
    att = attempts[-1]
    live = att.get("status") in ("running", "starting", "queued")
    lines, new_offset = agent.stream_events(Path(home) / "runs" / att["id"], offset)
    return {"lines": lines, "offset": new_offset, "live": live}


def agent_argv(body: dict, home: Path | None = None) -> list[str]:
    """Valida la petición de /api/agent y construye el argv de `synodia agente`."""
    if not isinstance(body, dict):
        raise ValueError("se espera un objeto JSON")
    raw_folder = body.get("folder")
    folder_s = raw_folder.strip() if isinstance(raw_folder, str) else ""
    if not folder_s or "\x00" in folder_s:
        raise ValueError("carpeta inválida")
    folder_p = Path(folder_s)
    if not folder_p.exists() or not folder_p.is_dir():
        raise ValueError("carpeta inexistente")

    raw_task = body.get("task")
    task = raw_task.strip() if isinstance(raw_task, str) else ""
    if not task or len(task) > 20000 or "\x00" in task:
        raise ValueError("tarea vacía o demasiado larga")

    prov = body.get("provider")
    if prov not in AGENT_PROVIDERS:
        raise ValueError("proveedor inválido (se espera claude, agy o codex)")

    data = "personal" if ("data" not in body or body.get("data") is None) else body.get("data")
    if data not in DATA_CLASSES:
        raise ValueError("clase de datos inválida")

    effort = "" if ("effort" not in body or body.get("effort") is None) else body.get("effort")
    if effort not in AGENT_EFFORTS:
        raise ValueError("esfuerzo inválido")

    argv = [
        sys.executable, "-B", "-m", "synodia", "agente",
        str(folder_p.resolve()), task,
        "-p", prov,
        "--data", data,
    ]
    if effort:
        argv += ["--effort", effort]
    return argv


def post_apply(store, tid: str, selection) -> dict:
    """Valida la selección, aplica los cambios a la carpeta real y registra el resultado."""
    info = _info_or_404(store, tid)
    if not isinstance(selection, dict):
        raise ValueError("selección inválida")
    clean_sel: dict[str, list[int] | None] = {}
    for path, sel in selection.items():
        if not isinstance(path, str) or not path:
            raise ValueError("ruta inválida en selección")
        if sel is None:
            clean_sel[path] = None
        elif isinstance(sel, list) and all(isinstance(x, int) and not isinstance(x, bool) and x >= 0 for x in sel):
            clean_sel[path] = sel
        else:
            raise ValueError(f"bloques inválidos para {path!r}")
    res = workcopy.apply(info, clean_sel)
    store.set_meta(tid, "agent.applied", applied=res)      # misma forma que `synodia aplicar`
    permisos.record(store, tid, "aplicar", "ui", archivos=res["applied"])
    return res


def post_discard(store, tid: str) -> dict:
    """Elimina la copia de trabajo de una tarea de agente y registra el descarte."""
    info = _info_or_404(store, tid)
    workcopy.discard(info)
    store.set_meta(tid, "agent.discarded", discarded=True)
    permisos.record(store, tid, "descartar", "ui")
    return {"discarded": True, "task": tid}


def approve_plan_argv(body: dict) -> list[str]:
    """`synodia aprobar-plan` como proceso hijo: la ejecución dura minutos y no debe bloquear la petición."""
    tid = body.get("task") if isinstance(body, dict) else None
    if not isinstance(tid, str) or not tid.startswith("T-") or len(tid) > 64:
        raise ValueError("tarea inválida")
    argv = [sys.executable, "-B", "-m", "synodia", "aprobar-plan", tid]
    return argv + (["--confirmo-gasto"] if body.get("confirmo_gasto") is True else [])
