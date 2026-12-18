"""Catálogo de acciones de la interfaz (D41): cada subcomando de la CLI que tiene sentido desde la app, con sus
opciones, validadas aquí antes de construir el argv. La página lo pide en GET /api/commands y lo usa para la paleta
(Ctrl+K) y para un formulario genérico; POST /api/run lo ejecuta con la MISMA CLI, así que la política es idéntica.

Reglas:
- Nunca se pasa una cadena a un shell: argv en lista; las opciones van como `--flag=valor` y los posicionales
  después de `--`, así un valor que empieza por «-» no se toma como opción.
- Lo que gasta cuota comercial o es irreversible (`risk`) devuelve primero una vista previa (`preview`): la propia
  CLI en seco (sin --si), `ask --estimar` o la estimación de consumo.py; solo el segundo POST con confirm=true
  añade la marca de confirmación (`confirm`). El clic es la aprobación, igual que en `aprobar-plan`.
- Fuera del catálogo, con motivo: `ui` y `app` (son esta ventana) y `local` (servidor que vive hasta Ctrl+C; las
  consultas ya levantan Strata bajo demanda).
"""
from __future__ import annotations

import os
import re
import shlex
import string
import subprocess
import sys
from pathlib import Path

from . import messages
from .memory import KINDS

EFFORTS = ["none", "low", "medium", "high", "xhigh", "max"]
DATA = ["personal", "public", "synthetic", "work"]
BUDGETS = ["economico", "normal", "profundo"]
MODOS = ["preguntar", "lectura", "edicion", "plan"]
P = "providers"                                  # se resuelve con el registro de proveedores al servir el catálogo


def F(n, t="text", flag=None, label=None, req=False, choices=None, join=None, dflt=None):
    """Campo: nombre, tipo, opción (None = posicional), clave de etiqueta, obligatorio, opciones, unión de multi."""
    f = {"n": n, "t": t, "flag": flag, "label": label or n, "req": req}
    if choices is not None:
        f["choices"] = choices
    if join:
        f["join"] = join
    if dflt is not None:
        f["dflt"] = dflt
    return f


def C(id_, group, title, argv, fields=(), run="sync", risk=None, confirm=None, preview=None, help="", **kw):
    return {"id": id_, "group": group, "title": title, "argv": argv, "fields": list(fields), "run": run,
            "risk": risk, "confirm": confirm, "preview": preview, "help": help, **kw}


TASK = F("tarea", "task", label="cmd_field_task", req=True)
PROJ = F("project", "name", "--project", "cmd_field_project")
SESS = F("session", "name", "--session", "cmd_field_session")

