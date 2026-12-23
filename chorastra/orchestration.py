"""Swappable orchestrator: per-project roles, fallback chain, and plan. Pure module.

Execution with handoff is in `orchestrator.py`.
"""
from __future__ import annotations

from collections.abc import Iterable, Mapping
from datetime import datetime
import json
from pathlib import Path
import re

from . import messages
from .policy import PolicyError, atomic_write_text

DEFECTO: dict[str, list[str]] = {
    "cadena": ["claude", "codex", "agy", "ollama"],
    "ejecutores": ["agy", "ollama"],
}

STEP_TYPES: tuple[str, ...] = ("edit", "text")

_STEP_TYPE_SYNONYMS: dict[str, str] = {
    "edit": "edit",
    "editar": "edit",
    "edicion": "edit",
    "edición": "edit",
    "code": "edit",
    "codigo": "edit",
    "código": "edit",
    "text": "text",
    "texto": "text",
}

_CODE_VERBS = (
    r"add|apply|change|create|delete|edit|fix|implement|migrate|modify|move|patch|"
    r"refactor|remove|rename|replace|rewrite|update|write|"
    r"actualiza(?:r)?|agrega(?:r)?|a[ñn]ade|a[ñn]adir|aplica(?:r)?|arregla(?:r)?|borra(?:r)?|"
    r"cambia(?:r)?|corrige|corregir|crea(?:r)?|edita(?:r)?|elimina(?:r)?|"
    r"escribe|escribir|implementa(?:r)?|migra(?:r)?|modifica(?:r)?|mueve|mover|"
    r"parcha(?:r)?|refactoriza(?:r)?|reemplaza(?:r)?|renombra(?:r)?"
)
_CODE_STEP_RE = re.compile(
    rf"(?:^|[,;:]\s*|\b(?:and|then|please|first|next|now|y|luego|despu[eé]s|por favor|primero|ahora)\s+)"
    rf"(?:{_CODE_VERBS})\b",
    re.IGNORECASE,
)

