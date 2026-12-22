"""Planetarium grouped help rendering and root ArgumentParser construction."""
from __future__ import annotations

import argparse
import sys

from . import term
from .cli_admin import (
    _cmd_consumo_lazy,
    cmd_account,
    cmd_app,
    cmd_check,
    cmd_handoff,
    cmd_local,
    cmd_local_models,
    cmd_map,
    cmd_memory,
    cmd_models,
    cmd_note,
    cmd_quota,
    cmd_report,
    cmd_settings,
    cmd_ui,
)
from .cli_ask import cmd_ask, cmd_follow
from .cli_common import choice_map
from .cli_tasks import (
    cmd_cancel,
    cmd_context,
    cmd_delegate,
    cmd_dismiss,
    cmd_list,
    cmd_reassign,
    cmd_reconcile,
    cmd_sessions,
    cmd_show,
    cmd_verdict,
)
from .templates import cmd_template
from .version import project_version


_ORIG_ARGPARSE_GETTEXT = argparse._

_ARGPARSE_ES: dict[str, str] = {
    " (default: %(default)s)": " (por defecto: %(default)s)",
    "%(heading)s:": "%(heading)s:",
    "%(prog)s: error: %(message)s\n": "%(prog)s: error: %(message)s\n",
    "%(prog)s: warning: %(message)s\n": "%(prog)s: aviso: %(message)s\n",
    "ambiguous option: %(option)s could match %(matches)s": "opción ambigua: %(option)s podría coincidir con %(matches)s",
    'argument "-" with mode %r': 'argumento "-" con modo %r',
    "argument %(argument_name)s: %(message)s": "argumento %(argument_name)s: %(message)s",
    "argument '%(argument_name)s' is deprecated": "el argumento '%(argument_name)s' está obsoleto",
    "can't open '%(filename)s': %(error)s": "no se puede abrir '%(filename)s': %(error)s",
    "command '%(parser_name)s' is deprecated": "el comando '%(parser_name)s' está obsoleto",
    "expected at least one argument": "se esperaba al menos un argumento",
    "expected at most one argument": "se esperaba como máximo un argumento",
    "expected one argument": "se esperaba un argumento",
    "ignored explicit argument %r": "argumento explícito ignorado %r",
    "invalid %(type)s value: %(value)r": "valor %(type)s inválido: %(value)r",
    "invalid choice: %(value)r (choose from %(choices)s)": "opción inválida: %(value)r (elige entre %(choices)s)",
    "not allowed with argument %s": "no permitido con el argumento %s",
    "one of the arguments %s is required": "uno de los argumentos %s es obligatorio",
    "option '%(option)s' is deprecated": "la opción '%(option)s' está obsoleta",
    "options": "opciones",
    "positional arguments": "argumentos posicionales",
    "show program's version number and exit": "muestra la versión del programa y sale",
    "show this help message and exit": "muestra este mensaje de ayuda y sale",
    "subcommands": "subcomandos",
    "the following arguments are required: %s": "los siguientes argumentos son obligatorios: %s",
    "unexpected option string: %s": "opción inesperada: %s",
    "unknown parser %(parser_name)r (choices: %(choices)s)": "subcomando desconocido %(parser_name)r (opciones: %(choices)s)",
    "unrecognized arguments: %s": "argumentos no reconocidos: %s",
    "usage: ": "uso: ",
}


def install_argparse_translator(language: str) -> None:
    """Translate stdlib argparse headings and error messages when interface language is Spanish."""
    if language == "es":
        argparse._ = lambda text: _ARGPARSE_ES.get(text, _ORIG_ARGPARSE_GETTEXT(text))
    else:
        argparse._ = _ORIG_ARGPARSE_GETTEXT


