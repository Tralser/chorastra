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


def _cmd_console_lazy(a):
    from .console import cmd_console
    return cmd_console(a)


HELP_GROUPS: tuple[tuple[str, tuple[str, ...]], ...] = (
    ("cli_help_group_start", ("console", "setup", "app", "ui", "today", "check", "models", "settings", "init")),
    ("cli_help_group_ask", ("ask", "show", "list", "follow", "context", "verdict", "reassign", "cancel", "dismiss")),
    ("cli_help_group_agents", ("agent", "duel", "changes", "apply", "undo", "discard", "commit-task", "delegate", "plan", "orchestrator", "approve-plan", "permissions", "approvals")),
    ("cli_help_group_projects", ("project", "template", "brief", "sessions", "chat", "search", "memory", "note", "map", "gh")),
    ("cli_help_group_quotas", ("quota", "usage", "report", "account", "statusline", "tools")),
    ("cli_help_group_maintenance", ("backup", "reconcile", "local", "local-models", "eval", "handoff")),
)

ESSENTIAL_COMMANDS: frozenset[str] = frozenset({
    "console", "setup", "app", "ui", "today", "check", "models", "settings", "init",
    "ask", "show", "list",
    "agent", "duel", "changes", "apply", "undo", "plan",
    "brief", "memory", "template",
    "quota", "usage",
})