PLAN_RULE: str = (
    "Return only a work plan. Do not execute anything, call tools, or run chorastra.\n"
    "Use as few steps as the work needs, never more than eight. A small request, even across a few files, is one step. "
    "A request with several large parts, such as a database, an API, and an interface, is one step per part.\n"
    "Each step runs as a separate call that reads the files it needs, so never add steps to open, locate, review, test, "
    "or save.\n"
    "Write one line per step in this exact format:\n"
    "STEP <number> | <executor> | <edit|text> | <self-contained task on one line>\n"
    "Use 'edit' for steps that create, modify, translate, or delete files. Use 'text' only when the objective itself "
    "asks for an explanation, a review, or a summary.\n"
    "Always include an executor from the list below as the second field. Example:\n"
    "STEP 1 | ollama | edit | Add input validation to app.py and cover it in test_app.py\n"
    "Choose each executor from the available executors below.\n"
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
_RELEVABLE_FAILED_CLASSES = frozenset({"rate_limited", "provider_error", "parse_error", "auth", "no_plan", None})


def _validar_proyecto(proyecto: str) -> str:
    if not isinstance(proyecto, str) or not _RE_PROYECTO.fullmatch(proyecto):
        raise PolicyError(messages.text("err_project", name=proyecto))
    return proyecto


def _validar_lista(
    valores: Iterable[str],
    campo: str,
    nombres_validos: Iterable[str] | None = None,
) -> list[str]:
    if isinstance(valores, (str, bytes, Mapping)) or not isinstance(valores, (list, tuple)):
        raise PolicyError(messages.text("err_names_list", field=campo))
    lista = list(valores)
    if not lista:
        raise PolicyError(messages.text("err_names_empty", field=campo))
    if len(lista) > _MAX_ELEMENTOS:
        raise PolicyError(messages.text("err_names_count", field=campo, limit=_MAX_ELEMENTOS))

    validos_set = set(nombres_validos) if nombres_validos is not None else None
    vistos: set[str] = set()
    for nombre in lista:
        if not isinstance(nombre, str) or not _RE_NOMBRE.fullmatch(nombre):
            raise PolicyError(messages.text("err_names_invalid", field=campo, name=nombre))
        if nombre in vistos:
            raise PolicyError(messages.text("err_names_repeated", field=campo, name=nombre))
        if validos_set is not None and nombre not in validos_set:
            raise PolicyError(messages.text("err_names_unknown", field=campo, name=nombre))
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
        raise PolicyError(messages.text("err_orq_file", detail=exc)) from exc
    if not isinstance(data, dict):
        raise PolicyError(messages.text("err_orq_object"))
    return data


def get(home: str | Path, proyecto: str) -> dict[str, list[str]]:
    _validar_proyecto(proyecto)
    data = load(home)
    resultado = _copia_defecto()
    guardado = data.get(proyecto)
    if guardado is None:
        return resultado
    if not isinstance(guardado, dict):
        raise PolicyError(messages.text("err_orq_entry", name=proyecto))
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
        if info.get("acceso"):
            saltados.append((nombre, t(f"access_{info['acceso']}")))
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


def _normalize_step_type(raw: str) -> str | None:
    """Strip markdown/bracket adornments and map clear edit/text synonyms."""
    token = (raw or "").strip()
    while token:
        stripped = token.strip("*`_\"': ")
        if len(stripped) >= 2 and (
            (stripped[0] == "<" and stripped[-1] == ">")
            or (stripped[0] == "[" and stripped[-1] == "]")
            or (stripped[0] == "(" and stripped[-1] == ")")
        ):
            stripped = stripped[1:-1].strip()
        if stripped == token:
            break
        token = stripped
    return _STEP_TYPE_SYNONYMS.get(token.casefold())


def resolve_step_type(paso: Mapping[str, object] | None) -> str:
    """Resolve a plan step's canonical type (`edit` or `text`) once, using verbs only when absent."""
    if isinstance(paso, Mapping):
        explicit = paso.get("tipo") or paso.get("type")
        if isinstance(explicit, str) and explicit.strip():
            norm = _normalize_step_type(explicit)
            if norm in STEP_TYPES:
                return norm
        tarea = str(paso.get("tarea") or paso.get("task") or "")
        if _CODE_STEP_RE.search(tarea):
            return "edit"
    return "text"


def normalize_plan_types(plan: dict | None) -> dict | None:
    """Ensure every step in a plan dict carries its resolved server-side `tipo` (`edit` | `text`)."""
    if not isinstance(plan, dict):
        return plan
    pasos = plan.get("pasos")
    if not isinstance(pasos, list):
        return plan
    new_pasos = []
    by_n: dict[object, str] = {}
    for p in pasos:
        if not isinstance(p, dict):
            new_pasos.append(p)
            continue
        resolved = p.get("tipo") if p.get("tipo") in STEP_TYPES else (
            resolve_step_type(p) if p.get("valido", True) else None
        )
        np = {**p, "tipo": resolved}
        new_pasos.append(np)
        if resolved is not None and "n" in p:
            by_n[p["n"]] = resolved
    out = {**plan, "pasos": new_pasos}
    if isinstance(plan.get("steps"), list):
        new_steps = []
        for s in plan["steps"]:
            if isinstance(s, dict):
                resolved = s.get("type") if s.get("type") in STEP_TYPES else by_n.get(s.get("number"), resolve_step_type(s))
                new_steps.append({**s, "type": resolved})
            else:
                new_steps.append(s)
        out["steps"] = new_steps
    return out


def _clean_executor(raw: str, permitidos: set[str]) -> str:
    token = (raw or "").strip()
    if token in permitidos:
        return token
    stripped = token.strip("*`_\"'[]<>() ")
    return stripped if stripped in permitidos else token


def prompt_plan(paquete_texto: str, objetivo: str, ejecutores: Iterable[str]) -> str:
    ejec_list = list(ejecutores)
    rule = PLAN_RULE
    if ejec_list:
        rule = rule.replace("| ollama |", f"| {ejec_list[0]} |")
    partes: list[str] = [rule]
    if paquete_texto:
        partes.append(paquete_texto)
    lista_ejecutores = "\n".join(f"- {ejecutor}" for ejecutor in ejec_list)
    partes.append(f"## Available executors\n{lista_ejecutores}")
    partes.append(f"## Objective\n{objetivo}")
    partes.append("Write every task and risk in the same language as the objective.")
    return "\n\n".join(partes)


def parse_plan(texto: str, ejecutores: Iterable[str]) -> dict:
    ejec_list = list(ejecutores)
    permitidos = set(ejec_list)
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
            ejecutor_asignado = False
            if "|" in rest:
                parts = [p.strip() for p in rest.split("|", 2)]
                first_exec = _clean_executor(parts[0], permitidos)
                first_as_type = _normalize_step_type(parts[0])
                if first_exec not in permitidos and first_as_type is not None and ejec_list:
                    ejecutor = ejec_list[0]
                    ejecutor_asignado = True
                    tipo = first_as_type
                    _, tarea_raw = rest.split("|", 1)
                    tarea = tarea_raw.strip()
                else:
                    ejecutor = first_exec
                    if len(parts) == 3:
                        norm_mid = _normalize_step_type(parts[1])
                        if norm_mid is not None:
                            tipo = norm_mid
                            tarea = parts[2]
                        elif re.fullmatch(r"[A-Za-zÀ-ÿ*`_<>\[\]()\"':-]+", parts[1]):
                            tipo_error = f"invalid step type: {parts[1]}"
                            tarea = parts[2]
                        else:
                            _, tarea_raw = rest.split("|", 1)
                            tarea = tarea_raw.strip()
                    else:
                        tarea = parts[1]
            else:
                ejecutor = _clean_executor(rest.strip(), permitidos)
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

            if tipo is None and tipo_error is None:
                tipo = resolve_step_type({"tarea": tarea})

            step_entry: dict[str, object] = {
                "n": int(m_paso.group("n")),
                "ejecutor": ejecutor,
                "tipo": tipo,
                "tarea": tarea,
                "valido": valido,
                "motivo": motivo,
            }
            if ejecutor_asignado:
                step_entry["ejecutor_asignado"] = True
            pasos.append(step_entry)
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
