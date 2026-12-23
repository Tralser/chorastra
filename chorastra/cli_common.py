"""Shared helpers, adapter resolution, pre-send guards, and context term selection for the CLI."""
from __future__ import annotations

import argparse
import subprocess
import sys
import time
from pathlib import Path

from .policy import database_path
from . import adapters as ad
from .messages import text as msg_text
from .policy import PolicyError, load_config, state_home

ROOT = Path(__file__).resolve().parent.parent
CONTEXT_RULE = ("\n\nUse only the attached context. Do not call tools or open files. "
                "If you need more information, request the exact file and line numbers.")


def ctx():
    from .store import Store
    home = state_home()
    return home, Store(database_path(home)), load_config(home)


def cfg_reserve():
    return load_config(state_home()).get("quota_reserve_pct", 5)


def pick_model(cfg, adapter, kind, user_model, effort):
    """(model sent, source). User -m > task-kind rule > client default."""
    rule = (cfg.get("model_defaults") or {}).get(adapter.name) or {}
    wanted, src = (user_model, "pedido") if user_model else ((rule.get(kind) or rule.get("*")), "regla")
    try:
        m = adapter.resolve_model(wanted, effort)
    except ValueError as e:
        raise PolicyError(str(e))
    return m, (src if wanted else ("predeterminado" if m else "cliente"))


def _missing_local_hint(name: str, reg: dict, cfg) -> str:
    """Explain how to configure an unconfigured local provider (`ollama`, `lmstudio`, `llamacpp`)."""
    from . import local_models
    if name == "ollama":
        existing = [k for k, v in reg.items() if isinstance(v, ad.HttpLocal) and v.style == "ollama"]
        if existing:
            return msg_text("cli_err_ollama_existing_hint", cfg, names=", ".join(existing), first=existing[0])
        try:
            detected = local_models.discover_ollama(timeout=1.0)
        except PolicyError:
            detected = []
        if detected:
            return msg_text("cli_err_ollama_detected_hint", cfg, models=", ".join(detected[:3]), first=detected[0])
        return msg_text("cli_err_ollama_unconfigured", cfg)
    urls = {"lmstudio": local_models.LMSTUDIO_URL, "llamacpp": local_models.LLAMACPP_URL}
    if name in urls:
        try:
            detected = local_models.discover_openai(urls[name], timeout=1.0)
        except PolicyError:
            detected = []
        if detected:
            return msg_text(
                "cli_err_local_engine_detected_hint",
                cfg,
                engine=name,
                label=local_models.ENGINE_LABELS[name],
                models=", ".join(detected[:3]),
                first=detected[0],
            )
        return msg_text("cli_err_local_engine_unconfigured", cfg, engine=name)
    return msg_text("cli_err_unknown_provider", cfg, name=name)


def resolve_adapters(names, reg, cfg=None):
    out = []
    for n in names:
        if n.startswith("fake"):   # fake[:behavior] -- tests only, marked as simulated
            _, _, beh = n.partition(":")
            out.append(ad.Fake(n, beh or "ok"))
        elif n in reg:
            out.append(reg[n])
        elif n in ("ollama", "lmstudio", "llamacpp"):
            raise PolicyError(_missing_local_hint(n, reg, cfg))
        else:
            raise PolicyError(msg_text("cli_err_unknown_provider", cfg, name=n))
    return out


AGY_MARGIN = ad.AGY_MARGIN


def context_budget(cfg: dict, adapters, prompt: str, around: int = 0) -> int:
    """agy receives the prompt as a CLI argument (Windows limit); with --find auto, context could exceed that
    limit and get rejected. When agy is among the destinations, cap the budget so it fits together with
    the prompt and the `around` characters of memory and history."""
    budget = cfg["context_char_budget"]
    if any(isinstance(x, ad.Antigravity) for x in adapters):
        budget = max(2000, min(budget, ad.AGY_ARG_LIMIT - len(prompt) - around - AGY_MARGIN))
    return budget


