"""Minimal command-line interface entry point and re-export facade."""
from __future__ import annotations

import sys

from . import term
from .cli_admin import (
    _ACCOUNT_SOURCE_KEYS,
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
    render_quota,
)
from .cli_ask import (
    _ask_run,
    _audit_after_ask,
    _parse_progress_step,
    _peek_stream_tokens,
    _run_review,
    _run_with_progress,
    ask_images,
    cmd_ask,
    cmd_follow,
    turn_usage_from_cumulative,
)
from .cli_common import (
    AGY_MARGIN,
    CONTEXT_RULE,
    ROOT,
    _choose_symbols,
    _date_ts,
    _missing_local_hint,
    cfg_reserve,
    choice_map,
    context_budget,
    ctx,
    find_terms,
    inside_clients,
    pick_model,
    pre_send_checks,
    refresh_agy_safe,
    reserve_guard,
    resolve_adapters,
    start_local,
    wait_free_limit,
)
from .cli_help import (
    ESSENTIAL_COMMANDS,
    HELP_GROUPS,
    SPANISH_COMMAND_ALIASES,
    _PlanetariumParser,
    build_parser,
    render_help,
)
from .cli_tasks import (
    _attempt_error_hint,
    _format_usage_line,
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
    render_list,
    render_sessions,
    render_task,
    show,
)
from .messages import catalog as msg_catalog, installation_language, text as msg_text
from .policy import PolicyError


def main(argv=None):
    lang = installation_language()
    from .cli_help import install_argparse_translator
    install_argparse_translator(lang)
    labels = msg_catalog(lang)
    p = build_parser(labels)
    raw_args = list(sys.argv[1:] if argv is None else argv)
    # Allow --plain anywhere on the command line (except inside `chorastra gh` passthrough args).
    first_pos = next((tok for tok in raw_args if not tok.startswith("-")), None)
    want_plain = False
    if "--plain" in raw_args and first_pos != "gh":
        sep_idx = raw_args.index("--") if "--" in raw_args else len(raw_args)
        if "--plain" in raw_args[:sep_idx]:
            want_plain = True
            raw_args = ["--plain"] + [t for i, t in enumerate(raw_args) if not (i < sep_idx and t == "--plain")]
    prev_plain = term.set_plain(want_plain)
    try:
        non_plain = [t for t in raw_args if t != "--plain"]
        if not non_plain:
            if not want_plain and sys.stdin.isatty() and sys.stdout.isatty():
                from .console import cmd_console
                return cmd_console(p.parse_args(["console"]))
            print(p.format_help(show_all=False), end="")
            return 0
        if non_plain in (["--help", "all"], ["-h", "all"], ["all", "--help"], ["all", "-h"]):
            print(p.format_help(show_all=True), end="")
            raise SystemExit(0)
        a = p.parse_args(raw_args)
        term.set_plain(bool(getattr(a, "plain", False)))
        return a.fn(a) or 0
    except PolicyError as e:
        err_th = term.current(sys.stderr)
        for line in err_th.wrap_item(err_th.icon("error"), msg_text("cli_rejected_word"), str(e), name_width=9, name_color="error", detail_color="cream"):
            print(line, file=sys.stderr)
        return 2
    finally:
        term.set_plain(prev_plain)
