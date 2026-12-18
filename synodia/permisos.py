"""Project permissions (V2, note 90): mode -> official flags per client, commercial spend threshold, and log
of each human approval (`approval.*` events). Zero tokens. Implemented by agy from spec V2a."""

from __future__ import annotations

import json
import os
from pathlib import Path
import re
import tempfile
import time

from . import messages
from .policy import PolicyError

MODES = ("preguntar", "lectura", "edicion", "plan")
DEFAULT_MODE = "preguntar"
DEFAULT_UMBRAL_TOKENS = 50000
CLAUDE_TOOLS = ("Read", "Glob", "Grep", "Edit", "Write")
APPROVAL_ACTIONS = frozenset({"aplicar", "descartar", "plan", "gasto"})
APPROVAL_VIAS = frozenset({"cli", "ui"})

_PROJECT_RE = re.compile(r"[\w.-]{1,40}")

_CLAUDE_MODE_SPECS = {
    "plan": ("plan", ("Read", "Glob", "Grep")),
    "preguntar": ("plan", ("Read", "Glob", "Grep")),
    "lectura": ("default", ("Read", "Glob", "Grep")),
    "edicion": ("acceptEdits", ("Read", "Edit", "Write", "Glob", "Grep")),
}

_AGY_MODE_FLAGS = {
    "plan": ["--mode", "plan"],
    "preguntar": ["--mode", "plan"],
    "lectura": ["--mode", "plan"],
    "edicion": ["--mode", "accept-edits"],
}


def _config_path(home: str | Path) -> Path:
    return Path(home) / "permisos.json"


def _validate_project(proyecto: str) -> str:
    if not isinstance(proyecto, str) or not _PROJECT_RE.fullmatch(proyecto):
        raise PolicyError(f"Proyecto inválido: {proyecto!r}")
    return proyecto


def _validate_tools(herramientas) -> list[str] | None:
    if herramientas is None:
        return None
    if isinstance(herramientas, str) or not isinstance(herramientas, (list, tuple, set)):
        raise PolicyError("herramientas debe ser una lista de herramientas o None")
    tools = list(herramientas)
    invalid = [t for t in tools if not isinstance(t, str) or t not in CLAUDE_TOOLS]
    if invalid:
        raise PolicyError(f"Herramientas desconocidas: {', '.join(map(repr, invalid))}")
    return tools


def _default_entry() -> dict:
    return {
        "modo": DEFAULT_MODE,
        "herramientas": None,
        "umbral_tokens": DEFAULT_UMBRAL_TOKENS,
    }


def load(home: str | Path) -> dict:
    """Loads the full permissions map from <home>/permisos.json."""
    path = _config_path(home)
    if not path.exists():
        return {}
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        raise PolicyError(f"No se pudo leer {path}: {exc}") from exc
    if not isinstance(data, dict):
        raise PolicyError(f"Formato inválido en {path}: se esperaba un objeto JSON")
    return data


def get(home: str | Path, proyecto: str) -> dict:
    """Returns the effective project configuration with default values."""
    _validate_project(proyecto)
    raw = load(home).get(proyecto)
    entry = _default_entry()
    if isinstance(raw, dict):
        for key in ("modo", "herramientas", "umbral_tokens", "pruebas", "pruebas_timeout_s"):
            if key in raw:
                val = raw[key]
                entry[key] = list(val) if key == "herramientas" and isinstance(val, list) else val
    return entry


def set_(home: str | Path, proyecto: str, **cambios) -> dict:
    """Validates and atomically persists permission changes for a project."""
    _validate_project(proyecto)
    unknown = set(cambios) - {"modo", "herramientas", "umbral_tokens", "pruebas", "pruebas_timeout_s"}
    if unknown:
        raise PolicyError(f"Campos de configuración desconocidos: {sorted(unknown)}")

    home_dir = Path(home)
    data = load(home_dir)
    entry = get(home_dir, proyecto)

    if "modo" in cambios:
        modo = cambios["modo"]
        if not isinstance(modo, str) or modo not in MODES:
            raise PolicyError(f"Modo inválido: {modo!r}")
        entry["modo"] = modo
    if "herramientas" in cambios:
        entry["herramientas"] = _validate_tools(cambios["herramientas"])
    if "umbral_tokens" in cambios:
        umbral = cambios["umbral_tokens"]
        if umbral is not None and (isinstance(umbral, bool) or not isinstance(umbral, int) or umbral < 0):
            raise PolicyError(f"umbral_tokens inválido: {umbral!r}")
        entry["umbral_tokens"] = umbral
    if "pruebas" in cambios or "pruebas_timeout_s" in cambios:
        from . import pruebas
        argv = cambios.get("pruebas", entry.get("pruebas"))
        timeout = cambios.get("pruebas_timeout_s", entry.get("pruebas_timeout_s", pruebas.TIMEOUT))
        pruebas.validate(argv, timeout)
        entry.update(pruebas=argv, pruebas_timeout_s=timeout)

    data[proyecto] = entry
    home_dir.mkdir(parents=True, exist_ok=True)
    target = _config_path(home_dir)
    fd, tmp_name = tempfile.mkstemp(prefix=".permisos.", suffix=".tmp", dir=str(home_dir))
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            json.dump(data, fh, indent=2, ensure_ascii=False)
            fh.write("\n")
            fh.flush()
            os.fsync(fh.fileno())
        os.replace(tmp_name, target)
    except Exception:
        if os.path.exists(tmp_name):
            os.unlink(tmp_name)
        raise
    return dict(entry)


