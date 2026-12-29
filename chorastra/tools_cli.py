"""`chorastra gh` (GitHub via `gh`, zero model tokens)."""
from __future__ import annotations

import subprocess
import sys

from . import tools as hr, messages, term


def cmd_gh(a) -> int:
    argv = hr.gh_argv(list(a.args), si=a.si)      # read-only is free; irreversible actions require --si; everything else is never allowed
    if hr.es_irreversible(list(a.args)):
        err_th = term.current(sys.stderr)
        for line in err_th.wrap_item(err_th.icon("warn"), "", messages.text("cli_gh_approved", cmd=" ".join(argv)), name_width=0, detail_color="warn"):
            print(line, file=sys.stderr)
    r = subprocess.run(argv, capture_output=True, text=True, encoding="utf-8", errors="replace",
                       stdin=subprocess.DEVNULL, timeout=a.timeout)
    sys.stdout.write(r.stdout)
    sys.stderr.write(r.stderr)
    return r.returncode


def register(sub, labels: dict[str, str] | None = None) -> None:
    import argparse
    if labels is None:
        labels = messages.catalog(messages.installation_language())
    x = sub.add_parser("gh", help=labels["cli_help_gh"])
    x.add_argument("--yes", dest="si", action="store_true", help=labels["cli_help_gh_yes"])
    x.add_argument("--si", dest="si", action="store_true", help=argparse.SUPPRESS)
    x.add_argument("--timeout", type=float, default=60, metavar="SECONDS", help=labels["cli_help_gh_timeout"])
    x.add_argument("args", nargs="+", metavar="ARGS", help=labels["cli_help_gh_args"])
    x.set_defaults(fn=cmd_gh)
