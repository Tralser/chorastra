"""Replaceable app server. Receives its configuration via stdin."""
from __future__ import annotations

import json
import os
import sys
import threading
from pathlib import Path

from . import access, adapters as ad, today, ui_routes
from .policy import load_config
from .ui import make_server, start_quota_reader


def _get_live(h, _st, _qs, _root):
    """What is known only in the memory of this process."""
    registry = ad.registry(load_config(h.server.home))
    readings = getattr(h.server, "cuotas", None)
    return h._send(200, {
        "cuotas_auto": readings.estado() if readings else None,
        "local_ready": h.server.local_readiness.get(registry.values()),
        "access": {x.account_key: access.reported(x.account_key) for x in registry.values() if x.commercial},
    })


def _get_changed(h, st, qs, _root):
    """Whether a finished agent left changes to review."""
    task, _ = st.task(qs.get("task", [""])[0])
    info = json.loads(task["meta"] or "{}").get("workcopy") if task else None
    return h._send(200, {"changed": isinstance(info, dict) and today.has_changes(task["id"], task["updated_at"], info)})


def _get_retry_quotas(h, _st, _qs, _root):
    """Drop failed automatic quota readings after a language change so their messages refresh."""
    if getattr(h.server, "cuotas", None):
        h.server.cuotas.reintentar_fallos()
    return h._send(200, {"ok": True})


def _get_children(h, _st, _qs, _root):
    """Whether the worker currently has any launched child commands still running."""
    h._reap()
    return h._send(200, {"busy": bool(h.server.children)})


# Questions of the Rust server in front of this one; the window never asks them.
OWNER_ROUTES = {
    "/api/live": _get_live,
    "/api/changed": _get_changed,
    "/api/retry-quotas": _get_retry_quotas,
    "/api/children": _get_children,
}


def keep_owner_pipe() -> int:
    """Move the pipe of the owner away from the standard input. On Windows, a program that inherits a pipe somebody
    is reading stops until that reading ends, and Git inherits it."""
    pipe, nothing = os.dup(0), os.open(os.devnull, os.O_RDONLY)
    os.dup2(nothing, 0)
    os.close(nothing)
    return pipe


def leave_with_owner(server, pipe: int):
    """Stop when the program that started this one closes the pipe, however it ended."""
    try:
        while os.read(pipe, 64):
            pass
    except OSError:
        pass
    server.shutdown()


def main():
    setup = json.loads(sys.stdin.readline())
    attached = bool(setup.get("attached"))
    pipe = keep_owner_pipe() if attached else None          # before any other program starts
    server, _ = make_server(0, Path(setup["home"]), token=setup["token"])
    server.supervised = True
    server.program = setup.get("program")           # the one in front of this one, which starts commands faster
    reader = start_quota_reader(server, keeps_house=not attached)
    if attached:
        ui_routes.GET_ROUTES.update(OWNER_ROUTES)
        threading.Thread(target=leave_with_owner, args=(server, pipe), daemon=True).start()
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
