"""Which paid clients can be used right now: installed, signed in, and with a plan. 0 tokens.

The official clients answer this by themselves, so nobody has to edit the project lists when a plan ends or comes
back: a provider without access is skipped while that lasts and used again as soon as its client reports it. A check
that gives no clear answer never blocks a provider.
"""
from __future__ import annotations

import threading
import time
from concurrent.futures import ThreadPoolExecutor

SIGNED_OUT, NO_PLAN = "signed_out", "no_plan"
TTL_S = 60              # the clients answer in 0.1-0.3 s
NO_PLAN_S = 3600        # a plan refusal is trusted this long; trying again costs no tokens

_lock = threading.Lock()
_states: dict[str, tuple[str, float]] = {}      # client -> (state, checked at)
_without_windows: dict[str, float] = {}         # signed-in clients whose account reported no plan limits


def _probe(name: str) -> str:
    from . import provider_setup
    return provider_setup._client_status(name, provider_setup.CLIENTS[name][0])


def remember(name: str, state: str) -> None:
    with _lock:
        _states[name] = (state, time.time())


def note_plan(name: str, has_plan: bool) -> None:
    """Record whether the quota reading of a signed-in account showed a plan."""
    with _lock:
        if has_plan:
            _without_windows.pop(name, None)
        else:
            _without_windows[name] = time.time()


def check(names, max_age: float = TTL_S) -> None:
    """Ask, in parallel, the clients whose last answer is older than `max_age`."""
    from .provider_setup import CLIENTS
    now = time.time()
    stale = [n for n in dict.fromkeys(names) if n in CLIENTS and now - _states.get(n, ("", 0))[1] >= max_age]
    if not stale:
        return
    with ThreadPoolExecutor(max_workers=len(stale)) as pool:
        for name, state in zip(stale, pool.map(_probe, stale)):
            remember(name, state)


def _plan_refused(store, name: str) -> bool:
    """Whether the last conclusive attempt was refused for lack of a plan, not long ago."""
    row = store.query("SELECT status, ended_at FROM attempts WHERE provider=? AND simulated=0 AND "
                      "(status='succeeded' OR error_class='no_plan') ORDER BY ended_at DESC LIMIT 1", (name,))
    return bool(row) and row[0]["status"] != "succeeded" and time.time() - (row[0]["ended_at"] or 0) < NO_PLAN_S


def known_state(name: str) -> str:
    """Last answer of the client itself, or an empty string."""
    return _states.get(name, ("", 0))[0]


def reported(client: str) -> str | None:
    """Why a client cannot be used, as far as its own answers since this program started tell."""
    state = known_state(client)
    if state in (SIGNED_OUT, NO_PLAN):
        return state
    return NO_PLAN if time.time() - _without_windows.get(client, 0) < NO_PLAN_S else None


def known(store, adapter) -> str | None:
    """`signed_out`, `no_plan` or None (usable, or not known yet), from what is already recorded."""
    if not adapter.commercial or adapter.simulated:
        return None
    return reported(adapter.account_key) or (NO_PLAN if _plan_refused(store, adapter.name) else None)


def blocked(store, adapter) -> str | None:
    """Like `known`, asking the client first when the last answer is old."""
    if adapter.commercial and not adapter.simulated and adapter.available():
        # A refusal is asked again almost at once, so signing in takes effect on the next message.
        check([adapter.account_key], 5 if known_state(adapter.account_key) in (SIGNED_OUT, NO_PLAN) else TTL_S)
    return known(store, adapter)