CATALOG = [
    C("local-models", "cmd_group_models", "cmd_title_local_models", ["local-models"],
      [F("discover", "bool", "--discover", "cmd_field_discover")]),
    # 1. Consilio y modelos ------------------------------------------------------------------------------------------
    C("models", "cmd_group_models", "cmd_title_models", ["models"],
      [F("refresh", "bool", "--refresh", "cmd_field_models_refresh"),
       F("list", "bool", "--list", "cmd_field_models_list")], timeout=120,
      help="cmd_help_models"),
    C("ask", "cmd_group_query", "cmd_title_ask", ["ask"],
      [F("prompt", "area", None, "cmd_field_prompt", True),
       F("provider", "multi", "--provider", "cmd_field_ask_provider", choices=P),
       F("model", "text", "--model", "cmd_field_ask_model"),
       F("auditor", "choice", "--auditor", "cmd_field_ask_auditor", choices=P),
       F("auditor_model", "text", "--auditor-model", "cmd_field_ask_auditor_model"),
       F("y", "multi", "--y", "cmd_field_ask_y"),
       F("data", "choice", "--data", "cmd_field_data", choices=DATA, dflt="personal"),
       F("effort", "choice", "--effort", "cmd_field_effort", choices=EFFORTS),
       F("project", "name", "--project", "cmd_field_project"), SESS,
       F("memory", "name", "--memory", "cmd_field_ask_memory"),
       F("presupuesto", "choice", "--presupuesto", "cmd_field_history_budget", choices=BUDGETS),
       F("budget", "int", "--budget", "cmd_field_memory_budget"),
       F("use_reserve", "bool", "--use-reserve", "cmd_field_use_reserve")],
      run="launch", risk="gasto", preview="estimar",
      help="cmd_help_ask"),
    C("follow", "cmd_group_query", "cmd_title_follow", ["follow"],
      [TASK, F("op", "choice", "--op", "cmd_field_op", True, ["compare", "critique", "synthesize"]),
       F("by", "choice", "--by", "cmd_field_by", choices=P), F("model", "text", "--model", "cmd_field_model"),
       F("effort", "choice", "--effort", "cmd_field_effort", choices=EFFORTS),
       F("no_context", "bool", "--no-context", "cmd_field_no_context"),
       F("use_reserve", "bool", "--use-reserve", "cmd_field_use_reserve")],
      run="launch", risk="gasto", risk_if=("op", ["critique", "synthesize"]), preview="estimate", est=("by", None),
      help="cmd_help_follow"),
    C("context", "cmd_group_query", "cmd_title_context", ["context"],
      [F("find", "text", None, "cmd_field_find", True),
       F("question", "area", "--question", "cmd_field_prompt"), F("repo", "folder", "--repo", "cmd_field_repo"),
       F("budget", "int", "--budget", "cmd_field_budget")], help="cmd_help_context"),
    C("verdict", "cmd_group_query", "cmd_title_verdict", ["verdict"],
      [TASK, F("value", "choice", None, "cmd_field_verdict", True, ["aceptada", "rechazada"]),
       F("intento", "attempt", "--intento", "cmd_field_attempt_only"), F("note", "text", "--note", "cmd_field_note"),
       F("por", "choice", "--por", "cmd_field_reviewer", choices=["humano", "claude"], dflt="humano")]),
    C("show", "cmd_group_query", "cmd_title_show", ["show"], [TASK]),
    C("list", "cmd_group_query", "cmd_title_list", ["list"],
      [F("n", "int", "-n", "cmd_field_how_many"), F("pendientes", "bool", "--pendientes", "cmd_field_pending_only"),
       F("desde", "text", "--desde", "cmd_field_since")]),
    C("cancel", "cmd_group_query", "cmd_title_cancel", ["cancel"], [TASK]),
    C("dismiss", "cmd_group_query", "cmd_title_dismiss", ["dismiss"],
      [TASK, F("reason", "text", "--reason", "cmd_field_reason")]),
    C("sessions", "cmd_group_projects", "cmd_title_sessions", ["sessions"]),
    C("buscar", "cmd_group_projects", "cmd_title_buscar", ["buscar"],
      [F("texto", "text", None, "cmd_field_text", True), PROJ, F("n", "int", "-n", "cmd_field_max")]),
    # 2. Plan y orquestador --------------------------------------------------------------------------------------------
    C("orquestador", "cmd_group_orchestration", "cmd_title_orquestador", ["orquestador"],
      [F("proyecto", "name", None, "cmd_field_project", dflt="general"),
       F("cadena", "multi", "--cadena", "cmd_field_chain", choices=P, join=","),
       F("ejecutores", "multi", "--ejecutores", "cmd_field_executors", choices=P, join=",")],
      help="cmd_help_orquestador"),
    C("plan", "cmd_group_orchestration", "cmd_title_plan", ["plan"],
      [F("objetivo", "area", None, "cmd_field_objective", True), F("project", "name", "--project", "cmd_field_project", dflt="general"),
       SESS, F("data", "choice", "--data", "cmd_field_data", choices=DATA, dflt="personal"),
       F("presupuesto", "choice", "--presupuesto", "cmd_field_budget", choices=BUDGETS),
       F("cadena", "multi", "--cadena", "cmd_field_chain_once", choices=P, join=","),
       F("ejecutores", "multi", "--ejecutores", "cmd_field_executors_once", choices=P, join=","),
       F("use_reserve", "bool", "--use-reserve", "cmd_field_use_reserve")],
      run="launch", risk="gasto", preview="estimate", est=("cadena", "objetivo"),
      help="cmd_help_plan"),
    C("plan-ejecutar", "cmd_group_orchestration", "cmd_title_plan_ejecutar", ["plan", "ejecutar"],
      [TASK, F("paso", "multi", "--paso", "cmd_field_steps")],
      run="launch", risk="gasto", confirm="--si", preview="dry",
      help="cmd_help_plan_ejecutar"),
    C("aprobar-plan", "cmd_group_orchestration", "cmd_title_aprobar_plan", ["aprobar-plan"], [TASK],
      run="launch", risk="gasto", confirm="--confirmo-gasto",
      help="cmd_help_aprobar_plan"),
    # 3. Agente y cambios ----------------------------------------------------------------------------------------------
    C("agente", "cmd_group_agents", "cmd_title_agente", ["agente"],
      [F("carpeta", "folder", None, "cmd_field_folder", True), F("tarea_txt", "area", None, "cmd_field_agent_task", True),
       F("provider", "choice", "--provider", "cmd_field_agent", choices=["agy", "claude", "codex"]), F("model", "text", "--model", "cmd_field_model"),
       F("effort", "choice", "--effort", "cmd_field_effort", choices=EFFORTS),
       F("data", "choice", "--data", "cmd_field_data", choices=DATA, dflt="personal"),
       F("proyecto", "name", "--proyecto", "cmd_field_project"), F("modo", "choice", "--modo", "cmd_field_permissions", choices=MODOS),
       F("session", "name", "--session", "cmd_field_chat_session")],
      run="launch", risk="gasto", confirm="--confirmo-gasto", preview="estimate", est=("provider", "tarea_txt"),
      help="cmd_help_agente"),
    C("cambios", "cmd_group_agents", "cmd_title_cambios", ["cambios"], [TASK], review=True,
      help="cmd_help_cambios"),
    C("aplicar", "cmd_group_agents", "cmd_title_aplicar", ["aplicar"],
      [TASK, F("archivo", "multi", "--archivo", "cmd_field_files_only"), F("bloque", "multi", "--bloque", "cmd_field_hunks_only")],
      risk="irreversible", confirm="--si", preview="dry"),
    C("descartar", "cmd_group_agents", "cmd_title_descartar", ["descartar"], [TASK],
      risk="irreversible", confirm="--si", preview="dry"),
    C("commit-tarea", "cmd_group_agents", "cmd_title_commit_tarea", ["commit-tarea"],
      [TASK, F("mensaje", "area", "--mensaje", "cmd_field_message")],
      risk="irreversible", confirm="--si", preview="dry"),
    C("delegate", "cmd_group_agents", "cmd_title_delegate", ["delegate"],
      [F("repo", "folder", "--repo", "cmd_field_repo", True), F("file", "text", "--file", "cmd_field_file", True),
       F("function", "text", "--function", "cmd_field_function", True), F("instruction", "area", "--instruction", "cmd_field_instruction", True),
       F("tests", "text", "--tests", "cmd_field_tests_cmd"), F("test_hint", "text", "--test-hint", "cmd_field_test_hint"),
       F("provider", "multi", "--provider", "cmd_field_providers", choices=P), F("model", "text", "--model", "cmd_field_model"),
       F("base", "text", "--base", "cmd_field_base_branch"), F("max_attempts", "int", "--max-attempts", "cmd_field_max_attempts"),
       F("data", "choice", "--data", "cmd_field_data", choices=DATA, dflt="personal"),
       F("effort", "choice", "--effort", "cmd_field_effort", choices=EFFORTS),
       F("use_reserve", "bool", "--use-reserve", "cmd_field_use_reserve")],
      run="launch", risk="gasto", preview="estimate", est=("provider", "instruction")),
    C("reassign", "cmd_group_agents", "cmd_title_reassign", ["reassign"],
      [TASK, F("to", "choice", "--to", "cmd_field_reassign_to", True, P), F("attempt", "attempt", "--attempt", "cmd_field_attempt"),
       F("model", "text", "--model", "cmd_field_model"), F("use_reserve", "bool", "--use-reserve", "cmd_field_use_reserve")],
      run="launch", risk="gasto", preview="estimate", est=("to", None)),
    C("permisos", "cmd_group_agents", "cmd_title_permisos", ["permisos"],
      [F("proyecto", "name", None, "cmd_field_project", True, dflt="general"), F("modo", "choice", "--modo", "cmd_field_mode", choices=MODOS),
       F("herramientas", "text", "--herramientas", "cmd_field_tool_rules"), F("umbral", "int", "--umbral", "cmd_field_threshold")],
      help="cmd_help_permisos"),
    C("aprobaciones", "cmd_group_agents", "cmd_title_aprobaciones", ["aprobaciones"], [F("dias", "int", "--dias", "cmd_field_days")]),
    # 4. Lo demás ------------------------------------------------------------------------------------------------------
    C("nuevo", "cmd_group_projects", "cmd_title_nuevo", ["nuevo"],
      [F("carpeta", "folder", None, "cmd_field_folder", True), F("aprobar", "text", "--aprobar", "cmd_field_approve_items")],
      risk="irreversible", risk_if=("aprobar", True), confirm="--si", preview="dry",
      help="cmd_help_nuevo"),
    C("proyecto", "cmd_group_projects", "cmd_title_proyecto", ["proyecto"],
      [F("proyecto", "name", None, "cmd_field_project", True, dflt="general"),
       F("agregar", "multi", "--agregar", "cmd_field_add_files"), F("quitar", "multi", "--quitar", "cmd_field_remove_files")],
      help="cmd_help_proyecto"),
    C("ficha", "cmd_group_projects", "cmd_title_ficha", ["ficha"],
      [F("proyecto", "name", None, "cmd_field_project", True, dflt="general"),
       F("accion", "choice", None, "cmd_field_action", choices=["ver", "actualizar", "historial", "aceptar", "descartar"],
         dflt="ver")], timeout=200,
      help="cmd_help_ficha"),
    C("chat", "cmd_group_projects", "cmd_title_chat", ["chat"],
      [F("proyecto", "name", None, "cmd_field_project", True, dflt="general"), F("sesion", "name", None, "cmd_field_session", True),
       F("titulo", "text", "--titulo", "cmd_field_title"), F("fijar", "bool", "--fijar", "cmd_field_pin"),
       F("desfijar", "bool", "--desfijar", "cmd_field_unpin"), F("rama", "text", "--rama", "cmd_field_branch_from"),
       F("incluir", "bool", "--incluir", "cmd_field_include_turn")],
      help="cmd_help_chat"),
    C("map", "cmd_group_projects", "cmd_title_map", ["map"], [F("repo", "folder", "--repo", "cmd_field_repo")]),
    C("gh", "cmd_group_projects", "cmd_title_gh", ["gh"], [F("args", "words", None, "cmd_field_gh_args", True)],
      risk="irreversible", confirm="--si", preview="dry", timeout=90,
      help="cmd_help_gh"),
    C("memory-brief", "cmd_group_memory", "cmd_title_memory_brief", ["memory", "brief"],
      [F("consulta", "text", None, "cmd_field_for_task", True), PROJ, F("budget", "int", "--budget", "cmd_field_budget")]),
    C("memory-pending", "cmd_group_memory", "cmd_title_memory_pending", ["memory", "pending"]),
    C("memory-accept", "cmd_group_memory", "cmd_title_memory_accept", ["memory", "accept"], [F("id", "int", None, "cmd_field_id", True)]),
    C("memory-reject", "cmd_group_memory", "cmd_title_memory_reject", ["memory", "reject"], [F("id", "int", None, "cmd_field_id", True)]),
    C("note-list", "cmd_group_memory", "cmd_title_note_list", ["note", "list"], [PROJ]),
    C("note-show", "cmd_group_memory", "cmd_title_note_show", ["note", "show"], [F("id", "int", None, "cmd_field_id", True)]),
    C("note-add", "cmd_group_memory", "cmd_title_note_add", ["note", "add"],
      [F("kind", "choice", None, "cmd_field_kind", True, list(KINDS)), F("text", "area", None, "cmd_field_text", True),
       F("ref", "text", "--ref", "cmd_field_ref"), PROJ]),
    C("note-close", "cmd_group_memory", "cmd_title_note_close", ["note", "close"], [F("id", "int", None, "cmd_field_id", True)]),
    C("report", "cmd_group_reports", "cmd_title_report", ["report"],
      [F("days", "int", "--days", "cmd_field_days"), F("desde", "text", "--desde", "cmd_field_since")]),
    C("consumo", "cmd_group_reports", "cmd_title_consumo", ["consumo"],
      [F("dias", "int", "--dias", "cmd_field_days"), F("por", "choice", "--por", "cmd_field_group_by", choices=["modo", "modelo"])]),
    C("check", "cmd_group_reports", "cmd_title_check", ["check"], help="cmd_help_check"),
    C("eval-recuerda", "cmd_group_reports", "cmd_title_eval_recuerda", ["eval", "recuerda"],
      timeout=2500, help="cmd_help_eval_recuerda"),
    C("handoff", "cmd_group_reports", "cmd_title_handoff", ["handoff"],
      [F("write", "bool", "--write", "cmd_field_write_handoff")]),
    C("herramientas", "cmd_group_reports", "cmd_title_herramientas", ["herramientas"],
      [F("auditar", "bool", "--auditar", "cmd_field_audit_argv"), F("dias", "int", "--dias", "cmd_field_days")]),
    C("reconcile", "cmd_group_reports", "cmd_title_reconcile", ["reconcile"]),
    C("quota-set", "cmd_group_models", "cmd_title_quota_set", ["quota", "set"],
      [F("provider", "choice", None, "cmd_field_provider", True, P), F("remaining", "int", "--remaining", "cmd_field_remaining_pct", True),
       F("window", "text", "--window", "cmd_field_window"), F("resets", "text", "--resets", "cmd_field_resets"),
       F("source", "text", "--source", "cmd_field_source")]),
    C("account", "cmd_group_models", "cmd_title_account", ["account", "set"],
      [F("provider", "choice", None, "cmd_field_provider", True, P), F("label", "text", None, "cmd_field_label", True)]),
]
BY_ID = {c["id"]: c for c in CATALOG}
EXCLUDED = {"ui": "es esta misma ventana", "app": "es esta misma ventana",
            "local": "servidor hasta Ctrl+C; las consultas ya levantan Strata bajo demanda"}