HELP_GROUPS: tuple[tuple[str, tuple[str, ...]], ...] = (
    ("cli_help_group_start", ("setup", "app", "ui", "check", "models", "settings", "init")),
    ("cli_help_group_ask", ("ask", "show", "list", "follow", "context", "verdict", "reassign", "cancel", "dismiss")),
    ("cli_help_group_agents", ("agent", "changes", "apply", "undo", "discard", "commit-task", "delegate", "plan", "orchestrator", "approve-plan", "permissions", "approvals")),
    ("cli_help_group_projects", ("project", "template", "brief", "sessions", "chat", "search", "memory", "note", "map", "gh")),
    ("cli_help_group_quotas", ("quota", "usage", "report", "account", "statusline", "tools")),
    ("cli_help_group_maintenance", ("reconcile", "local", "local-models", "eval", "handoff")),
)

ESSENTIAL_COMMANDS: frozenset[str] = frozenset({
    "setup", "app", "ui", "check", "models", "settings", "init",
    "ask", "show", "list",
    "agent", "changes", "apply", "undo", "plan",
    "brief", "memory", "template",
    "quota", "usage",
})

SPANISH_COMMAND_ALIASES: dict[str, str] = {
    "asistente": "setup",
    "ajustes": "settings",
    "agente": "agent",
    "cambios": "changes",
    "aplicar": "apply",
    "deshacer": "undo",
    "descartar": "discard",
    "commit-tarea": "commit-task",
    "orquestador": "orchestrator",
    "aprobar-plan": "approve-plan",
    "permisos": "permissions",
    "aprobaciones": "approvals",
    "proyecto": "project",
    "plantilla": "template",
    "ficha": "brief",
    "buscar": "search",
    "consumo": "usage",
    "herramientas": "tools",
    "nuevo": "init",
}


def render_help(
    labels: dict[str, str],
    cmd_helps: dict[str, str],
    *,
    show_all: bool = False,
    theme: term.Theme | None = None,
) -> str:
    """Render Planetarium grouped help for `chorastra --help` (essential ~16) and `--help all` (all)."""
    th = term.current() if theme is None else theme
    lines = [
        th.header(labels["cli_help_usage_line"]),
        "",
        *th.wrap(labels["cli_help_tagline"], indent=2, color="muted"),
    ]

    def append_command(name: str) -> None:
        column = max(16, len(name) + 4)
        desc = th.wrap(cmd_helps[name], indent=column, color="cream")
        head = f"  {th.style(name, 'cyan')}"
        if desc:
            lines.append(f"{head}{' ' * (column - len(name) - 2)}{desc[0][column:]}")
            lines.extend(desc[1:])
        else:
            lines.append(head)

    seen: set[str] = set()
    shown_count = 0
    for group_key, names in HELP_GROUPS:
        present = [n for n in names if n in cmd_helps and (show_all or n in ESSENTIAL_COMMANDS)]
        if not present:
            continue
        lines.append("")
        lines.append(th.section(labels[group_key]))
        for name in present:
            seen.add(name)
            shown_count += 1
            append_command(name)

    if show_all:
        extras = [n for n in cmd_helps if n not in seen]
        if extras:
            lines.append("")
            lines.append(th.section(labels["cli_help_group_maintenance"]))
            for name in extras:
                shown_count += 1
                append_command(name)

    lines.append("")
    lines.append(th.section(labels["cli_help_section_symbols"]))
    sym_pairs = [
        (th.icon("brand"), labels["cli_help_sym_brand"]),
        (th.icon("paid"), labels["cli_help_sym_paid"]),
        (th.icon("local"), labels["cli_help_sym_local"]),
        (th.icon("warn"), labels["cli_help_sym_warn"]),
        (th.icon("off"), labels["cli_help_sym_off"]),
        (th.icon("error"), labels["cli_help_sym_error"]),
        (th.icon("summary"), labels["cli_help_sym_summary"]),
    ]
    # Pack symbol legend cleanly across lines without exceeding th.width.
    sep = f"  {th.style(th.sym('dot'), 'faint')}  "
    sep_w = term.visible_len(sep)
    cur = "  "
    cur_w = 2
    for icon, lbl in sym_pairs:
        piece = f"{icon} {th.style(lbl, 'muted')}"
        pw = term.visible_len(piece)
        if cur_w > 2 and cur_w + sep_w + pw > th.width:
            lines.append(cur)
            cur = f"  {piece}"
            cur_w = 2 + pw
        else:
            if cur_w > 2:
                cur += sep + piece
                cur_w += sep_w + pw
            else:
                cur += piece
                cur_w += pw
    if cur_w > 2:
        lines.append(cur)

    lines.append("")
    lines.append(th.section(labels["cli_help_group_options"]))
    lines.extend(th.kv("--plain", labels["cli_help_plain"], label_width=13, value_color="muted"))
    lines.extend(th.kv("--version", labels["cli_help_version"], label_width=13, value_color="muted"))
    lines.extend(th.kv("-h, --help", labels["cli_help_opt_help"], label_width=13, value_color="muted"))

    lines.append("")
    lines.append(th.section(labels["cli_help_section_example"]))
    examples = [
        ("chorastra check", labels["cli_help_ex_check"]),
        (labels["cli_help_ex_ask_cmd"], labels["cli_help_ex_ask"]),
        ("chorastra app", labels["cli_help_ex_app"]),
    ]
    ex_w = 36
    for cmd_s, desc in examples:
        if 2 + ex_w + 2 + len(th.safe(desc)) <= th.width:
            pad = " " * max(2, ex_w - len(cmd_s))
            lines.append(f"  {th.style(cmd_s, 'brass')}{pad}{th.style(desc, 'muted')}")
        else:
            lines.extend(th.wrap(cmd_s, indent=2, color="brass"))
            lines.extend(th.wrap(desc, indent=4, color="muted"))

    lines.append("")
    if not show_all and shown_count < len(cmd_helps):
        footer = labels["cli_help_footer_more"].format(shown=shown_count, total=len(cmd_helps))
    else:
        footer = labels["cli_help_footer"]
    lines.extend(th.summary_lines(footer, color="cream"))
    return "\n".join(lines) + "\n"