def start_local(adapters, cfg):
    from .localserve import configured_launcher, ensure_up
    strata = [x.name for x in adapters if configured_launcher(cfg, x.name)]
    if len(strata) > 1:
        raise PolicyError(msg_text("cli_err_strata_conflict", cfg,
                                   providers=msg_text("list_and", cfg).join(strata)))
    served = []
    try:
        for x in adapters:
            s = ensure_up(x, cfg)
            if s:
                served.append(s)
    except Exception:
        for s in served:
            s.close()
        raise
    return served


def _choose_symbols(question: str, repo: Path, *, quiet: bool = False) -> list[str]:
    """Select symbols from the question (no model) and, unless quiet, print their scores to stderr."""
    from .context import pick_symbols, symbol_terms
    hits = symbol_terms(question, repo)
    chosen = pick_symbols(hits)
    if chosen and not quiet:
        scores = dict(hits)
        scored = ", ".join(f"{name}={scores[name]}" for name in chosen)
        print(msg_text("cli_symbols_chosen", scored=scored), file=sys.stderr)
    return chosen


def find_terms(spec, question, repo, *, quiet=False):
    """'auto' derives terms from the question (deterministic); otherwise a comma-separated list."""
    if spec.strip().lower() == "auto":
        from .context import QUOTED, CODEISH, derive_terms
        strong = QUOTED.findall(question) + CODEISH.findall(question)
        terms = [] if strong else _choose_symbols(question, repo, quiet=quiet)
        if not terms:
            terms = derive_terms(question, repo)
            if not quiet:
                print(msg_text("cli_terms_derived", terms=", ".join(terms) or msg_text("cli_none_paren")), file=sys.stderr)
        if not terms:
            raise PolicyError(msg_text("cli_err_no_terms_found"))
        return terms
    return [t.strip() for t in spec.split(",") if t.strip()]


def reserve_guard(store, cfg, adapter, use_reserve):
    """Deterministic: if the latest valid observation (for the current account) puts the provider at or below
    reserve, do not spend without an explicit flag (--use-reserve). Without a valid observation, neither block nor assume quota."""
    if not adapter.commercial or use_reserve:
        return
    from .router import reserve_state
    rem, win = reserve_state(store, cfg, adapter)
    if rem is not None and rem <= cfg.get("quota_reserve_pct", 5):
        raise PolicyError(msg_text("cli_err_reserve_guard", cfg, provider=adapter.name, remaining=f"{rem:g}",
                                   window=win or msg_text("cli_quota_word", cfg)))


CLAUDE_TTL_S = 60               # the app, the console and the status line often left a newer reading


def refresh_official(store, cfg, names=("claude", "codex"), ttl_s=0) -> None:
    """Read the quota that installed clients report without tokens. A failure warns and keeps the last reading.
    With `ttl_s`, a provider read more recently than that is left alone."""
    from . import router
    readers = {"claude": (ad.Claude, router.refresh_claude), "codex": (ad.Codex, router.refresh_codex)}
    for name in names:
        client, read = readers[name]
        if not client().available() or (ttl_s and store.query(
                "SELECT 1 FROM quota_obs WHERE provider=? AND unit='%' AND source NOT LIKE '%manual%' "
                "AND observed_at>? LIMIT 1", (name, time.time() - ttl_s))):
            continue
        try:
            read(store)
        except (router.ObservationError, OSError, subprocess.SubprocessError, ValueError) as e:
            print(msg_text("cli_warn_official_quota", cfg, provider=name.capitalize(), error=e), file=sys.stderr)