# D43: los mismos nombres que acepta la CLI para proyectos y sesiones (sessions.valid), p. ej. «2026-12-17 09:30»;
# empiezan por letra o número, así que nunca se toman como opción, y van en argv sin shell.
NAME_RE = re.compile(r"^[\w][\w .:-]{0,59}$", re.UNICODE)
TASK_RE = re.compile(r"^T-[A-Za-z0-9_-]{1,40}$")
ATT_RE = re.compile(r"^A-[A-Za-z0-9_-]{1,40}$")
CTRL_RE = re.compile(r"[\x00-\x08\x0b-\x1f\x7f]")


def _msg(lang: str | None) -> dict[str, str]:
    return messages.catalog(lang or messages.installation_language())


def _label(field: dict, tr: dict[str, str]) -> str:
    return tr.get(field["label"], field["label"])


def catalog(provider_names: list[str], lang: str | None = None) -> dict:
    """El catálogo para la página, con las opciones de proveedor resueltas. 0 tokens."""
    tr = _msg(lang)
    out = []
    for c in CATALOG:
        fields = [
            dict(
                f,
                label=_label(f, tr),
                choices=provider_names if f.get("choices") == P else f.get("choices"),
            ) if f.get("choices") == P else dict(f, label=_label(f, tr))
            for f in c["fields"]
        ]
        c = dict(
            c,
            group=tr.get(c["group"], c["group"]),
            title=tr.get(c["title"], c["title"]),
            help=tr.get(c["help"], c["help"]) if c["help"] else "",
            fields=fields,
        )
        c.pop("argv")
        out.append(c)
    return {"commands": out, "excluded": EXCLUDED}


