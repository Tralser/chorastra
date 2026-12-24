"""The rest of the orchestrator chain for a plan that the Rust program requested, for when it cannot use the next one by itself.

Only that program runs this module. Everything else about the plan was recorded with its task.
"""
from __future__ import annotations

import argparse
import json
import sys

from . import adapters as ad, messages, term
from .cli_common import ctx, resolve_adapters
from .orchestrator import show_plan, walk_chain
from .policy import PolicyError


def main(argv=None) -> int:
    p = argparse.ArgumentParser()
    p.add_argument("task")
    p.add_argument("--timeout", type=float)
    for flag in ("--use-reserve", "--plain"):
        p.add_argument(flag, action="store_true")
    a = p.parse_args(argv)
    term.set_plain(a.plain)
    home, store, cfg = ctx()
    task, attempts = store.task(a.task)
    roles = json.loads(task["meta"])["orquestacion"]
    skipped = {name for name, _ in roles["saltados"]}
    usable = [name for name in roles["cadena"] if name not in skipped]
    chain = resolve_adapters(usable[len(roles["relevos"]):], ad.registry(cfg), cfg)      # one relay per orchestrator tried
    try:
        plan = walk_chain(store, cfg, home, a.task, attempts[-1]["id"], chain, a.timeout, a.use_reserve,
                          lambda text: print(text, file=sys.stderr))
    except PolicyError as error:
        th = term.current(sys.stderr)
        print("\n".join(th.wrap_item(th.icon("error"), messages.text("cli_rejected_word", cfg), str(error), name_width=9,
                                     name_color="error", detail_color="cream")), file=sys.stderr)
        return 2
    return show_plan(store, cfg, a.task, plan)


if __name__ == "__main__":
    sys.exit(main())
