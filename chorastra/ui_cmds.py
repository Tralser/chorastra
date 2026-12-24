"""UI action catalog: every CLI subcommand that makes sense from the app, with its options validated here
before building argv. The page fetches it at GET /api/commands for the command palette (Ctrl+K) and a
generic form; POST /api/run executes it through the SAME CLI so policy is identical.

Rules:
- Never pass a string to a shell: argv is a list; options use `--flag=value` and positionals follow `--`,
  so a value starting with "-" is never parsed as an option.
- Anything that spends commercial quota or is irreversible (`risk`) returns a preview first: the CLI
  dry run (without --si), `ask --estimar`, or the estimate from usage.py; only the second POST with
  confirm=true adds the confirmation flag (`confirm`). The click is the approval, as in `aprobar-plan`.
- Excluded from the catalog, with reason: `ui` and `app` (they are this window) and `local` (long-lived
  server until Ctrl+C; queries already start Strata on demand).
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
BUDGETS = ["economic", "normal", "deep"]
MODOS = ["ask", "read", "edit", "plan"]
P = "providers"                                  # resolved from the provider registry when serving the catalog


def F(n, t="text", flag=None, label=None, req=False, choices=None, join=None, dflt=None):
    """Field: name, type, option flag (None = positional), label key, required, choices, multi joiner."""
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
    # 1. Council and models -----------------------------------------------------------------------------------------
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
       F("y", "multi", "--and", "cmd_field_ask_y"),
       F("data", "choice", "--data", "cmd_field_data", choices=DATA, dflt="personal"),
       F("effort", "choice", "--effort", "cmd_field_effort", choices=EFFORTS),
       F("project", "name", "--project", "cmd_field_project"), SESS,
       F("memory", "name", "--memory", "cmd_field_ask_memory"),
       F("presupuesto", "choice", "--history-budget", "cmd_field_history_budget", choices=BUDGETS),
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
      [TASK, F("value", "choice", None, "cmd_field_verdict", True, ["accepted", "rejected"]),
       F("intento", "attempt", "--attempt", "cmd_field_attempt_only"), F("note", "text", "--note", "cmd_field_note"),
       F("por", "choice", "--by", "cmd_field_reviewer", choices=["human", "claude"], dflt="human")]),
    C("show", "cmd_group_query", "cmd_title_show", ["show"], [TASK]),
    C("list", "cmd_group_query", "cmd_title_list", ["list"],
      [F("n", "int", "-n", "cmd_field_how_many"), F("pendientes", "bool", "--pending", "cmd_field_pending_only"),
       F("desde", "text", "--since", "cmd_field_since")]),
    C("cancel", "cmd_group_query", "cmd_title_cancel", ["cancel"], [TASK]),
    C("dismiss", "cmd_group_query", "cmd_title_dismiss", ["dismiss"],
      [TASK, F("reason", "text", "--reason", "cmd_field_reason")]),
    C("sessions", "cmd_group_projects", "cmd_title_sessions", ["sessions"]),
    C("search", "cmd_group_projects", "cmd_title_buscar", ["search"],
      [F("texto", "text", None, "cmd_field_text", True), PROJ, F("n", "int", "-n", "cmd_field_max")]),
    # 2. Plan and orchestrator --------------------------------------------------------------------------------------
    C("orchestrator", "cmd_group_orchestration", "cmd_title_orquestador", ["orchestrator"],
      [F("proyecto", "name", None, "cmd_field_project", dflt="general"),
       F("cadena", "multi", "--chain", "cmd_field_chain", choices=P, join=","),
       F("ejecutores", "multi", "--executors", "cmd_field_executors", choices=P, join=",")],
      help="cmd_help_orquestador"),
    C("plan", "cmd_group_orchestration", "cmd_title_plan", ["plan"],
      [F("objetivo", "area", None, "cmd_field_objective", True), F("project", "name", "--project", "cmd_field_project", dflt="general"),
       SESS, F("data", "choice", "--data", "cmd_field_data", choices=DATA, dflt="personal"),
       F("presupuesto", "choice", "--budget", "cmd_field_budget", choices=BUDGETS),
       F("cadena", "multi", "--chain", "cmd_field_chain_once", choices=P, join=","),
       F("ejecutores", "multi", "--executors", "cmd_field_executors_once", choices=P, join=","),
       F("use_reserve", "bool", "--use-reserve", "cmd_field_use_reserve")],
      run="launch", risk="gasto", preview="estimate", est=("cadena", "objetivo"),
      help="cmd_help_plan"),
    C("plan-run", "cmd_group_orchestration", "cmd_title_plan_ejecutar", ["plan", "run"],
      [TASK, F("paso", "multi", "--step", "cmd_field_steps"), F("folder", "folder", "--folder", "cmd_field_folder"),
       F("confirm_spend", "bool", "--confirm-spend", "cmd_field_confirm_spend"),
       F("skip_invalid", "bool", "--skip-invalid", "cmd_field_skip_invalid")],
      run="launch", risk="gasto", confirm="--yes", preview="dry",
      help="cmd_help_plan_ejecutar"),
    C("approve-plan", "cmd_group_orchestration", "cmd_title_aprobar_plan", ["approve-plan"], [TASK],
      run="launch", risk="gasto", confirm="--confirm-spend",
      help="cmd_help_aprobar_plan"),
    # 3. Agent and changes ------------------------------------------------------------------------------------------
    C("agent", "cmd_group_agents", "cmd_title_agente", ["agent"],
      [F("carpeta", "folder", None, "cmd_field_folder", True), F("tarea_txt", "area", None, "cmd_field_agent_task", True),
       F("provider", "choice", "--provider", "cmd_field_agent", choices=P), F("model", "text", "--model", "cmd_field_model"),
       F("effort", "choice", "--effort", "cmd_field_effort", choices=EFFORTS),
       F("data", "choice", "--data", "cmd_field_data", choices=DATA, dflt="personal"),
       F("proyecto", "name", "--project", "cmd_field_project"), F("modo", "choice", "--mode", "cmd_field_permissions", choices=MODOS),
       F("session", "name", "--session", "cmd_field_chat_session"),
       F("allow_path", "multi", "--allow-path", "cmd_field_allow_paths"),
       F("deny_path", "multi", "--deny-path", "cmd_field_deny_paths"),
       F("continue_copy", "task", "--continue-copy", "cmd_field_continue_copy")],
      run="launch", risk="gasto", confirm="--confirm-spend", preview="estimate", est=("provider", "tarea_txt"),
      help="cmd_help_agente"),
    C("duel", "cmd_group_agents", "cmd_title_duel", ["duel"],
      [F("folder", "folder", None, "cmd_field_folder", True), F("task", "area", None, "cmd_field_agent_task", True),
       F("provider", "multi", "--provider", "cmd_field_duel_agents", True, P),
       F("data", "choice", "--data", "cmd_field_data", choices=DATA, dflt="personal"),
       F("project", "name", "--project", "cmd_field_project"), F("session", "name", "--session", "cmd_field_chat_session"),
       F("allow_path", "multi", "--allow-path", "cmd_field_allow_paths"),
       F("deny_path", "multi", "--deny-path", "cmd_field_deny_paths")],
      run="launch", risk="gasto", confirm="--confirm-spend", preview="estimate", est=("provider", "task"),
      help="cmd_help_duel"),
    C("changes", "cmd_group_agents", "cmd_title_cambios", ["changes"], [TASK], review=True,
      help="cmd_help_cambios"),
    C("apply", "cmd_group_agents", "cmd_title_aplicar", ["apply"],
      [TASK, F("archivo", "multi", "--file", "cmd_field_files_only"), F("bloque", "multi", "--hunk", "cmd_field_hunks_only"),
       F("allow_path", "multi", "--allow-path", "cmd_field_allow_paths"),
       F("deny_path", "multi", "--deny-path", "cmd_field_deny_paths")],
      risk="irreversible", confirm="--yes", preview="dry"),
    C("undo", "cmd_group_agents", "cmd_title_undo", ["undo"],
      [F("tarea", "task", label="cmd_field_task", req=False)],
      risk="irreversible", confirm="--yes", preview="dry",
      help="cmd_help_undo"),
    C("discard", "cmd_group_agents", "cmd_title_descartar", ["discard"], [TASK],
      risk="irreversible", confirm="--yes", preview="dry"),
    C("commit-task", "cmd_group_agents", "cmd_title_commit_tarea", ["commit-task"],
      [TASK, F("mensaje", "area", "--message", "cmd_field_message")],
      risk="irreversible", confirm="--yes", preview="dry"),
    C("delegate", "cmd_group_agents", "cmd_title_delegate", ["delegate"],
      [F("repo", "folder", "--repo", "cmd_field_repo", True), F("file", "text", "--file", "cmd_field_file", True),
       F("function", "text", "--function", "cmd_field_function", True), F("instruction", "area", "--instruction", "cmd_field_instruction", True),
       F("tests", "text", "--tests", "cmd_field_tests_cmd"), F("test_hint", "text", "--test-hint", "cmd_field_test_hint"),
       F("provider", "multi", "--provider", "cmd_field_providers", choices=P), F("model", "text", "--model", "cmd_field_model"),
       F("base", "text", "--base", "cmd_field_base_branch"), F("max_attempts", "int", "--max-attempts", "cmd_field_max_attempts"),
       F("data", "choice", "--data", "cmd_field_data", choices=DATA, dflt="personal"),
       F("effort", "choice", "--effort", "cmd_field_effort", choices=EFFORTS),
       F("use_reserve", "bool", "--use-reserve", "cmd_field_use_reserve")],
      run="launch", risk="irreversible", preview="estimate", est=("provider", "instruction")),
    C("reassign", "cmd_group_agents", "cmd_title_reassign", ["reassign"],
      [TASK, F("to", "choice", "--to", "cmd_field_reassign_to", True, P), F("attempt", "attempt", "--attempt", "cmd_field_attempt"),
       F("model", "text", "--model", "cmd_field_model"), F("use_reserve", "bool", "--use-reserve", "cmd_field_use_reserve")],
      run="launch", risk="gasto", preview="estimate", est=("to", None)),
    C("permissions", "cmd_group_agents", "cmd_title_permisos", ["permissions"],
      [F("proyecto", "name", None, "cmd_field_project", True, dflt="general"), F("modo", "choice", "--mode", "cmd_field_mode", choices=MODOS),
       F("herramientas", "text", "--tools", "cmd_field_tool_rules"), F("umbral", "int", "--threshold", "cmd_field_threshold")],
      help="cmd_help_permisos"),
    C("approvals", "cmd_group_agents", "cmd_title_aprobaciones", ["approvals"], [F("dias", "int", "--days", "cmd_field_days")]),
    # 4. Everything else --------------------------------------------------------------------------------------------
    C("init", "cmd_group_projects", "cmd_title_nuevo", ["init"],
      [F("carpeta", "folder", None, "cmd_field_folder", True), F("aprobar", "text", "--approve", "cmd_field_approve_items")],
      risk="irreversible", risk_if=("aprobar", True), confirm="--yes", preview="dry",
      help="cmd_help_nuevo"),
    C("project", "cmd_group_projects", "cmd_title_proyecto", ["project"],
      [F("proyecto", "name", None, "cmd_field_project", True, dflt="general"),
       F("agregar", "multi", "--add", "cmd_field_add_files"), F("quitar", "multi", "--remove", "cmd_field_remove_files")],
      help="cmd_help_proyecto"),
    C("brief", "cmd_group_projects", "cmd_title_ficha", ["brief"],
      [F("proyecto", "name", None, "cmd_field_project", True, dflt="general"),
       F("accion", "choice", None, "cmd_field_action", choices=["view", "update", "history", "accept", "discard"],
         dflt="view")], timeout=200,
      help="cmd_help_ficha"),
    C("chat", "cmd_group_projects", "cmd_title_chat", ["chat"],
      [F("proyecto", "name", None, "cmd_field_project", True, dflt="general"), F("sesion", "name", None, "cmd_field_session", True),
       F("titulo", "text", "--title", "cmd_field_title"), F("fijar", "bool", "--pin", "cmd_field_pin"),
       F("desfijar", "bool", "--unpin", "cmd_field_unpin"), F("rama", "text", "--branch", "cmd_field_branch_from"),
       F("incluir", "bool", "--include", "cmd_field_include_turn")],
      help="cmd_help_chat"),
    C("map", "cmd_group_projects", "cmd_title_map", ["map"], [F("repo", "folder", "--repo", "cmd_field_repo")]),
    C("gh", "cmd_group_projects", "cmd_title_gh", ["gh"], [F("args", "words", None, "cmd_field_gh_args", True)],
      risk="irreversible", confirm="--yes", preview="dry", timeout=90,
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
      [F("days", "int", "--days", "cmd_field_days"), F("desde", "text", "--since", "cmd_field_since")]),
    C("usage", "cmd_group_reports", "cmd_title_consumo", ["usage"],
      [F("dias", "int", "--days", "cmd_field_days"), F("por", "choice", "--by", "cmd_field_group_by", choices=["mode", "model"])]),
    C("today", "cmd_group_reports", "today_title", ["today"]),
    C("backup", "cmd_group_reports", "cmd_title_backup", ["backup"]),
    C("backup-now", "cmd_group_reports", "cmd_title_backup_now", ["backup", "now"]),
    C("check", "cmd_group_reports", "cmd_title_check", ["check"], help="cmd_help_check"),
    C("eval-recall", "cmd_group_reports", "cmd_title_eval_recuerda", ["eval", "recall"],
      timeout=2500, help="cmd_help_eval_recuerda"),
    C("handoff", "cmd_group_reports", "cmd_title_handoff", ["handoff"],
      [F("write", "bool", "--write", "cmd_field_write_handoff")]),
    C("tools", "cmd_group_reports", "cmd_title_herramientas", ["tools"],
      [F("auditar", "bool", "--audit", "cmd_field_audit_argv"), F("dias", "int", "--days", "cmd_field_days")]),
    C("reconcile", "cmd_group_reports", "cmd_title_reconcile", ["reconcile"]),
    C("quota-set", "cmd_group_models", "cmd_title_quota_set", ["quota", "set"],
      [F("provider", "choice", None, "cmd_field_provider", True, P), F("remaining", "int", "--remaining", "cmd_field_remaining_pct", True),
       F("window", "text", "--window", "cmd_field_window"), F("resets", "text", "--resets", "cmd_field_resets"),
       F("source", "text", "--source", "cmd_field_source")]),
    C("account", "cmd_group_models", "cmd_title_account", ["account", "set"],
      [F("provider", "choice", None, "cmd_field_provider", True, P), F("label", "text", None, "cmd_field_label", True)]),
]
_ID_ALIASES = {
    "agente": "agent", "cambios": "changes", "aplicar": "apply", "descartar": "discard",
    "commit-tarea": "commit-task", "orquestador": "orchestrator", "aprobar-plan": "approve-plan",
    "permisos": "permissions", "aprobaciones": "approvals", "proyecto": "project",
    "ficha": "brief", "buscar": "search", "consumo": "usage", "herramientas": "tools",
    "nuevo": "init", "plan-ejecutar": "plan-run", "eval-recuerda": "eval-recall",
}
BY_ID = {c["id"]: c for c in CATALOG}
for _old, _new in _ID_ALIASES.items():
    BY_ID[_old] = BY_ID[_new]
EXCLUDED = {"ui": "this very window", "app": "this very window",
            "local": "server until Ctrl+C; questions already start the local launcher on demand",
            "settings": "managed in the Settings screen (Ctrl+,)",
            "setup": "built into the app guided setup screen",
            "template": "managed in project settings and picked directly from the composer or command palette",
            "statusline": "runs inside Claude Code's status bar, not from this window",
            "console": "interactive terminal console, not run inside the web window"}

# Same names accepted by the CLI for projects and sessions (sessions.valid), e.g. "2026-01-15 09:30";
# they start with a letter or digit, so they are never parsed as options, and pass in argv without a shell.
NAME_RE = re.compile(r"^[\w][\w .:-]{0,59}$", re.UNICODE)
TASK_RE = re.compile(r"^T-[A-Za-z0-9_-]{1,40}$")
ATT_RE = re.compile(r"^A-[A-Za-z0-9_-]{1,40}$")
CTRL_RE = re.compile(r"[\x00-\x08\x0b-\x1f\x7f]")


def _msg(lang: str | None) -> dict[str, str]:
    return messages.catalog(lang or messages.installation_language())


def _label(field: dict, tr: dict[str, str]) -> str:
    return tr.get(field["label"], field["label"])


def catalog(provider_names: list[str], lang: str | None = None) -> dict:
    """Catalog payload for the web page, with provider choices resolved. 0 tokens."""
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
    """Validate a field value and return it as a list of strings (empty = omitted)."""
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
        if field["flag"] in ("--step", "--paso") and not all(x.isdigit() for x in items):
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
    """Full validated argv. Raises ValueError with a UI-facing message."""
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
    if cmd["id"] == "plan" and pos and pos[0].split()[:1] in (["run"], ["ejecutar"]):
        raise ValueError(tr["cmd_err_plan_objective"])
    if cmd["id"] == "ask" and args.get("model") and len(args.get("provider") or []) != 1:
        raise ValueError(tr["cmd_err_model_single_provider"])
    if confirmed and cmd["confirm"]:
        opts.append(cmd["confirm"])
    opts += extra or []
    pos = cmd["argv"][1:] + pos             # "plan ejecutar", "note add", etc.: positional words placed after "--"
    return [sys.executable, "-B", "-m", "chorastra", cmd["argv"][0], *opts, *(["--", *pos] if pos else [])]


def estimate_text(store, cfg, home: Path, cmd: dict, args: dict) -> str:
    """Predicted cost without calling any provider (consumo.estimate): measured client fixed cost + prompt/4."""
    from . import adapters as ad
    from . import orchestration
    from .usage import estimate, render_estimate
    field, text_field = cmd.get("est") or (None, None)
    names = args.get(field) if field else None
    names = names if isinstance(names, list) else [names] if names else []
    if not names and cmd["id"] == "plan":
        names = orchestration.get(home, args.get("project") or "general")["cadena"][:1]
    reg = ad.registry(cfg)
    prompt_chars = len(str(args.get(text_field) or "")) + 2000
    if cmd["id"] == "follow" and args.get("tarea") and args.get("op") in ("critique", "synthesize"):
        t, att = store.task(args["tarea"])
        if t:
            from .stages import review_prompt
            try:
                prompt_chars = len(review_prompt(args["op"], t, att, with_context=not args.get("no_context")))
            except ValueError:
                pass
    rows = [estimate(store, reg[n], prompt_chars) for n in names if n in reg]
    if not rows:
        return messages.message(cfg, "cmd_est_by_rule")
    return render_estimate(rows, cfg)


def through(server, argv: list[str]) -> list[str]:
    """The same command for the program in front of the app, which starts faster. What it does not do, it hands over."""
    program = getattr(server, "program", None)
    if argv[1:4] == ["-B", "-m", "chorastra"] and program and os.path.isfile(program):
        return [program, *argv[4:]]
    return argv


def run_sync(argv: list[str], env: dict, cwd: Path, timeout: float = 60) -> dict:
    r = subprocess.run(argv, cwd=cwd, capture_output=True, text=True, encoding="utf-8", errors="replace",
                       stdin=subprocess.DEVNULL, timeout=timeout, env=env,
                       creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    out = (r.stdout + ("\n" if r.stdout and r.stderr else "") + r.stderr).strip()
    return {"rc": r.returncode, "ok": r.returncode == 0, "out": out[-30000:]}


def list_dirs(path: str | None, lang: str | None = None) -> dict:
    """Folder picker: subdirectories of a local path, read-only and 0 tokens. Without a path, returns the user
    home directory and drive roots. Names starting with "." are skipped (config, not projects)."""
    tr = _msg(lang)
    base = Path(path).expanduser() if path else Path.home()
    if not base.is_dir():
        raise ValueError(tr["cmd_dir_missing"])
    base = base.resolve()
    from .policy import is_credential_path, is_protected
    if is_protected(base) or is_credential_path(base):
        raise ValueError(tr["sec_dir_protected"])
    try:
        dirs = sorted((e.name for e in os.scandir(base) if not e.name.startswith(".") and e.is_dir(follow_symlinks=False)),
                      key=str.lower)
    except OSError as e:
        raise ValueError(tr["cmd_dir_unreadable"].format(reason=e.strerror or e))
    roots = [f"{d}:\\" for d in string.ascii_uppercase if os.path.isdir(f"{d}:\\")] if os.name == "nt" else ["/"]
    return {"path": str(base), "parent": str(base.parent) if base.parent != base else None,
            "dirs": dirs[:500], "more": len(dirs) > 500, "home": str(Path.home()), "roots": roots}
