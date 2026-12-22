"""Swappable orchestrator: per-project roles, fallback chain, and plan. Pure module.

Execution with handoff is in `orquestar.py`.
"""
from __future__ import annotations

from collections.abc import Iterable, Mapping
from datetime import datetime
import json
from pathlib import Path
import re

from .policy import PolicyError, atomic_write_text

DEFECTO: dict[str, list[str]] = {
    "cadena": ["claude", "codex", "agy", "ollama"],
    "ejecutores": ["agy", "ollama"],
}

STEP_TYPES: tuple[str, ...] = ("edit", "text")

PLAN_RULE: str = (
    "Return only a work plan. Do not execute anything, call tools, or run chorastra.\n"
    "Use at most eight steps, one line per step in this exact format:\n"
    "STEP <number> | <executor> | <edit|text> | <self-contained task on one line>\n"
    "Use 'edit' for steps that create, modify, or delete files, and 'text' for explanations, reviews, or summaries.\n"
    "Choose each executor from the available executors below. "
    "Describe the tasks in the language of the objective.\n"
    "You may add a final line in this format:\n"
    "RISKS: <main risks>"
)

_ARCHIVO_ORQ = "orquestacion.json"
_MAX_ELEMENTOS = 8
_RE_PROYECTO = re.compile(r"^[\w][\w .:-]{0,59}$")
_RE_NOMBRE = re.compile(r"^[a-z0-9-]{1,20}$")
_RE_VIÑETA = re.compile(r"^(?:[-*•]\s+)")
_RE_PASO = re.compile(
    r"^(?P<lead_bold>\*\*\s*)?(?:step|paso)\s+(?P<n>\d+)\s*(?P<mid_bold>\*\*)?\s*\|(?P<rest>.*)$",
    re.IGNORECASE,
)
_RE_RIESGOS = re.compile(
    r"^(?P<lead_bold>\*\*\s*)?(?:risks|riesgos)\s*:(?P<mid_bold>\s*\*\*)?\s*(?P<valor>.*)$",
    re.IGNORECASE,
)
_RELEVABLE_STATUS = frozenset({"rate_limited", "timeout"})
# Never include "policy_refusal": a provider's policy/safety refusal must stop the chain.
_RELEVABLE_FAILED_CLASSES = frozenset({"rate_limited", "provider_error", "parse_error", None})


def _validar_proyecto(proyecto: str) -> str:
    if not isinstance(proyecto, str) or not _RE_PROYECTO.fullmatch(proyecto):
        raise PolicyError(f"Invalid project name: {proyecto!r}")
    return proyecto


def _validar_lista(
    valores: Iterable[str],
    campo: str,
    nombres_validos: Iterable[str] | None = None,
) -> list[str]:
    if isinstance(valores, (str, bytes, Mapping)) or not isinstance(valores, (list, tuple)):
        raise PolicyError(f"{campo} must be a list of names")
    lista = list(valores)
    if not lista:
        raise PolicyError(f"{campo} cannot be empty")
    if len(lista) > _MAX_ELEMENTOS:
        raise PolicyError(f"{campo} accepts at most {_MAX_ELEMENTOS} items")

    validos_set = set(nombres_validos) if nombres_validos is not None else None
    vistos: set[str] = set()
    for nombre in lista:
        if not isinstance(nombre, str) or not _RE_NOMBRE.fullmatch(nombre):
            raise PolicyError(f"Invalid name in {campo}: {nombre!r}")
        if nombre in vistos:
            raise PolicyError(f"Duplicate name in {campo}: {nombre!r}")
        if validos_set is not None and nombre not in validos_set:
            raise PolicyError(f"Unknown name in {campo}: {nombre!r}")
        vistos.add(nombre)
    return lista


def _copia_defecto() -> dict[str, list[str]]:
    return {
        "cadena": list(DEFECTO["cadena"]),
        "ejecutores": list(DEFECTO["ejecutores"]),
    }


