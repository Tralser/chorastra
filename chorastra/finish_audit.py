"""The audit of a question that the Rust program already sent, for when it cannot audit the answer by itself.

Only that program runs this module. Everything else about the audit was recorded with the question.
"""
from __future__ import annotations

import argparse
import json
import sys

from . import adapters as ad, term
from .cli_ask import _audit_after_ask
from .cli_common import ctx, resolve_adapters


def main(argv=None) -> int:
    p = argparse.ArgumentParser()
    p.add_argument("task")
    p.add_argument("--timeout", type=float)
    for flag in ("--json", "--use-reserve", "--plain"):
        p.add_argument(flag, action="store_true")
    a = p.parse_args(argv)
    term.set_plain(a.plain)
    home, store, cfg = ctx()
    task, attempts = store.task(a.task)
    meta = json.loads(task["meta"])
    (auditor,) = resolve_adapters([meta["audit"]["provider"]], ad.registry(cfg), cfg)
    for name in ("data", "effort", "project", "session"):
        setattr(a, name, meta[name])
    a.allow_self = False
    return _audit_after_ask(a, store, cfg, home, task, attempts, auditor, meta["audit"]["model"], meta["images"])


if __name__ == "__main__":
    sys.exit(main())
