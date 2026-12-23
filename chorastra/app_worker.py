"""Replaceable app server. Receives its configuration via stdin."""
from __future__ import annotations

import json
import sys
from pathlib import Path

from .ui import make_server, start_quota_reader


def main():
    setup = json.loads(sys.stdin.readline())
    server, _ = make_server(0, Path(setup["home"]), token=setup["token"])
    server.supervised = True
    reader = start_quota_reader(server)
    print(json.dumps({"port": server.server_address[1]}), flush=True)
    try:
        server.serve_forever()
    finally:
        if reader:
            reader.parar.set()
        server.later.stop.set()
        server.keeper.stop.set()
        server.server_close()


if __name__ == "__main__":
    main()