def refresh_agy_safe(store, ttl_s=0, required=False):
    """Observe `agy usage` (~3 s, no tokens). With ttl_s, reuse an observation newer than that and newer than
    the last account change. With required, failure blocks (fail-closed)."""
    from .router import ObservationError, refresh_agy
    if ttl_s:
        acc = store.account("agy")
        floor = max(time.time() - ttl_s, acc["observed_at"] if acc else 0)
        if store.query("SELECT 1 FROM quota_obs WHERE provider='agy' AND source='agy usage' AND observed_at>?",
                       (floor,)):
            return acc
    try:
        return refresh_agy(store)
    except (OSError, subprocess.SubprocessError, ObservationError) as e:
        if required:
            raise PolicyError(msg_text("cli_err_agy_check_failed", error=e))
        print(msg_text("cli_warn_agy_usage", kind=e.__class__.__name__), file=sys.stderr)


_INSIDE = None


def inside_clients():
    global _INSIDE
    if _INSIDE is None:
        from .guard import running_inside
        _INSIDE = running_inside()
    return _INSIDE


def wait_free_limit(store, adapter, now=None):
    """A free tier limit reports how long to wait; retrying earlier can extend it (observed: 66 -> 69 min)."""
    import re as _re
    last = store.query("SELECT error, ended_at FROM attempts WHERE provider=? AND status='rate_limited' "
                       "ORDER BY ended_at DESC LIMIT 1", (adapter.name,))
    if not last or not last[0]["ended_at"]:
        return
    m = _re.search(r"reintentar en (\d+) min", last[0]["error"] or "")
    if m:
        until = last[0]["ended_at"] + int(m.group(1)) * 60
        left = until - (now or time.time())
        if left > 0:
            raise PolicyError(msg_text("cli_err_free_limit", provider=adapter.name, mins=round(left / 60)))


def pre_send_checks(store, cfg, adapter, use_reserve, refreshed=False, allow_self=False, planned=1, est_tokens=0):
    """Before spending commercial quota: confirmed account and above reserve. For agy, observe quota and
    account fingerprint on the spot (agy usage, no tokens) so a manual account switch never goes unnoticed."""
    if getattr(adapter, "cloud_free", False):
        wait_free_limit(store, adapter)
    if not adapter.commercial or adapter.simulated:
        return
    from .provider_setup import CLIENTS
    if not adapter.available():
        key = adapter.account_key if adapter.account_key in CLIENTS else adapter.name
        install_url = CLIENTS.get(key, (None, None, "https://ollama.com"))[2]
        raise PolicyError(msg_text("cli_err_client_missing", cfg, provider=adapter.name, url=install_url))
    from .guard import check_self_call, check_spend
    check_self_call(adapter, allow_self, inside_clients())
    from . import access
    if access.blocked(store, adapter) == access.SIGNED_OUT:        # a plan can come back at any time, so that one is tried
        from .models import display_name
        raise PolicyError(msg_text("cli_hint_auth", cfg, provider=display_name(adapter.name),
                                   cmd=CLIENTS[adapter.account_key][1]))
    commercial = tuple(n for n, x in ad.registry(cfg).items() if x.commercial)
    check_spend(store, cfg, adapter, planned=planned, est_tokens=est_tokens, commercial=commercial)
    if adapter.name in ("claude", "codex") and not refreshed:           # real quota before spending (no tokens)
        refresh_official(store, cfg, (adapter.name,), ttl_s=CLAUDE_TTL_S if adapter.name == "claude" else 0)
    if adapter.account_key == "agy" and cfg.get("account_check", True) and not refreshed:
        refresh_agy_safe(store, cfg.get("account_check_ttl_s", 60), required=True)
    from .router import account_guard
    account_guard(store, adapter, cfg)
    reserve_guard(store, cfg, adapter, use_reserve)


def _date_ts(text):
    import datetime as dt
    try:
        return dt.datetime.strptime(text, "%Y-%m-%d").timestamp()
    except ValueError:
        raise PolicyError(msg_text("cli_err_invalid_date"))


def choice_map(mapping: dict[str, str], valid_display: str):
    """Return an argparse type callable that normalizes English and hidden Spanish values."""
    def _parse(value: str) -> str:
        key = value.strip()
        if key in mapping:
            return mapping[key]
        raise argparse.ArgumentTypeError(f"invalid choice: {value!r} (choose from {valid_display})")
    return _parse