def _text(v, field, tr: dict[str, str], limit=500):
    lbl = _label(field, tr)
    if not isinstance(v, str):
        raise ValueError(tr["cmd_err_text_expected"].format(label=lbl))
    v = v.strip()
    if len(v) > limit or CTRL_RE.search(v) or (limit <= 500 and ("\n" in v or "\t" in v)):
        raise ValueError(tr["cmd_err_text_invalid"].format(label=lbl))
    return v


def _value(field: dict, v, providers: set[str], tr: dict[str, str]):
    """Valida un valor y lo devuelve como lista de cadenas (vacía = no se pasa)."""
    t = field["t"]
    lbl = _label(field, tr)
    if v is None or v == "" or v == [] or v is False:
        return []
    choices = field.get("choices")
    if choices == P:
        choices = sorted(providers)
    if t == "bool":
        if v is not True:
            raise ValueError(tr["cmd_err_bool_expected"].format(label=lbl))
        return [""]
    if t == "multi":
        items = v if isinstance(v, list) else str(v).splitlines()
        items = [_text(x, field, tr, 2000) for x in items if str(x).strip()]
        if len(items) > 12:
            raise ValueError(tr["cmd_err_too_many"].format(label=lbl))
        if choices is not None and any(x not in choices for x in items):
            raise ValueError(tr["cmd_err_invalid_choice"].format(label=lbl))
        if field["flag"] == "--paso" and not all(x.isdigit() for x in items):
            raise ValueError(tr["cmd_err_steps_numbers"])
        return [field["join"].join(items)] if field.get("join") and items else items
    if t == "int":
        s = str(v).strip()
        if not s.isdigit() or int(s) > 10_000_000:
            raise ValueError(tr["cmd_err_int_expected"].format(label=lbl))
        return [s]
    if t == "area":
        return [_text(v, field, tr, 20000)]
    s = _text(v, field, tr)
    if t == "choice":
        if s not in (choices or []):
            raise ValueError(tr["cmd_err_invalid_choice"].format(label=lbl))
    elif t == "name":
        if not NAME_RE.match(s):
            raise ValueError(tr["cmd_err_invalid_name"].format(label=lbl))
    elif t == "task":
        if not TASK_RE.match(s):
            raise ValueError(tr["cmd_err_invalid_task"])
    elif t == "attempt":
        if not ATT_RE.match(s):
            raise ValueError(tr["cmd_err_invalid_attempt"])
    elif t == "folder":
        if not Path(s).is_dir():
            raise ValueError(tr["cmd_err_folder_missing"].format(label=lbl))
        s = str(Path(s).resolve())
    elif t == "words":
        try:
            words = shlex.split(s, posix=os.name != "nt")
        except ValueError:
            raise ValueError(tr["cmd_err_unclosed_quotes"].format(label=lbl))
        if not words or len(words) > 24:
            raise ValueError(tr["cmd_err_word_count"].format(label=lbl))
        return [w.strip('"') for w in words]
    return [s]