class _PlanetariumParser(argparse.ArgumentParser):
    """Root ArgumentParser that renders Planetarium grouped help on `chorastra --help`."""

    def __init__(self, *args, labels: dict[str, str] | None = None, **kwargs):
        super().__init__(*args, **kwargs)
        self._chorastra_labels = labels
        self._chorastra_sub = None
        self._missing_prompt_message = None

    def parse_known_args(self, args=None, namespace=None):
        if self._chorastra_sub is not None:
            args = list(sys.argv[1:] if args is None else args)
            for index, token in enumerate(args):
                if token == "--":
                    break
                if not token.startswith("-"):
                    args[index] = SPANISH_COMMAND_ALIASES.get(token, token)
                    break
        parsed, extra = super().parse_known_args(args, namespace)
        if self._missing_prompt_message and parsed.prompt is None and parsed.template is None:
            self.error(self._missing_prompt_message)
        return parsed, extra

    def format_help(self, *, show_all: bool = False) -> str:
        if self._chorastra_labels is None or self._chorastra_sub is None:
            return super().format_help()
        cmd_helps: dict[str, str] = {}
        for action in self._chorastra_sub._choices_actions:
            cmd_helps[action.dest] = action.help or ""
        return render_help(self._chorastra_labels, cmd_helps, show_all=show_all, theme=term.current())


