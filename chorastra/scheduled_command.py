"""The command that sends one scheduled message, or why it cannot go out, as JSON. The Rust server asks for it."""
from __future__ import annotations

import json
import sys

from . import later
from .cli_common import ctx
from .policy import PolicyError


def answer(number: int) -> dict:
    home, store, cfg = ctx()
    row = store.query("SELECT kind, body FROM scheduled WHERE id=?", (number,))[0]
    try:
        argv = later.argv_of(row["kind"], json.loads(row["body"]), home, cfg)
        return {"argv": argv[argv.index("chorastra") + 1:]}      # what follows the name of the program
    except (PolicyError, ValueError) as reason:
        return {"error": str(reason)}


if __name__ == "__main__":
    print(json.dumps(answer(int(sys.argv[1]))))