def flags(provider: str, modo: str, herramientas=None) -> list[str]:
    """Returns the official permission flags for the given provider and mode."""
    if not isinstance(modo, str) or modo not in MODES:
        raise PolicyError(f"Modo inválido: {modo!r}")

    if provider == "claude":
        perm_mode, allowed_tools = _CLAUDE_MODE_SPECS[modo]
        if herramientas is not None:
            if isinstance(herramientas, str) or not isinstance(herramientas, (list, tuple, set)):
                raise PolicyError("herramientas debe ser una colección de nombres o None")
            requested = set(herramientas)
            tools = [t for t in allowed_tools if t in requested]
            if not tools:
                raise PolicyError(f"La intersección de herramientas para el modo {modo!r} quedó vacía")
        else:
            tools = list(allowed_tools)
        return ["--permission-mode", perm_mode, "--tools", ",".join(tools)]

    if provider == "agy":
        return list(_AGY_MODE_FLAGS[modo])

    if provider == "codex":
        if herramientas is not None and writes(modo):
            raise PolicyError("Codex no permite limitar las herramientas de edición una a una. Usa los permisos predeterminados o elige otro agente.")
        if not writes(modo):
            return ["--sandbox", "read-only"]
        return ["--sandbox", "workspace-write", "-c", "sandbox_workspace_write.exclude_tmpdir_env_var=true",
                "-c", "sandbox_workspace_write.exclude_slash_tmp=true", "-c", "sandbox_workspace_write.network_access=false"]

    raise PolicyError(f"Proveedor no soportado para permisos: {provider!r}")


def writes(modo: str) -> bool:
    """Indicates whether the mode allows direct writes in the workspace."""
    return modo == "edicion"


def check_spend(estimate: dict, umbral: int | None, confirmado: bool) -> None:
    """Requires explicit confirmation if commercial usage exceeds the threshold or has no measurement."""
    if not estimate.get("commercial") or umbral is None:
        return
    total = estimate.get("total")          # consumo.estimate: None if the client still has no measured fixed cost

    if not confirmado and (total is None or total > umbral):
        previsto = messages.text("perm_err_spend_unmeasured") if total is None else str(total)
        raise PolicyError(messages.text("perm_err_spend", estimated=previsto, threshold=umbral))


def record(store, tid: str, accion: str, via: str, **detalle) -> None:
    """Records a human approval decision in meta and in the event log."""
    if accion not in APPROVAL_ACTIONS:
        raise PolicyError(f"Acción de aprobación inválida: {accion!r}")
    if via not in APPROVAL_VIAS:
        raise PolicyError(f"Vía de aprobación inválida: {via!r}")
    store.set_meta(
        tid,
        f"approval.{accion}",
        approval={"accion": accion, "via": via, "ts": time.time(), **detalle},
    )


def listar(store, dias: int | float = 7) -> list[dict]:
    """Lists approvals recorded in the last `dias`, from newest to oldest."""
    if isinstance(dias, bool) or dias < 0:
        raise PolicyError(f"Rango de días inválido: {dias!r}")
    cutoff = time.time() - dias * 86400
    rows = store.query(
        "SELECT seq, ts, task_id, type, data FROM events "
        "WHERE type LIKE 'approval.%' AND ts >= ? "
        "ORDER BY ts DESC, seq DESC",
        (cutoff,),
    )
    resultado = []
    for row in rows:
        raw_data = row.get("data")
        payload = json.loads(raw_data) if isinstance(raw_data, str) else (raw_data or {})
        approval = payload.get("approval") if isinstance(payload.get("approval"), dict) else payload
        item = dict(approval)
        item["seq"] = row["seq"]
        item["task_id"] = row["task_id"]
        item["type"] = row["type"]
        item["ts"] = approval.get("ts", row["ts"])
        item["accion"] = approval.get("accion") or str(row["type"]).removeprefix("approval.")
        item["via"] = approval.get("via", "")
        resultado.append(item)
    return resultado


def render(filas: list[dict], cfg=None) -> str:
    """Formats approval rows into a compact table."""
    if not filas:
        return messages.text("perm_no_approvals", cfg)

    headers = (
        messages.text("perm_col_date", cfg),
        messages.text("perm_col_task", cfg),
        messages.text("perm_col_action", cfg),
        messages.text("perm_col_via", cfg),
        messages.text("perm_col_detail", cfg),
    )
    rows_fmt: list[tuple[str, str, str, str, str]] = []
    reserved = {"seq", "task_id", "type", "ts", "accion", "via"}
    for fila in filas:
        ts_val = fila.get("ts")
        fecha = time.strftime("%Y-%m-%d %H:%M:%S", time.localtime(ts_val)) if isinstance(ts_val, (int, float)) else "-"
        extras = [f"{k}={v}" for k, v in fila.items() if k not in reserved]
        rows_fmt.append((
            fecha,
            str(fila.get("task_id", "")),
            str(fila.get("accion", "")),
            str(fila.get("via", "")),
            ", ".join(extras) if extras else "-",
        ))

    widths = [max(len(h), *(len(r[i]) for r in rows_fmt)) for i, h in enumerate(headers)]
    fmt_row = lambda cols: "  ".join(val.ljust(widths[i]) for i, val in enumerate(cols)).rstrip()
    sep = "  ".join("-" * w for w in widths)
    lines = [fmt_row(headers), sep, *(fmt_row(r) for r in rows_fmt)]
    return "\n".join(lines)