def build_parser(labels: dict[str, str]) -> argparse.ArgumentParser:
    """Build the root Chorastra ArgumentParser with all subcommands and hidden Spanish aliases."""
    budget_type = choice_map(
        {"economic": "economico", "normal": "normal", "deep": "profundo",
         "economico": "economico", "profundo": "profundo"},
        "economic, normal, deep",
    )
    usage_by_type = choice_map(
        {"mode": "modo", "model": "modelo", "modo": "modo", "modelo": "modelo"},
        "mode, model",
    )
    verdict_val_type = choice_map(
        {"accepted": "aceptada", "rejected": "rechazada", "aceptada": "aceptada", "rechazada": "rechazada"},
        "accepted, rejected",
    )
    verdict_by_type = choice_map(
        {"human": "humano", "claude": "claude", "humano": "humano"},
        "human, claude",
    )
    exclude_part_type = choice_map(
        {
            "instructions": "instructions",
            "memory": "memory",
            "knowledge": "knowledge",
            "history": "history",
            "files": "files",
            "instrucciones": "instructions",
            "memoria": "memory",
            "conocimiento": "knowledge",
            "historial": "history",
            "archivos": "files",
        },
        "instructions, memory, knowledge, history, files",
    )

    p = _PlanetariumParser(prog="chorastra", description=labels["cli_description"], labels=labels)
    p.add_argument("--plain", action="store_true", help=labels["cli_help_plain"])
    p.add_argument("--version", action="version", version=f"%(prog)s {project_version() or labels['version_unavailable']}",
                   help=labels["cli_help_version"])
    s = p.add_subparsers(dest="cmd", required=True)
    p._chorastra_sub = s
    q = s.add_parser("ask", help=labels["cli_help_ask"])
    q._missing_prompt_message = labels["cli_ask_missing_prompt"]
    q.add_argument("prompt", nargs="?")
    q.add_argument("--template", metavar="NAME", help=labels["template_ask_help"])
    q.add_argument("--var", action="append", metavar="FIELD=VALUE", help=labels["template_var_help"])
    q.add_argument("-p", "--provider", action="append",
                   help=labels["cli_help_ask_provider"])
    q.add_argument("--map", action="store_true", help=labels["cli_help_ask_map"])
    q.add_argument("--memory", nargs="?", const="chorastra", metavar="PROJECT",
                   help=labels["cli_help_ask_memory"])
    q.add_argument("--prefer", choices=["auto", "local", "commercial"], default="auto", help=labels["cli_help_ask_preference"])
    q.add_argument("-m", "--model")
    q.add_argument("--auditor", help=labels["cli_help_ask_auditor"])
    q.add_argument("--auditor-model", help=labels["cli_help_ask_auditor_model"])
    q.add_argument("-f", "--file", action="append", help=labels["cli_help_ask_file"])
    q.add_argument("--tool", dest="herramienta", action="append", metavar="NAME",
                   help=labels["cli_help_ask_tool"])
    q.add_argument("--herramienta", dest="herramienta", action="append", help=argparse.SUPPRESS)
    q.add_argument("--image", dest="image", action="append", metavar="PATH",
                   help=labels["cli_help_ask_image"])
    q.add_argument("--imagen", dest="image", action="append", help=argparse.SUPPRESS)
    q.add_argument("--data", default="personal", help=labels["cli_help_ask_data"])
    q.add_argument("--timeout", type=float)
    q.add_argument("--json", action="store_true")
    q.add_argument("--use-reserve", action="store_true", help=labels["cli_help_ask_reserve"])
    q.add_argument("--allow-self", action="store_true",
                   help=labels["cli_help_ask_self"])
    q.add_argument("--find", help=labels["cli_help_ask_find"])
    q.add_argument("--effort", choices=["none", "low", "medium", "high", "xhigh", "max"],
                   help=labels["cli_help_ask_effort"])
    q.add_argument("--repo", help=labels["cli_help_ask_repo"])
    q.add_argument("--budget", type=int, help=labels["cli_help_ask_character_budget"])
    q.add_argument("--project", default="general", help=labels["cli_help_ask_project"])
    q.add_argument("--session", help=labels["cli_help_ask_session"])
    q.add_argument("--history-budget", dest="presupuesto", type=budget_type, metavar="{economic,normal,deep}",
                   help=labels["cli_help_ask_history_budget"])
    q.add_argument("--presupuesto", dest="presupuesto", type=budget_type, help=argparse.SUPPRESS)
    q.add_argument("--no-history", dest="no_history", action="store_true",
                   help=labels["cli_help_ask_no_history"])
    q.add_argument("--sin-historial", dest="no_history", action="store_true", help=argparse.SUPPRESS)
    q.add_argument("--handoff", dest="handoff", default=None, help=argparse.SUPPRESS)
    q.add_argument("--exclude", dest="exclude", action="append", type=exclude_part_type,
                   metavar="{instructions,memory,knowledge,history,files}",
                   help=labels["cli_help_ask_exclude"])
    q.add_argument("--with-checks", dest="with_checks", action="store_true",
                   help=labels["cli_help_ask_with_checks"])
    q.add_argument("--continue", dest="continue_from", metavar="ATTEMPT",
                   help=labels["cli_help_ask_resume"])
    q.add_argument("--and", dest="more", action="append", metavar="QUESTION",
                   help=labels["cli_help_ask_additional_question"])
    q.add_argument("--y", dest="more", action="append", help=argparse.SUPPRESS)
    q.add_argument("--estimate", dest="estimate_only", action="store_true",
                   help=labels["cli_help_ask_estimate"])
    q.add_argument("--estimar", dest="estimate_only", action="store_true", help=argparse.SUPPRESS)
    q.set_defaults(fn=cmd_ask)

    x = s.add_parser("template", help=labels["template_cli_help"])
    template_ops = x.add_subparsers(dest="template_action", required=True)
    for action in ("list", "add", "remove"):
        op = template_ops.add_parser(action, help=labels["template_cli_" + action])
        op.add_argument("--project", default="general", help=labels["cli_help_ask_project"])
        if action != "list":
            op.add_argument("name", help=labels["template_name"])
        if action == "add":
            op.add_argument("body", help=labels["template_cli_body"])
        op.set_defaults(fn=cmd_template)

    x = s.add_parser("context", help=labels["cli_help_context"])
    x.add_argument("find", nargs="?", help=labels["cli_help_context_terms"])
    x.add_argument("--find", dest="find_opt", metavar="TERMS", help=labels["cli_help_context_terms"])
    x.add_argument("--question")
    x.add_argument("--repo"); x.add_argument("--budget", type=int)
    x.add_argument("--json", action="store_true"); x.set_defaults(fn=cmd_context)
    x = s.add_parser("show", help=labels["cli_help_show"]); x.add_argument("task"); x.add_argument("--json", action="store_true"); x.set_defaults(fn=cmd_show)
    x = s.add_parser("sessions", help=labels["cli_help_session_list"])
    x.set_defaults(fn=cmd_sessions)
    x = s.add_parser("list", help=labels["cli_help_list"]); x.add_argument("-n", type=int, default=15)
    x.add_argument("--pending", dest="pending", action="store_true", help=labels["cli_help_session_pending"])
    x.add_argument("--pendientes", dest="pending", action="store_true", help=argparse.SUPPRESS)
    x.add_argument("--since", dest="since", help=labels["cli_help_session_since"])
    x.add_argument("--desde", dest="since", help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_list)
    x = s.add_parser("cancel", help=labels["cli_help_cancel"]); x.add_argument("task"); x.set_defaults(fn=cmd_cancel)
    x = s.add_parser("reconcile", help=labels["cli_help_reconcile"]); x.set_defaults(fn=cmd_reconcile)
    x = s.add_parser("quota", help=labels["cli_help_quota"])
    x.add_argument("action", nargs="?", choices=["show", "set"], default="show"); x.add_argument("provider", nargs="?")
    x.add_argument("--remaining", type=float); x.add_argument("--window"); x.add_argument("--resets")
    x.add_argument("--source", default="observación manual del usuario")
    x.add_argument("--refresh", action="store_true"); x.set_defaults(fn=cmd_quota)
    x = s.add_parser("models", help=labels["cli_help_model_list"])
    x.add_argument("--refresh", action="store_true", help=labels["cli_help_model_refresh"])
    x.add_argument("--list", action="store_true", help=labels["cli_help_model_families"])
    x.set_defaults(fn=cmd_models)
    x = s.add_parser("note", help=labels["cli_help_note"])
    x.add_argument("action", choices=["add", "close", "list", "show"])
    x.add_argument("kind", nargs="?"); x.add_argument("text", nargs="?"); x.add_argument("--ref")
    x.add_argument("--project", default="chorastra", help=labels["cli_help_note_project"])
    x.set_defaults(fn=cmd_note)
    x = s.add_parser("dismiss", help=labels["cli_help_dismiss"])
    x.add_argument("task"); x.add_argument("--reason", required=True); x.set_defaults(fn=cmd_dismiss)
    x = s.add_parser("local", help=labels["cli_help_local"])
    x.add_argument("name", choices=["qwen-iq4"]); x.set_defaults(fn=cmd_local)
    x = s.add_parser("check", help=labels["cli_help_check"])
    x.set_defaults(fn=cmd_check)
    x = s.add_parser("settings", help=labels["cli_help_settings"])
    x.add_argument("key", nargs="?", metavar="SETTING", help=labels["cli_help_settings_key"])
    x.add_argument("value", nargs="?", metavar="VALUE", help=labels["cli_help_settings_value"])
    x.set_defaults(fn=cmd_settings)
    x = s.add_parser("memory", help=labels["cli_help_memory"])
    x.add_argument("action", choices=["brief", "pending", "accept", "reject"])
    x.add_argument("task", nargs="?", help=labels["cli_help_memory_task"])
    x.add_argument("--project", default="chorastra"); x.add_argument("--budget", type=int, default=3000)
    x.set_defaults(fn=cmd_memory)
    x = s.add_parser("reassign", help=labels["cli_help_reassign"])
    x.add_argument("task"); x.add_argument("--to", required=True); x.add_argument("--attempt")
    x.add_argument("-m", "--model"); x.add_argument("--timeout", type=float); x.add_argument("--json", action="store_true")
    x.add_argument("--use-reserve", action="store_true"); x.add_argument("--allow-self", action="store_true")
    x.set_defaults(fn=cmd_reassign)
    x = s.add_parser("delegate", help=labels["cli_help_delegate"])
    x.add_argument("--repo", required=True); x.add_argument("--file", required=True)
    x.add_argument("--function", required=True); x.add_argument("--instruction", required=True)
    x.add_argument("--tests", required=True, help=labels["cli_help_delegate_tests"])
    x.add_argument("--test-hint", help=labels["cli_help_delegate_test_file"])
    x.add_argument("-p", "--provider", default="auto", help=labels["cli_help_delegate_provider"])
    x.add_argument("-m", "--model")
    x.add_argument("--base"); x.add_argument("--max-attempts", type=int, default=2)
    x.add_argument("--data", default="personal"); x.add_argument("--use-reserve", action="store_true")
    x.add_argument("--allow-self", action="store_true")
    x.add_argument("--effort", help=labels["cli_help_delegate_effort"])
    x.set_defaults(fn=cmd_delegate)
    x = s.add_parser("account", help=labels["cli_help_account"])
    x.add_argument("action", nargs="?", choices=["show", "set"], default="show")
    x.add_argument("provider", nargs="?"); x.add_argument("label", nargs="?"); x.set_defaults(fn=cmd_account)
    x = s.add_parser("follow", help=labels["cli_help_follow"])
    x.add_argument("task"); x.add_argument("--op", required=True, choices=["compare", "critique", "synthesize"])
    x.add_argument("--by"); x.add_argument("-m", "--model"); x.add_argument("--effort")
    x.add_argument("--no-context", action="store_true", help=labels["cli_help_follow_no_context"])
    x.add_argument("--timeout", type=float); x.add_argument("--json", action="store_true")
    x.add_argument("--use-reserve", action="store_true"); x.add_argument("--allow-self", action="store_true")
    x.set_defaults(fn=cmd_follow)
    x = s.add_parser("map", help=labels["cli_help_map"])
    x.add_argument("--repo"); x.add_argument("--write", metavar="FILE"); x.set_defaults(fn=cmd_map)
    x = s.add_parser("usage", help=labels["cli_help_usage"])
    x.add_argument("--days", dest="days", type=float)
    x.add_argument("--dias", dest="days", type=float, help=argparse.SUPPRESS)
    x.add_argument("--json", action="store_true")
    x.add_argument("--by", dest="by", type=usage_by_type, metavar="{mode,model}", help=labels["cli_help_usage_view"])
    x.add_argument("--por", dest="by", type=usage_by_type, help=argparse.SUPPRESS)
    x.set_defaults(fn=_cmd_consumo_lazy)
    x = s.add_parser("report", help=labels["cli_help_report"])
    x.add_argument("--days", dest="days", type=float, default=7)
    x.add_argument("--dias", dest="days", type=float, help=argparse.SUPPRESS)
    x.add_argument("--json", action="store_true")
    x.add_argument("--since", dest="since", help=labels["cli_help_report_since"])
    x.add_argument("--desde", dest="since", help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_report)
    x = s.add_parser("verdict", help=labels["cli_help_verdict"])
    x.add_argument("task")
    x.add_argument("value", type=verdict_val_type, metavar="{accepted,rejected}")
    x.add_argument("--note")
    x.add_argument("--attempt", dest="attempt", help=labels["cli_help_verdict_attempt"])
    x.add_argument("--intento", dest="attempt", help=argparse.SUPPRESS)
    x.add_argument("--by", dest="by", type=verdict_by_type, default="humano", metavar="{human,claude}",
                   help=labels["cli_help_verdict_reviewer"])
    x.add_argument("--por", dest="by", type=verdict_by_type, help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_verdict)
    x = s.add_parser("ui", help=labels["cli_help_web_ui"])
    x.add_argument("--port", type=int, default=18800); x.add_argument("--open", action="store_true")
    x.set_defaults(fn=cmd_ui)
    x = s.add_parser("app", help=labels["cli_help_desktop_app"])
    x.add_argument("--port", type=int, default=18800)
    x.add_argument("--shortcut", dest="shortcut", nargs="?", const="", metavar="FOLDER",
                   help=labels["cli_help_app_shortcut"])
    x.add_argument("--acceso-directo", dest="shortcut", nargs="?", const="", help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_app)
    from . import agent                     # agent, changes, apply, discard, approve-plan, permissions, approvals
    local = s.add_parser("local-models", help=labels["cli_help_local_models"])
    local.add_argument("action", nargs="?", help=labels["cli_help_local_models_action"])
    local.add_argument("target", nargs="?", help=labels["cli_help_local_models_target"])
    local.add_argument("--name", help=labels["cli_help_local_models_name"])
    local.add_argument("--url", help=labels["cli_help_local_models_url"])
    local.add_argument("--style", choices=["ollama", "openai"], help=labels["cli_help_local_models_style"])
    local.add_argument("--vision", action="store_true", help=labels["cli_help_local_models_vision"])
    local.add_argument("--discover", nargs="?", const="__ALL__", metavar="URL", help=labels["cli_help_local_models_discover"])
    local.add_argument("--json", action="store_true", help=labels["cli_help_local_models_json"])
    local.set_defaults(fn=cmd_local_models)
    agent.register(s)
    from . import commit_tarea
    commit_tarea.register(s)
    from . import orquestar
    orquestar.register(s)
    from . import proyectos_cli          # project, chat, search
    proyectos_cli.register(s)
    from . import ficha_cli
    ficha_cli.register(s)
    from . import eval_recuerda
    eval_recuerda.register(s)
    from . import asistente; asistente.register(s)
    from . import setup_cli; setup_cli.register(s)
    from . import statusline; statusline.register(s)
    from . import herramientas_cli; herramientas_cli.register(s)     # tools (table and audit) and gh
    x = s.add_parser("handoff", help=labels["cli_help_handoff"]); x.add_argument("--write", action="store_true"); x.set_defaults(fn=cmd_handoff)
    return p