def load(home: str | Path) -> dict:
    ruta = Path(home) / _ARCHIVO_ORQ
    if not ruta.exists():
        return {}
    try:
        contenido = ruta.read_text(encoding="utf-8")
        data = json.loads(contenido)
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise PolicyError(f"Invalid orquestacion.json: {exc}") from exc
    if not isinstance(data, dict):
        raise PolicyError("orquestacion.json must contain a JSON object at the root")
    return data


def get(home: str | Path, proyecto: str) -> dict[str, list[str]]:
    _validar_proyecto(proyecto)
    data = load(home)
    resultado = _copia_defecto()
    guardado = data.get(proyecto)
    if guardado is None:
        return resultado
    if not isinstance(guardado, dict):
        raise PolicyError(f"Invalid entry for project {proyecto!r} in orquestacion.json")
    if "cadena" in guardado:
        resultado["cadena"] = _validar_lista(guardado["cadena"], "cadena")
    if "ejecutores" in guardado:
        resultado["ejecutores"] = _validar_lista(guardado["ejecutores"], "ejecutores")
    return resultado


def set_(
    home: str | Path,
    proyecto: str,
    cadena: list[str] | None = None,
    ejecutores: list[str] | None = None,
    nombres_validos: Iterable[str] | None = None,
) -> dict[str, list[str]]:
    _validar_proyecto(proyecto)
    home_path = Path(home)
    actual = get(home_path, proyecto)
    nueva_cadena = (
        _validar_lista(cadena, "cadena", nombres_validos)
        if cadena is not None
        else list(actual["cadena"])
    )
    nuevos_ejecutores = (
        _validar_lista(ejecutores, "ejecutores", nombres_validos)
        if ejecutores is not None
        else list(actual["ejecutores"])
    )

    data = load(home_path)
    data[proyecto] = {
        "cadena": nueva_cadena,
        "ejecutores": nuevos_ejecutores,
    }

    payload = json.dumps(data, ensure_ascii=False, indent=2) + "\n"
    atomic_write_text(home_path / _ARCHIVO_ORQ, payload, prefix=".orquestacion.")

    return {
        "cadena": list(nueva_cadena),
        "ejecutores": list(nuevos_ejecutores),
    }


def disponibles(
    cadena: Iterable[str],
    estado: Mapping[str, Mapping[str, object]],
    ahora: float,
    cfg: Mapping[str, object] | None = None,
) -> tuple[list[str], list[tuple[str, str]]]:
    from . import messages
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    usables: list[str] = []
    saltados: list[tuple[str, str]] = []

    for nombre in cadena:
        info = estado.get(nombre)
        if not isinstance(info, Mapping):
            saltados.append((nombre, t("orq_skip_no_status")))
            continue
        if not info.get("instalado", False):
            saltados.append((nombre, t("orq_skip_not_installed")))
            continue
        if not info.get("habilitado", False):
            saltados.append((nombre, t("orq_skip_disabled")))
            continue
        if not info.get("admite_datos", False):
            saltados.append((nombre, t("orq_skip_data")))
            continue
        if info.get("reserva", False):
            saltados.append((nombre, t("orq_skip_reserve")))
            continue
        limitado_hasta = info.get("limitado_hasta")
        if isinstance(limitado_hasta, (int, float)) and limitado_hasta > ahora:
            hhmm = datetime.fromtimestamp(limitado_hasta).strftime("%H:%M")
            saltados.append((nombre, t("orq_skip_limited_until", hhmm=hhmm)))
            continue
        usables.append(nombre)

    return usables, saltados


def relevable(status: str, error_class: str | None) -> bool:
    if status in _RELEVABLE_STATUS:
        return True
    if status == "failed":
        return error_class in _RELEVABLE_FAILED_CLASSES
    return False


def prompt_plan(paquete_texto: str, objetivo: str, ejecutores: Iterable[str]) -> str:
    partes: list[str] = [PLAN_RULE]
    if paquete_texto:
        partes.append(paquete_texto)
    lista_ejecutores = "\n".join(f"- {ejecutor}" for ejecutor in ejecutores)
    partes.append(f"## Available executors\n{lista_ejecutores}")
    partes.append(f"## Objective\n{objetivo}")
    return "\n\n".join(partes)