SPANISH_COMMAND_ALIASES: dict[str, str] = {
    "consola": "console",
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

SUBCOMMAND_EXAMPLES: dict[str, tuple[tuple[str, str], ...]] = {
    "console": (
        ("chorastra console", "cli_subex_console_open"),
        ("chorastra console --project demo --folder .", "cli_subex_console_project"),
    ),
    "ask": (
        ('chorastra ask "Explain @diff" -p auto --estimate', "cli_subex_ask_estimate"),
        ('chorastra ask "Compare cache designs" -p claude -p codex', "cli_subex_ask_council"),
    ),
    "plan": (
        ('chorastra plan "Add input validation" --folder .', "cli_subex_plan_create"),
        ("chorastra plan run T-20261222-010000 --yes", "cli_subex_plan_run"),
    ),
    "agent": (
        ('chorastra agent . "Fix timezone bug in app.py" -p ollama --mode edit', "cli_subex_agent_run"),
    ),
    "backup": (
        ("chorastra backup now", "cli_subex_backup_now"),
        ("chorastra backup restore chorastra-20261223-101500.zip --yes", "cli_subex_backup_restore"),
    ),
    "duel": (
        ('chorastra duel . "Fix timezone bug in app.py" -p claude -p agy', "cli_subex_duel"),
    ),
    "apply": (
        ("chorastra apply T-20261222-010000 --yes", "cli_subex_apply_yes"),
        ("chorastra apply T-20261222-010000 --hunk app.py:0 --yes", "cli_subex_apply_hunk"),
    ),
    "undo": (
        ("chorastra undo", "cli_subex_undo_preview"),
        ("chorastra undo --yes", "cli_subex_undo_yes"),
    ),
    "brief": (
        ("chorastra brief general", "cli_subex_brief_view"),
        ("chorastra brief general update", "cli_subex_brief_update"),
    ),
    "memory": (
        ('chorastra memory brief "auth token refresh"', "cli_subex_memory_brief"),
    ),
    "local-models": (
        ("chorastra local-models --discover", "cli_subex_local_discover"),
        ("chorastra local-models add qwen3.5:9b", "cli_subex_local_add"),
    ),
    "settings": (
        ("chorastra settings language es", "cli_subex_settings_lang"),
    ),
}


def _action_value_token(action: argparse.Action) -> str:
    if action.metavar is not None:
        if isinstance(action.metavar, tuple):
            return " ".join(str(m) for m in action.metavar)
        return str(action.metavar)
    if action.choices is not None:
        return "{" + ",".join(str(c) for c in action.choices) + "}"
    return str(action.dest or "VALUE").upper()


def _compact_usage_parts(parser: argparse.ArgumentParser) -> tuple[str, str, str]:
    """Return (usage_label, prog, args_tail) for clean single-line usage display."""
    usage_lbl = argparse._("usage: ").strip()
    opts_word = argparse._("options")
    if getattr(parser, "_chorastra_sub", None) is not None and parser.prog == "chorastra":
        return usage_lbl, parser.prog, f"<command> [{opts_word}]"

    has_optional = False
    req_opts: list[str] = []
    pos_parts: list[str] = []
    for act in parser._actions:
        if act.help == argparse.SUPPRESS:
            continue
        if isinstance(act, argparse._SubParsersAction):
            names = [ca.dest for ca in act._choices_actions]
            pos_parts.append("{" + ",".join(names) + "} ...")
            continue
        if act.option_strings:
            if "-h" in act.option_strings or "--help" in act.option_strings:
                continue
            if getattr(act, "required", False):
                flag = act.option_strings[-1]
                if act.nargs == 0:
                    req_opts.append(flag)
                else:
                    req_opts.append(f"{flag} {_action_value_token(act)}")
            else:
                has_optional = True
        else:
            tok = _action_value_token(act)
            if act.nargs == "?":
                pos_parts.append(f"[{tok}]")
            elif act.nargs == "*":
                pos_parts.append(f"[{tok} ...]")
            elif act.nargs == "+":
                pos_parts.append(tok if (" " in tok or "|" in tok) else f"{tok} ...")
            else:
                pos_parts.append(tok)

    pieces: list[str] = []
    if has_optional:
        pieces.append(f"[{opts_word}]")
    pieces.extend(req_opts)
    pieces.extend(pos_parts)
    return usage_lbl, parser.prog, " ".join(pieces)


def _format_styled_usage(parser: argparse.ArgumentParser, th: term.Theme) -> list[str]:
    usage_lbl, prog, tail = _compact_usage_parts(parser)
    plain = f"{usage_lbl} {prog}" + (f" {tail}" if tail else "")
    if 2 + len(th.safe(plain)) <= th.width:
        line = f"  {th.style(usage_lbl, 'brass', bold=True)} {th.style(prog, 'cyan')}"
        if tail:
            line += f" {th.style(tail, 'cream')}"
        return [line]
    wrapped = th.wrap(plain, indent=2, subindent=4, color="cream")
    if wrapped:
        prefix_plain = f"  {usage_lbl} {prog}"
        if wrapped[0].startswith(prefix_plain):
            rest = wrapped[0][len(prefix_plain):]
            wrapped[0] = (
                f"  {th.style(usage_lbl, 'brass', bold=True)} "
                f"{th.style(prog, 'cyan')}{th.style(rest, 'cream')}"
            )
    return wrapped


def _planetarium_parse_error(parser: argparse.ArgumentParser, message: str) -> None:
    th = term.current(sys.stderr)
    for uline in _format_styled_usage(parser, th):
        print(uline, file=sys.stderr)
    print(f"  {th.icon('error')} {th.style('error:', 'error', bold=True)} {th.style(message, 'cream')}", file=sys.stderr)
    print(th.line(f"{th.icon('summary')} {th.style(f'{parser.prog} --help', 'muted')}"), file=sys.stderr)
    parser.exit(2)


def render_subcommand_help(
    parser: argparse.ArgumentParser,
    labels: dict[str, str] | None = None,
    *,
    theme: term.Theme | None = None,
) -> str:
    """Render Planetarium subcommand `--help` with aligned options, complete descriptions, and examples."""
    th = term.current() if theme is None else theme
    cat = labels if labels is not None else getattr(parser, "_chorastra_labels", None) or {}
    summary = (getattr(parser, "_chorastra_summary", None) or parser.description or "").strip()

    lines: list[str] = [th.header(parser.prog)]
    if summary:
        lines.extend(["", *th.wrap(summary, indent=2, color="muted")])
    lines.extend(["", *_format_styled_usage(parser, th)])

    sub_actions: list[argparse._SubParsersAction] = []
    pos_actions: list[argparse.Action] = []
    opt_actions: list[argparse.Action] = []
    for act in parser._actions:
        if act.help == argparse.SUPPRESS:
            continue
        if isinstance(act, argparse._SubParsersAction):
            sub_actions.append(act)
        elif act.option_strings:
            opt_actions.append(act)
        else:
            pos_actions.append(act)

    col_w = 22 if th.width >= 72 else 16
    desc_col = 2 + col_w + 2

    def append_row(left_plain: str, left_styled: str, desc_raw: str) -> None:
        desc_txt = argparse._(desc_raw) if desc_raw else ""
        if not desc_txt:
            lines.append(f"  {left_styled}")
            return
        lw = term.visible_len(left_plain)
        if lw <= col_w and th.width - desc_col >= 20:
            wrapped = th.wrap(desc_txt, indent=desc_col, subindent=desc_col, color="cream")
            pad = " " * (col_w - lw + 2)
            lines.append(f"  {left_styled}{pad}{wrapped[0][desc_col:]}")
            lines.extend(wrapped[1:])
        else:
            if 2 + lw <= th.width:
                lines.append(f"  {left_styled}")
            else:
                lines.extend(th.wrap(left_plain, indent=2, subindent=4, color="cyan"))
            sub_ind = desc_col if th.width - desc_col >= 24 else 6
            lines.extend(th.wrap(desc_txt, indent=sub_ind, subindent=sub_ind, color="cream"))

    for sub_act in sub_actions:
        lines.extend(["", th.section(f"{argparse._('subcommands')}:")])
        for ca in sub_act._choices_actions:
            nm = th.safe(ca.dest)
            append_row(nm, th.style(nm, "cyan"), ca.help or "")

    if pos_actions:
        lines.extend(["", th.section(f"{argparse._('positional arguments')}:")])
        for act in pos_actions:
            tok = th.safe(_action_value_token(act))
            append_row(tok, th.style(tok, "cyan"), act.help or "")

    if opt_actions:
        lines.extend(["", th.section(f"{argparse._('options')}:")])
        for act in opt_actions:
            flags = ", ".join(act.option_strings)
            if act.nargs == 0:
                plain_spec = th.safe(flags)
                styled_spec = th.style(plain_spec, "cyan")
            else:
                val = _action_value_token(act)
                if act.nargs == "?":
                    val = f"[{val}]"
                plain_spec = th.safe(f"{flags} {val}")
                styled_spec = f"{th.style(th.safe(flags), 'cyan')} {th.style(th.safe(val), 'muted')}"
            append_row(plain_spec, styled_spec, act.help or "")

    cmd_key = parser.prog.split(" ", 1)[1] if " " in parser.prog else ""
    ex_rows = SUBCOMMAND_EXAMPLES.get(cmd_key, ())
    if ex_rows and cat:
        ex_title = cat.get("cli_help_examples_section") or "Examples"
        lines.extend(["", th.section(ex_title)])
        for ex_cmd, desc_key in ex_rows:
            desc_str = cat.get(desc_key, "")
            lines.extend(th.wrap(ex_cmd, indent=2, subindent=4, color="brass"))
            if desc_str:
                lines.extend(th.wrap(desc_str, indent=4, subindent=4, color="muted"))

    return "\n".join(lines) + "\n"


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


class _PlanetariumSubParser(argparse.ArgumentParser):
    """Subcommand ArgumentParser with Planetarium help layout and styled parse errors."""

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self._chorastra_labels: dict[str, str] | None = None
        self._chorastra_summary: str = ""
        self._missing_prompt_message: str | None = None

    def add_subparsers(self, **kwargs):
        kwargs.setdefault("parser_class", _PlanetariumSubParser)
        return super().add_subparsers(**kwargs)

    def parse_known_args(self, args=None, namespace=None):
        parsed, extra = super().parse_known_args(args, namespace)
        if self._missing_prompt_message and getattr(parsed, "prompt", None) is None and getattr(parsed, "template", None) is None:
            self.error(self._missing_prompt_message)
        return parsed, extra

    def format_help(self) -> str:
        return render_subcommand_help(self, self._chorastra_labels, theme=term.current())

    def error(self, message: str) -> None:
        _planetarium_parse_error(self, message)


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

    def error(self, message: str) -> None:
        _planetarium_parse_error(self, message)


def _bind_subparser_metadata(parser: argparse.ArgumentParser, labels: dict[str, str]) -> None:
    for act in parser._actions:
        if isinstance(act, argparse._SubParsersAction):
            summaries = {ca.dest: (ca.help or "") for ca in act._choices_actions}
            for name, subp in act.choices.items():
                subp._chorastra_labels = labels
                subp._chorastra_summary = summaries.get(name, "")
                _bind_subparser_metadata(subp, labels)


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
    s = p.add_subparsers(dest="cmd", required=True, parser_class=_PlanetariumSubParser)
    p._chorastra_sub = s
    q = s.add_parser("ask", help=labels["cli_help_ask"])
    q._missing_prompt_message = labels["cli_ask_missing_prompt"]
    q.add_argument("prompt", nargs="?", metavar="PROMPT", help=labels["cli_help_ask_prompt"])
    q.add_argument("--template", metavar="NAME", help=labels["template_ask_help"])
    q.add_argument("--var", action="append", metavar="FIELD=VALUE", help=labels["template_var_help"])
    q.add_argument("-p", "--provider", action="append", metavar="PROVIDER",
                   help=labels["cli_help_ask_provider"])
    q.add_argument("--map", action="store_true", help=labels["cli_help_ask_map"])
    q.add_argument("--memory", nargs="?", const="chorastra", metavar="PROJECT",
                   help=labels["cli_help_ask_memory"])
    q.add_argument("--prefer", choices=["auto", "local", "commercial"], default="auto", help=labels["cli_help_ask_preference"])
    q.add_argument("-m", "--model", metavar="MODEL", help=labels["cli_help_ask_model"])
    q.add_argument("--auditor", metavar="PROVIDER", help=labels["cli_help_ask_auditor"])
    q.add_argument("--auditor-model", metavar="MODEL", help=labels["cli_help_ask_auditor_model"])
    q.add_argument("-f", "--file", action="append", metavar="PATH", help=labels["cli_help_ask_file"])
    q.add_argument("--tool", dest="herramienta", action="append", metavar="NAME",
                   help=labels["cli_help_ask_tool"])
    q.add_argument("--herramienta", dest="herramienta", action="append", help=argparse.SUPPRESS)
    q.add_argument("--image", dest="image", action="append", metavar="PATH",
                   help=labels["cli_help_ask_image"])
    q.add_argument("--imagen", dest="image", action="append", help=argparse.SUPPRESS)
    q.add_argument("--data", default="personal", metavar="LEVEL", help=labels["cli_help_ask_data"])
    q.add_argument("--timeout", type=float, metavar="SECONDS", help=labels["cli_help_ask_timeout"])
    q.add_argument("--json", action="store_true", help=labels["cli_help_common_json"])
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
    x.add_argument("find", nargs="?", metavar="TERMS", help=labels["cli_help_context_terms"])
    x.add_argument("--find", dest="find_opt", metavar="TERMS", help=labels["cli_help_context_terms"])
    x.add_argument("--question", metavar="TEXT", help=labels["cli_help_context_question"])
    x.add_argument("--repo", metavar="FOLDER", help=labels["cli_help_ask_repo"])
    x.add_argument("--budget", type=int, metavar="CHARS", help=labels["cli_help_ask_character_budget"])
    x.add_argument("--json", action="store_true", help=labels["cli_help_common_json"])
    x.set_defaults(fn=cmd_context)
    x = s.add_parser("show", help=labels["cli_help_show"])
    x.add_argument("task", metavar="TASK", help=labels["cli_help_common_task"])
    x.add_argument("--json", action="store_true", help=labels["cli_help_common_json"])
    x.set_defaults(fn=cmd_show)
    x = s.add_parser("sessions", help=labels["cli_help_session_list"])
    x.set_defaults(fn=cmd_sessions)
    x = s.add_parser("list", help=labels["cli_help_list"])
    x.add_argument("-n", type=int, default=15, metavar="COUNT", help=labels["cli_help_list_limit"])
    x.add_argument("--pending", dest="pending", action="store_true", help=labels["cli_help_session_pending"])
    x.add_argument("--pendientes", dest="pending", action="store_true", help=argparse.SUPPRESS)
    x.add_argument("--since", dest="since", metavar="YYYY-MM-DD", help=labels["cli_help_session_since"])
    x.add_argument("--desde", dest="since", help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_list)
    x = s.add_parser("cancel", help=labels["cli_help_cancel"])
    x.add_argument("task", metavar="TASK", help=labels["cli_help_common_task"])
    x.set_defaults(fn=cmd_cancel)
    x = s.add_parser("reconcile", help=labels["cli_help_reconcile"]); x.set_defaults(fn=cmd_reconcile)
    x = s.add_parser("quota", help=labels["cli_help_quota"])
    x.add_argument("action", nargs="?", choices=["show", "set"], default="show", help=labels["cli_help_quota_action"])
    x.add_argument("provider", nargs="?", metavar="PROVIDER", help=labels["cli_help_quota_provider"])
    x.add_argument("--remaining", type=float, metavar="PCT", help=labels["cli_help_quota_remaining"])
    x.add_argument("--window", metavar="WINDOW", help=labels["cli_help_quota_window"])
    x.add_argument("--resets", metavar="TIME", help=labels["cli_help_quota_resets"])
    x.add_argument("--source", default="observación manual del usuario", metavar="TEXT", help=labels["cli_help_quota_source"])
    x.add_argument("--refresh", action="store_true", help=labels["cli_help_model_refresh"])
    x.set_defaults(fn=cmd_quota)
    x = s.add_parser("models", help=labels["cli_help_model_list"])
    x.add_argument("--refresh", action="store_true", help=labels["cli_help_model_refresh"])
    x.add_argument("--list", action="store_true", help=labels["cli_help_model_families"])
    x.set_defaults(fn=cmd_models)
    x = s.add_parser("note", help=labels["cli_help_note"])
    x.add_argument("action", choices=["add", "close", "list", "show"], help=labels["cli_help_note_action"])
    x.add_argument("kind", nargs="?", metavar="KIND|ID", help=labels["cli_help_note_kind"])
    x.add_argument("text", nargs="?", metavar="TEXT", help=labels["cli_help_note_text"])
    x.add_argument("--ref", metavar="REF", help=labels["cli_help_note_ref"])
    x.add_argument("--project", default="chorastra", metavar="PROJECT", help=labels["cli_help_note_project"])
    x.set_defaults(fn=cmd_note)
    x = s.add_parser("dismiss", help=labels["cli_help_dismiss"])
    x.add_argument("task", metavar="TASK", help=labels["cli_help_common_task"])
    x.add_argument("--reason", required=True, metavar="TEXT", help=labels["cli_help_dismiss_reason"])
    x.set_defaults(fn=cmd_dismiss)
    x = s.add_parser("local", help=labels["cli_help_local"])
    x.add_argument("name", choices=["qwen-iq4"], help=labels["cli_help_local_name"])
    x.set_defaults(fn=cmd_local)
    x = s.add_parser("check", help=labels["cli_help_check"])
    x.set_defaults(fn=cmd_check)
    x = s.add_parser("settings", help=labels["cli_help_settings"])
    x.add_argument("key", nargs="?", metavar="SETTING", help=labels["cli_help_settings_key"])
    x.add_argument("value", nargs="?", metavar="VALUE", help=labels["cli_help_settings_value"])
    x.set_defaults(fn=cmd_settings)
    x = s.add_parser("memory", help=labels["cli_help_memory"])
    x.add_argument("action", choices=["brief", "pending", "accept", "reject"], help=labels["cli_help_memory_action"])
    x.add_argument("task", nargs="?", metavar="TASK|ID", help=labels["cli_help_memory_task"])
    x.add_argument("--project", default="chorastra", metavar="PROJECT", help=labels["cli_help_ask_project"])
    x.add_argument("--budget", type=int, default=3000, metavar="CHARS", help=labels["cli_help_memory_budget"])
    x.set_defaults(fn=cmd_memory)
    x = s.add_parser("reassign", help=labels["cli_help_reassign"])
    x.add_argument("task", metavar="TASK", help=labels["cli_help_common_task"])
    x.add_argument("--to", required=True, metavar="PROVIDER", help=labels["cli_help_reassign_to"])
    x.add_argument("--attempt", metavar="ATTEMPT", help=labels["cli_help_reassign_attempt"])
    x.add_argument("-m", "--model", metavar="MODEL", help=labels["cli_help_ask_model"])
    x.add_argument("--timeout", type=float, metavar="SECONDS", help=labels["cli_help_ask_timeout"])
    x.add_argument("--json", action="store_true", help=labels["cli_help_common_json"])
    x.add_argument("--use-reserve", action="store_true", help=labels["cli_help_ask_reserve"])
    x.add_argument("--allow-self", action="store_true", help=labels["cli_help_ask_self"])
    x.set_defaults(fn=cmd_reassign)
    x = s.add_parser("delegate", help=labels["cli_help_delegate"])
    x.add_argument("--repo", required=True, metavar="FOLDER", help=labels["cli_help_delegate_repo"])
    x.add_argument("--file", required=True, metavar="PATH", help=labels["cli_help_delegate_file"])
    x.add_argument("--function", required=True, metavar="NAME", help=labels["cli_help_delegate_function"])
    x.add_argument("--instruction", required=True, metavar="TEXT", help=labels["cli_help_delegate_instruction"])
    x.add_argument("--tests", required=True, metavar="COMMAND", help=labels["cli_help_delegate_tests"])
    x.add_argument("--test-hint", metavar="PATH", help=labels["cli_help_delegate_test_file"])
    x.add_argument("-p", "--provider", default="auto", metavar="PROVIDER", help=labels["cli_help_delegate_provider"])
    x.add_argument("-m", "--model", metavar="MODEL", help=labels["cli_help_ask_model"])
    x.add_argument("--base", metavar="REV", help=labels["cli_help_delegate_base"])
    x.add_argument("--max-attempts", type=int, default=2, metavar="COUNT", help=labels["cli_help_delegate_max_attempts"])
    x.add_argument("--data", default="personal", metavar="LEVEL", help=labels["cli_help_ask_data"])
    x.add_argument("--use-reserve", action="store_true", help=labels["cli_help_ask_reserve"])
    x.add_argument("--allow-self", action="store_true", help=labels["cli_help_ask_self"])
    x.add_argument("--effort", help=labels["cli_help_delegate_effort"])
    x.set_defaults(fn=cmd_delegate)
    x = s.add_parser("account", help=labels["cli_help_account"])
    x.add_argument("action", nargs="?", choices=["show", "set"], default="show", help=labels["cli_help_account_action"])
    x.add_argument("provider", nargs="?", metavar="PROVIDER", help=labels["cli_help_account_provider"])
    x.add_argument("label", nargs="?", metavar="LABEL", help=labels["cli_help_account_label"])
    x.set_defaults(fn=cmd_account)
    x = s.add_parser("follow", help=labels["cli_help_follow"])
    x.add_argument("task", metavar="TASK", help=labels["cli_help_common_task"])
    x.add_argument("--op", required=True, choices=["compare", "critique", "synthesize"], help=labels["cli_help_follow_op"])
    x.add_argument("--by", metavar="PROVIDER", help=labels["cli_help_follow_by"])
    x.add_argument("-m", "--model", metavar="MODEL", help=labels["cli_help_ask_model"])
    x.add_argument("--effort", help=labels["cli_help_ask_effort"])
    x.add_argument("--no-context", action="store_true", help=labels["cli_help_follow_no_context"])
    x.add_argument("--timeout", type=float, metavar="SECONDS", help=labels["cli_help_ask_timeout"])
    x.add_argument("--json", action="store_true", help=labels["cli_help_common_json"])
    x.add_argument("--use-reserve", action="store_true", help=labels["cli_help_ask_reserve"])
    x.add_argument("--allow-self", action="store_true", help=labels["cli_help_ask_self"])
    x.set_defaults(fn=cmd_follow)
    x = s.add_parser("map", help=labels["cli_help_map"])
    x.add_argument("--repo", metavar="FOLDER", help=labels["cli_help_ask_repo"])
    x.add_argument("--write", metavar="FILE", help=labels["cli_help_map_write"])
    x.set_defaults(fn=cmd_map)
    x = s.add_parser("usage", help=labels["cli_help_usage"])
    x.add_argument("--days", dest="days", type=float, metavar="DAYS", help=labels["cli_help_common_days"])
    x.add_argument("--dias", dest="days", type=float, help=argparse.SUPPRESS)
    x.add_argument("--json", action="store_true", help=labels["cli_help_common_json"])
    x.add_argument("--by", dest="by", type=usage_by_type, metavar="{mode,model}", help=labels["cli_help_usage_view"])
    x.add_argument("--por", dest="by", type=usage_by_type, help=argparse.SUPPRESS)
    x.set_defaults(fn=_cmd_consumo_lazy)
    x = s.add_parser("report", help=labels["cli_help_report"])
    x.add_argument("--days", dest="days", type=float, default=7, metavar="DAYS", help=labels["cli_help_common_days"])
    x.add_argument("--dias", dest="days", type=float, help=argparse.SUPPRESS)
    x.add_argument("--json", action="store_true", help=labels["cli_help_common_json"])
    x.add_argument("--since", dest="since", metavar="YYYY-MM-DD", help=labels["cli_help_report_since"])
    x.add_argument("--desde", dest="since", help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_report)
    x = s.add_parser("verdict", help=labels["cli_help_verdict"])
    x.add_argument("task", metavar="TASK", help=labels["cli_help_common_task"])
    x.add_argument("value", type=verdict_val_type, metavar="{accepted,rejected}", help=labels["cli_help_verdict_value"])
    x.add_argument("--note", metavar="TEXT", help=labels["cli_help_verdict_note"])
    x.add_argument("--attempt", dest="attempt", metavar="ATTEMPT", help=labels["cli_help_verdict_attempt"])
    x.add_argument("--intento", dest="attempt", help=argparse.SUPPRESS)
    x.add_argument("--by", dest="by", type=verdict_by_type, default="humano", metavar="{human,claude}",
                   help=labels["cli_help_verdict_reviewer"])
    x.add_argument("--por", dest="by", type=verdict_by_type, help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_verdict)
    x = s.add_parser("console", help=labels["cli_help_console"])
    x.add_argument("--project", metavar="PROJECT", help=labels["cli_help_console_project"])
    x.add_argument("--session", metavar="SESSION", help=labels["cli_help_console_session"])
    x.add_argument("--mode", choices=["chat", "council", "audit", "plan", "agent"],
                   help=labels["cli_help_console_mode"])
    x.add_argument("-p", "--provider", action="append", metavar="PROVIDER", help=labels["cli_help_console_provider"])
    x.add_argument("--folder", metavar="FOLDER", help=labels["cli_help_console_folder"])
    x.set_defaults(fn=_cmd_console_lazy)
    x = s.add_parser("ui", help=labels["cli_help_web_ui"])
    x.add_argument("--port", type=int, default=18800, metavar="PORT", help=labels["cli_help_common_port"])
    x.add_argument("--open", action="store_true", help=labels["cli_help_ui_open"])
    x.set_defaults(fn=cmd_ui)
    x = s.add_parser("app", help=labels["cli_help_desktop_app"])
    x.add_argument("--port", type=int, default=18800, metavar="PORT", help=labels["cli_help_common_port"])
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
    agent.register(s, labels)
    from . import duel
    duel.register(s, labels)
    from . import backup, today
    today.register(s, labels)
    backup.register(s, labels)
    from . import task_commit
    task_commit.register(s, labels)
    from . import orchestrator
    orchestrator.register(s, labels)
    from . import projects_cli          # project, chat, search
    projects_cli.register(s, labels)
    from . import brief_cli
    brief_cli.register(s, labels)
    from . import recall_eval
    recall_eval.register(s, labels)
    from . import assistant; assistant.register(s, labels)
    from . import setup_cli; setup_cli.register(s, labels)
    from . import statusline; statusline.register(s, labels)
    from . import tools_cli; tools_cli.register(s, labels)     # tools (table and audit) and gh
    x = s.add_parser("handoff", help=labels["cli_help_handoff"])
    x.add_argument("--write", action="store_true", help=labels["cli_help_handoff_write"])
    x.set_defaults(fn=cmd_handoff)
    _bind_subparser_metadata(p, labels)
    return p