def needs_confirm(cmd: dict, args: dict) -> bool:
    if not cmd["risk"]:
        return False
    cond = cmd.get("risk_if")
    if not cond:
        return True
    v = args.get(cond[0])
    return bool(v) if cond[1] is True else v in cond[1]


def build(cmd_id: str, args, providers: set[str], confirmed: bool = False, extra: list[str] | None = None,
          lang: str | None = None) -> list[str]:
    """argv completo y validado. Lanza ValueError con un mensaje para la interfaz."""
    tr = _msg(lang)
    cmd = BY_ID.get(cmd_id)
    if not cmd:
        raise ValueError(tr["cmd_err_unknown_action"])
    if not isinstance(args, dict):
        raise ValueError(tr["cmd_err_args_object"])
    known = {f["n"] for f in cmd["fields"]}
    if set(args) - known:
        raise ValueError(tr["cmd_err_unknown_fields"].format(fields=", ".join(sorted(set(args) - known))))
    opts, pos, gap = [], [], False
    for f in cmd["fields"]:
        vals = _value(f, args.get(f["n"]), providers, tr)
        if f["req"] and not vals:
            raise ValueError(tr["cmd_err_missing"].format(label=_label(f, tr)))
        if f["flag"] is None:
            if vals and gap:
                raise ValueError(tr["cmd_err_missing_prev"].format(label=_label(f, tr)))
            gap = gap or not vals
            pos += vals
        else:
            for v in vals:
                opts.append(f["flag"] if f["t"] == "bool" else
                            f"{f['flag']}={v}" if f["flag"].startswith("--") else f"{f['flag']}{v}")
    if cmd_id == "plan" and pos and pos[0].split()[:1] == ["ejecutar"]:
        raise ValueError(tr["cmd_err_plan_objective"])
    if cmd_id == "ask" and args.get("model") and len(args.get("provider") or []) != 1:
        raise ValueError(tr["cmd_err_model_single_provider"])
    if confirmed and cmd["confirm"]:
        opts.append(cmd["confirm"])
    opts += extra or []
    pos = cmd["argv"][1:] + pos             # «plan ejecutar», «note add»…: palabras posicionales, tras «--»
    return [sys.executable, "-B", "-m", "synodia", cmd["argv"][0], *opts, *(["--", *pos] if pos else [])]