def parse_plan(texto: str, ejecutores: Iterable[str]) -> dict:
    permitidos = set(ejecutores)
    pasos: list[dict[str, object]] = []
    riesgos: str | None = None
    total_pasos = 0

    for linea in (texto or "").splitlines():
        limpia = _RE_VIÑETA.sub("", linea.strip())
        if not limpia:
            continue

        m_paso = _RE_PASO.match(limpia)
        if m_paso:
            total_pasos += 1
            if len(pasos) >= _MAX_ELEMENTOS:
                continue

            rest = m_paso.group("rest")
            if m_paso.group("lead_bold") and not m_paso.group("mid_bold"):
                rest_stripped = rest.rstrip()
                if rest_stripped.endswith("**"):
                    rest = rest_stripped[:-2]

            tipo: str | None = None
            tipo_error: str | None = None
            if "|" in rest:
                parts = [p.strip() for p in rest.split("|", 2)]
                ejecutor = parts[0]
                if len(parts) == 3:
                    mid_low = parts[1].casefold()
                    if mid_low in STEP_TYPES:
                        tipo = mid_low
                        tarea = parts[2]
                    elif re.fullmatch(r"[a-z]+", mid_low):
                        tipo_error = f"invalid step type: {parts[1]}"
                        tarea = parts[2]
                    else:
                        _, tarea_raw = rest.split("|", 1)
                        tarea = tarea_raw.strip()
                else:
                    tarea = parts[1]
            else:
                ejecutor = rest.strip()
                tarea = ""

            if ejecutor not in permitidos:
                valido = False
                motivo: str | None = f"disallowed executor: {ejecutor}"
            elif tipo_error is not None:
                valido = False
                motivo = tipo_error
            elif not tarea:
                valido = False
                motivo = "empty task"
            else:
                valido = True
                motivo = None

            pasos.append(
                {
                    "n": int(m_paso.group("n")),
                    "ejecutor": ejecutor,
                    "tipo": tipo,
                    "tarea": tarea,
                    "valido": valido,
                    "motivo": motivo,
                }
            )
            continue

        m_riesgo = _RE_RIESGOS.match(limpia)
        if m_riesgo:
            valor = m_riesgo.group("valor").strip()
            if m_riesgo.group("lead_bold") and not m_riesgo.group("mid_bold"):
                if valor.endswith("**"):
                    valor = valor[:-2].strip()
            if valor:
                riesgos = valor

    if total_pasos > _MAX_ELEMENTOS:
        if riesgos:
            riesgos = f"{riesgos} (plan trimmed to 8 steps)"
        else:
            riesgos = "(plan trimmed to 8 steps)"

    return {"pasos": pasos, "riesgos": riesgos}


def compact_step_handoff(
    step: Mapping[str, object],
    status: str,
    output: str,
    task_id: str | None = None,
    *,
    max_chars: int = 800,
) -> str:
    """Build a bounded deterministic handoff packet from a completed plan step (0 tokens)."""
    header_parts = [f"Step {step.get('n')} ({step.get('ejecutor')}) — {status}"]
    if task_id:
        header_parts.append(f"[{task_id}]")
    header = " ".join(header_parts)
    cleaned_lines = [ln.strip() for ln in (output or "").splitlines() if ln.strip()]
    body = "\n".join(cleaned_lines)
    budget = max(80, max_chars - len(header) - 2)
    if len(body) > budget:
        body = body[: budget - 16].rstrip() + "\n... [truncated]"
    return f"{header}\n{body}" if body else header


def compose_step_task(task: str, prev_handoff: str | None) -> str:
    """Prepend a compact Boomerang handoff packet to the next plan step's task."""
    if not prev_handoff:
        return task
    return f"Previous step summary:\n{prev_handoff}\n\nTask:\n{task}"