def estimate_text(store, cfg, home: Path, cmd: dict, args: dict) -> str:
    """Costo previsto sin llamar a nadie (consumo.estimate): fijo medido del cliente + prompt/4."""
    from . import adapters as ad
    from . import orquesta
    from .consumo import estimate, render_estimate
    field, text_field = cmd.get("est") or (None, None)
    names = args.get(field) if field else None
    names = names if isinstance(names, list) else [names] if names else []
    if not names and cmd["id"] == "plan":
        names = orquesta.get(home, args.get("project") or "general")["cadena"][:1]
    reg = ad.registry(cfg)
    rows = [estimate(store, reg[n], len(str(args.get(text_field) or "")) + 2000) for n in names if n in reg]
    if not rows:
        return messages.message(cfg, "cmd_est_by_rule")
    return render_estimate(rows)


def run_sync(argv: list[str], env: dict, cwd: Path, timeout: float = 60) -> dict:
    r = subprocess.run(argv, cwd=cwd, capture_output=True, text=True, encoding="utf-8", errors="replace",
                       stdin=subprocess.DEVNULL, timeout=timeout, env=env,
                       creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    out = (r.stdout + ("\n" if r.stdout and r.stderr else "") + r.stderr).strip()
    return {"rc": r.returncode, "ok": r.returncode == 0, "out": out[-30000:]}


def list_dirs(path: str | None, lang: str | None = None) -> dict:
    """Selector de carpeta (D41): subcarpetas de una ruta local, solo lectura y 0 tokens. Sin ruta: el perfil del
    usuario y las unidades. Los nombres que empiezan por «.» se omiten (configuración, no proyectos)."""
    tr = _msg(lang)
    base = Path(path).expanduser() if path else Path.home()
    if not base.is_dir():
        raise ValueError(tr["cmd_dir_missing"])
    base = base.resolve()
    try:
        dirs = sorted((e.name for e in os.scandir(base) if not e.name.startswith(".") and e.is_dir(follow_symlinks=False)),
                      key=str.lower)
    except OSError as e:
        raise ValueError(tr["cmd_dir_unreadable"].format(reason=e.strerror or e))
    roots = [f"{d}:\\" for d in string.ascii_uppercase if os.path.isdir(f"{d}:\\")] if os.name == "nt" else ["/"]
    return {"path": str(base), "parent": str(base.parent) if base.parent != base else None,
            "dirs": dirs[:500], "more": len(dirs) > 500, "home": str(Path.home()), "roots": roots}
