"""Deterministic, explained routing. Zero model calls: only rules, observed quota, and account state.

Accounts: there is no user system or credential handling. The user declares a label per provider
(`chorastra account set agy mine`). In Antigravity, the fingerprint is the weekly quota reset date
published by `agy usage` (specific to each account, non-secret). If it changes before expiring, a
possible account switch is assumed and dispatch is blocked until the user confirms. Codex does not
expose an equivalent official mechanism without reading credentials: its account stays as declared.
"""
from __future__ import annotations

import re
import json
import subprocess
import time
from datetime import datetime

from . import access, messages
from .pace import pace
from .policy import PolicyError, admit, in_auto

AGY_LINE = re.compile(r"^(.+?)\t(.+?)\t(\d+)%(?:\t(\S+))?$")
RESERVE_MAX_AGE_S = 7 * 86400
CLAUDE_AUTO_MAX_AGE_S = 15 * 60
SPARE_PCT = 25                    # a plan that would lose this much of its week goes first


def parse_agy_usage(text: str) -> list[dict]:
    rows = []
    for line in text.splitlines():
        m = AGY_LINE.match(line.strip())
        if m:
            rows.append({"family": m.group(1), "window": m.group(2), "remaining": float(m.group(3)),
                         "resets": m.group(4), "raw": line.strip()})
    return rows


def _ts(iso):
    try:
        return datetime.fromisoformat(iso.replace("Z", "+00:00")).timestamp()
    except (AttributeError, ValueError):
        return None


def agy_fingerprint(rows: list[dict]) -> str | None:
    weekly = sorted(f"{r['family']}={r['resets']}" for r in rows if "Weekly" in r["window"] and r["resets"])
    return "|".join(weekly) or None


def _families(fp: str | None) -> dict:
    return dict(x.split("=", 1) for x in (fp or "").split("|") if "=" in x)


def is_renewal(old_fp: str | None, new_fp: str, now: float) -> bool:
    """Natural renewal: same families and every family whose date changed had already expired.
    Families renew on different dates, so comparison is done family by family."""
    old, new = _families(old_fp), _families(new_fp)
    if set(old) != set(new):
        return False
    changed = [f for f in new if new[f] != old[f]]
    return all((_ts(old[f]) or float("inf")) <= now for f in changed)


def observe_agy(store, rows: list[dict], now: float | None = None) -> dict:
    """Records quota and evaluates the account fingerprint. Returns the current account state."""
    now = now or time.time()
    for r in rows:
        store.observe_quota("agy", "available" if r["remaining"] > 0 else "limited", "agy usage",
                            window=f"{r['family']} / {r['window']}", unit="%", remaining=r["remaining"],
                            resets_at=r["resets"], raw=r["raw"])
    fp = agy_fingerprint(rows)
    cur = store.account("agy")
    if fp is None:
        return cur or {}
    if cur is None:
        store.record_account("agy", None, fp, False, "primera observación: falta declarar la cuenta")
    elif not cur["fingerprint"]:     # declared account without a fingerprint yet: attach it without losing the label
        store.record_account("agy", cur["label"], fp, cur["confirmed"], "huella asociada a la cuenta declarada")
    elif cur["fingerprint"] != fp:
        if is_renewal(cur["fingerprint"], fp, now):
            store.record_account("agy", cur["label"], fp, cur["confirmed"], "ventana semanal renovada")
        else:
            store.record_account("agy", None, fp, False,
                                 "la renovación semanal cambió antes de cumplirse: posible cambio de cuenta")
    return store.account("agy")


class ObservationError(RuntimeError):
    pass


def refresh_agy(store) -> dict:
    r = subprocess.run(["agy", "usage"], capture_output=True, text=True, encoding="utf-8", errors="replace",
                       timeout=60, stdin=subprocess.DEVNULL)
    rows = parse_agy_usage(r.stdout)
    if r.returncode != 0 or not rows:     # a failed observation cannot pass as valid
        raise ObservationError(messages.text("err_agy_usage", code=r.returncode, rows=len(rows),
                                             detail=(r.stderr or r.stdout)[-200:]))
    return observe_agy(store, rows)


CODEX_WINDOWS = {300: "Five Hour Limit Remaining", 10080: "Weekly Limit Remaining"}
CODEX_SOURCE = "codex app-server account/rateLimits/read"


def codex_windows(resp: dict) -> list[dict]:
    """Convert account/rateLimits/read response into windows with remaining %. Read-only; zero tokens."""
    import datetime as dt
    snaps = resp.get("rateLimitsByLimitId") or {"codex": resp.get("rateLimits") or {}}
    out = []
    for lid, snap in snaps.items():
        if not isinstance(snap, dict):
            continue
        prefix = "Codex" if lid == "codex" else f"Codex {snap.get('limitName') or lid}"
        for slot in ("primary", "secondary"):
            w = snap.get(slot)
            if not isinstance(w, dict) or not isinstance(w.get("usedPercent"), (int, float)):
                continue
            mins = w.get("windowDurationMins")
            reset = w.get("resetsAt")
            out.append({"window": f"{prefix} / {CODEX_WINDOWS.get(mins, f'{mins} min')}",
                        "remaining": max(0.0, 100.0 - w["usedPercent"]),
                        "resets_at": dt.datetime.fromtimestamp(reset, dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
                        if isinstance(reset, (int, float)) else None})
    return out


def _codex_error(error) -> str:
    return str(error.get("message") or error if isinstance(error, dict) else error)[:300]


def read_codex_limits(timeout_s: float = 30) -> dict:
    """Talk to `codex app-server` over stdio: initialize + account/rateLimits/read, then close. Never calls
    consuming methods (e.g. rateLimitResetCredit/consume): the method list is fixed."""
    import threading
    from .adapters import native_exe, clean_env
    proc = subprocess.Popen([native_exe("codex"), "app-server"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, text=True, encoding="utf-8", errors="replace", env=clean_env(),
                            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    timer = threading.Timer(timeout_s, proc.kill); timer.start()
    try:
        def send(msg):
            proc.stdin.write(json.dumps(msg) + "\n"); proc.stdin.flush()
        send({"id": 1, "method": "initialize", "params": {"clientInfo": {"name": "chorastra", "version": "1"}}})
        sent = False
        for line in proc.stdout:
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                continue
            if msg.get("id") == 1 and not sent:
                if "error" in msg:
                    raise ObservationError(f"codex app-server initialize: {_codex_error(msg['error'])}")
                send({"method": "initialized"})
                send({"id": 2, "method": "account/rateLimits/read"})
                sent = True
            elif msg.get("id") == 2:
                if "authentication required" in str(msg.get("error")):
                    raise ObservationError(messages.text("err_codex_signed_out"))
                if "error" in msg:
                    raise ObservationError(f"codex rateLimits/read: {_codex_error(msg['error'])}")
                return msg.get("result") or {}
        raise ObservationError(messages.text("err_codex_no_answer"))
    finally:
        timer.cancel()
        try:
            proc.stdin.close()
        except OSError:
            pass
        proc.kill(); proc.wait(timeout=10)


def refresh_codex(store) -> list[dict]:
    answer = read_codex_limits()
    rows = codex_windows(answer)
    credits = (answer.get("rateLimits") or {}).get("credits") or {}
    access.note_plan("codex", bool(rows or credits.get("hasCredits") or credits.get("unlimited")))
    if not rows:
        raise ObservationError(messages.text("err_codex_no_windows"))
    for r in rows:
        store.observe_quota("codex", "available" if r["remaining"] > 0 else "limited", CODEX_SOURCE,
                            window=r["window"], unit="%", remaining=r["remaining"], resets_at=r["resets_at"])
    return rows


def account_guard(store, adapter, cfg=None):
    acc = store.account(getattr(adapter, "account_key", adapter.name))
    if acc and not acc["confirmed"]:
        raise PolicyError(messages.text("router_err_account_unconfirmed", cfg, provider=adapter.name, source=acc["source"]))


CLAUDE_SOURCE = "claude /usage"
_CLAUDE_USAGE_RE = re.compile(
    r"^Current (?P<span>session|week)(?: \((?P<scope>[^)]+)\))?: (?P<used>\d+(?:\.\d+)?)% used"
    r"(?:.*?\bresets (?P<reset>[^(]+?)(?: \(UTC\))?)?\s*$", re.MULTILINE)
_CLAUDE_ONE_MODEL_RE = re.compile(r"\bWeekly (?!Limit\b)", re.IGNORECASE)
_claude_usage_off = False           # set when a client did not answer locally, so it is never asked again


def _claude_reset(text: str | None, now: float) -> str | None:
    """`Dec 23, 4am`, `Dec 23, 3:59am` or `4am`, always UTC, to the format of the quota table."""
    import datetime as dt
    if not text:
        return None
    today = dt.datetime.fromtimestamp(now, dt.timezone.utc)
    clean = text.strip().replace(" at ", ", ")
    day, _, hour = clean.rpartition(", ")
    for hour_format in ("%I%p", "%I:%M%p"):
        try:
            stamp = dt.datetime.strptime(f"{today.year} {day or today.strftime('%b %d')} {hour.replace(' ', '')}",
                                         f"%Y %b %d {hour_format}").replace(tzinfo=dt.timezone.utc)
        except ValueError:
            continue
        if stamp < today - dt.timedelta(hours=1):       # only a day or a year that has already changed
            stamp = stamp.replace(year=stamp.year + 1) if day else stamp + dt.timedelta(days=1)
        return stamp.strftime("%Y-%m-%dT%H:%M:%SZ")
    return None


def claude_usage_windows(text: str, now: float | None = None) -> list[dict]:
    """Remaining % per window from the text of Claude Code's `/usage`. Unknown lines are ignored."""
    from .adapters import CLAUDE_WINDOWS
    now = time.time() if now is None else now
    out = []
    for m in _CLAUDE_USAGE_RE.finditer(text or ""):
        scope = (m["scope"] or "").strip().casefold()
        if m["span"] == "session":
            window = CLAUDE_WINDOWS["five_hour"]
        elif scope in ("", "all models"):
            window = CLAUDE_WINDOWS["seven_day"]
        else:
            window = f"Weekly {m['scope'].strip().removesuffix(' only').title()} Limit Remaining"
        out.append({"window": f"Claude / {window}", "remaining": max(0.0, round(100 - float(m["used"]), 1)),
                    "resets_at": _claude_reset(m["reset"], now)})
    return out


def read_claude_usage(timeout_s: float = 30) -> str:
    """Ask the official client for `/usage`, which it answers by itself: no model turn and no tokens.

    `--safe-mode` skips hooks, plugins and MCP servers. Clients that do not know it reject the call before sending
    anything. If a client ever answers with a model turn, reading stops until Chorastra restarts."""
    global _claude_usage_off
    import tempfile
    from .adapters import Claude, clean_env, native_exe
    if _claude_usage_off:
        raise ObservationError(messages.text("err_claude_usage_turn"))
    env = {k: v for k, v in clean_env().items() if k.upper() not in Claude.NESTED} | {"TZ": "UTC"}
    r = subprocess.run([native_exe("claude"), "-p", "/usage", "--safe-mode", "--tools", "", "--model", "haiku",
                        "--output-format", "json", "--no-session-persistence"],
                       capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=timeout_s,
                       stdin=subprocess.DEVNULL, env=env, cwd=tempfile.gettempdir())
    try:
        answer = json.loads(r.stdout)
    except ValueError:
        answer = None
    if not isinstance(answer, dict) or r.returncode:
        raise ObservationError(messages.text("err_claude_usage", detail=(r.stderr or r.stdout).strip()[-200:]))
    if answer.get("num_turns") or (answer.get("usage") or {}).get("output_tokens"):
        _claude_usage_off = True
        raise ObservationError(messages.text("err_claude_usage_turn"))
    return str(answer.get("result") or "")


def refresh_claude(store) -> list[dict]:
    """Store the current Claude plan windows. Reads the whole account, other devices included. Zero tokens."""
    rows = claude_usage_windows(read_claude_usage())
    if not rows:
        raise ObservationError(messages.text("err_claude_no_windows"))
    for r in rows:
        store.observe_quota("claude", "available" if r["remaining"] > 0 else "limited", CLAUDE_SOURCE,
                            window=r["window"], unit="%", remaining=r["remaining"], resets_at=r["resets_at"])
    return rows


def drop_superseded(rows: list[dict], provider: str) -> list[dict]:
    """Keep the most recent reading for each window without mixing pools or families."""
    latest = {}
    for row in rows:
        label = (row["window"] or "").strip().casefold()
        prefix, _, window = label.rpartition(" / ")
        prefix, window = prefix.strip(), window.strip()
        if prefix == provider.casefold():
            prefix = ""
        window = {"semanal": "weekly limit remaining",
                  "5 horas": "five hour limit remaining"}.get(window, window)
        key = prefix, window
        previous = latest.get(key)
        if previous is None or (row["observed_at"], row["id"]) > (previous["observed_at"], previous["id"]):
            latest[key] = row

    # A generic manual plan entry becomes obsolete once an official reading arrives.
    official = max(((r["observed_at"], r["id"]) for r in rows
                    if "manual" not in (r["source"] or "").casefold()), default=None)
    return [r for key, r in latest.items()
            if not (key in {("", ""), ("", "cuota del plan (dato del usuario)")}
                    and "manual" in (r["source"] or "").casefold()
                    and official and (r["observed_at"], r["id"]) < official)]


def quota_windows(store, provider, family, now):
    """Latest valid remaining percentages since the last account change, shared by reserve checks and display."""
    acc = store.account(provider)
    since = acc["observed_at"] if acc else 0
    rows = store.query(
        "SELECT id, window, remaining, resets_at, observed_at, source FROM ("
        "SELECT *, row_number() OVER (PARTITION BY window ORDER BY observed_at DESC, id DESC) AS rank "
        "FROM quota_obs WHERE provider=? AND remaining IS NOT NULL AND observed_at>=?"
        ") WHERE rank=1 ORDER BY window", (provider, since - 1))
    if family:
        rows = [r for r in rows if (r["window"] or "").startswith(family)]
    for row in drop_superseded(rows, provider):
        reset = _ts(row["resets_at"]) if row["resets_at"] else None
        if now - row["observed_at"] <= RESERVE_MAX_AGE_S and (reset is None or reset >= now):
            yield row


def claude_quota_needs_confirmation(store, now=None):
    """An old reading remains visible, but is not fresh enough to pick Claude in Auto mode."""
    now = time.time() if now is None else now
    rows = list(quota_windows(store, "claude", None, now))
    return not rows or any(now - row["observed_at"] > CLAUDE_AUTO_MAX_AGE_S for row in rows)


def reserve_state(store, cfg, provider, now=None):
    """(minimum valid observed remaining, window) or (None, None) if no valid observation exists.
    provider: name or adapter. For agy, only the model's quota family (Gemini or Claude/GPT) counts."""
    now = now or time.time()
    family = None
    if not isinstance(provider, str):
        family, provider = getattr(provider, "family", None), getattr(provider, "account_key", provider.name)
    elif provider in ("agy", "agy-claude"):
        from .adapters import registry
        x = registry()[provider]; family, provider = x.family, x.account_key
    best = (None, None)
    for q in quota_windows(store, provider, family, now):
        if provider == "claude" and _CLAUDE_ONE_MODEL_RE.search(q["window"] or ""):
            continue                    # the limit of a single model does not stop the others
        if best[0] is None or q["remaining"] < best[0]:
            best = (q["remaining"], q["window"])
    return best


def pace_state(store, provider, now=None) -> tuple[int, dict]:
    """Where a paid plan stands: -1 when much of its week would expire unused, 1 when it would run out well before it
    renews, 0 otherwise. The window that runs out decides, because nobody can work with the other one alone."""
    now = now or time.time()
    spare = None
    for q in quota_windows(store, provider.account_key, provider.family, now):
        window = q["window"] or ""
        if provider.name == "claude" and _CLAUDE_ONE_MODEL_RE.search(window):
            continue
        state = pace(window, q["remaining"], _ts(q["resets_at"]) if q["resets_at"] else None, q["observed_at"], now) or {}
        if "out_at" in state:
            return 1, state
        if re.search("weekly|semanal", window, re.IGNORECASE) and state.get("left_at_reset", 0) >= SPARE_PCT:
            spare = state
    return (-1, spare) if spare else (0, {})


def local_up(adapter) -> bool:
    import urllib.request
    url = getattr(adapter, "url", "")
    if not url:
        return False
    base = url.split("/api/")[0].split("/v1/")[0]
    probe = base + ("/api/tags" if adapter.style == "ollama" else "/v1/models")
    try:
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(probe, timeout=1.5) as r:
            return r.status == 200
    except OSError:
        return False


def too_long(adapter, chars: int) -> bool:
    limit = getattr(adapter, "max_chars", None)
    return limit is not None and chars > limit


def route(store, cfg, registry: dict, data: str, n: int = 1, prefer: str = "auto",
          kind: str = "ask", images: int = 0, chars: int = 0) -> tuple[list, list[str]]:
    """Select n providers and explain each exclusion and the ranking. prefer: auto | local | commercial.
    Within each group, sorts by measured quality in this mode (verdicts); then paid plans by how their quota is going
    (first the one that would expire unused, last the one that would run out) and fixed cost, local ones by speed. Excludes
    a provider with proven low quality (>=5 verdicts, <50%) and one that cannot take `chars` characters. With no data, everything scores 0.5 and other factors decide."""
    from .quality import stats, low_quality
    from .usage import route_cost
    from .localserve import configured_launcher
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    launchable = set()
    q = stats(store, kind)
    def qtxt(name):
        s = q.get(name)
        return t("router_reason_quality_stats", accepted=s["aceptadas"], judged=s["juzgadas"], kind=kind, secs=s["seg_mediana"]) if s else t("router_reason_no_verdicts")
    reasons, ok = [], []
    reserve = cfg.get("quota_reserve_pct", 5)
    for name, ad in registry.items():
        if not ad.available():
            reasons.append(f"{name}: {t('router_reason_not_installed')}")
            continue
        try:
            admit(cfg, ad, data, images)     # with images, providers without vision are excluded with a reason
        except PolicyError as e:
            reasons.append(f"{name}: {e}")
            continue
        if not in_auto(cfg, name):
            reasons.append(f"{name}: {t('router_reason_out_of_auto', name=name)}")
            continue
        if too_long(ad, chars):
            reasons.append(f"{name}: {t('router_reason_too_long', limit=ad.max_chars, chars=chars)}")
            continue
        if low_quality(q.get(name)):
            reasons.append(f"{name}: {t('router_reason_low_quality', quality=qtxt(name), name=name)}")
            continue
        score = -(q[name]["puntaje"]) if name in q else -0.5
        speed = (q.get(name) or {}).get("seg_mediana") or 1e6
        if ad.commercial:
            if cfg.get("auto_commercial") is not True:
                reasons.append(f"{name}: {t('router_reason_auto_commercial_off', name=name)}")
                continue
            sin_acceso = access.blocked(store, ad)
            if sin_acceso:
                reasons.append(f"{name}: {t(f'access_{sin_acceso}')}")
                continue
            acc = store.account(ad.account_key)
            if acc and not acc["confirmed"]:
                reasons.append(f"{name}: {t('router_reason_unconfirmed_account')}")
                continue
            rem, win = reserve_state(store, cfg, ad)
            if rem is not None and rem <= reserve:
                reasons.append(f"{name}: {t('router_reason_in_reserve', rem=f'{rem:g}', window=win)}")
                continue
            if name == "claude" and claude_quota_needs_confirmation(store):
                reasons.append(f"{name}: {t('router_reason_claude_unconfirmed', name=name)}")
                continue
            cost, cost_txt = route_cost(store, name, cfg)    # at equal quality, prefer the lower fixed cost
            quota_s = t("router_reason_observed_quota", rem=f"{rem:g}") if rem is not None else t("router_reason_unknown_quota")
            turn, state = pace_state(store, ad)
            if turn:
                quota_s += "; " + (t("router_reason_runs_out") if turn > 0 else t("router_reason_would_expire", pct=state["left_at_reset"]))
            ok.append((0 if prefer != "local" else 2, score, (turn, cost, -(rem if rem is not None else -1)), name, ad,
                       f"{name}: {quota_s}; {cost_txt}; {qtxt(name)}"))
        else:
            if getattr(ad, "cloud_free", False):
                from .cli import wait_free_limit
                try:
                    wait_free_limit(store, ad)
                except PolicyError as e:
                    reasons.append(f"{name}: {e}")
                    continue
                ok.append((1 if prefer != "local" else 0, score, speed, name, ad,
                           f"{name}: {t('router_reason_free_cloud')}; {qtxt(name)}"))
                continue
            launcher = configured_launcher(cfg, name)
            if launcher:
                launchable.add(name)
            if not local_up(ad):
                if not launcher or not launcher[0].is_file():
                    reasons.append(f"{name}: {t('router_reason_local_down')}")
                    continue
                speed += 35          # Strata on demand: ~30-40 s startup
            ok.append((1 if prefer != "local" else 0, score, speed, name, ad,
                       f"{name}: {t('router_reason_local_free')}; {qtxt(name)}"))
    if prefer == "commercial":
        ok = [x for x in ok if x[4].commercial]
    ok.sort(key=lambda x: (x[0], x[1], x[2], x[3]))
    chosen, strata = [], False
    for x in ok:                          # Strata serves one profile at a time
        if len(chosen) == n:
            break
        if x[3] in launchable:
            if strata:
                continue
            strata = True
        chosen.append(x)
    reasons += [t("router_reason_chosen", detail=x[5]) for x in chosen] + [t("router_reason_not_chosen", name=x[3]) for x in ok if x not in chosen]
    if not chosen:
        raise PolicyError(t("router_err_no_provider", reasons="; ".join(reasons)))
    return [x[4] for x in chosen], reasons


def explain_routing(store, cfg, registry: dict, data: str = "personal", prefer: str = "auto",
                    kind: str = "ask", images: int = 0, chars: int = 0) -> dict:
    """Return chosen providers and every routing reason without raising when none are admissible (0 tokens)."""
    try:
        chosen, reasons = route(store, cfg, registry, data, n=1, prefer=prefer, kind=kind, images=images, chars=chars)
        return {"ok": True, "chosen": [x.name for x in chosen], "reasons": reasons}
    except PolicyError as exc:
        msg = str(exc)
        return {"ok": False, "chosen": [], "reasons": [msg]}


def savings_hint(
    prompt: str,
    *,
    mode: str = "chat",
    attached_chars: int = 0,
    has_paid_target: bool = False,
) -> dict:
    """Deterministic pre-send token-savings suggestion (0 tokens, advisory only — never forces routing)."""
    text = prompt or ""
    fences = text.count("```") // 2
    total_chars = len(text.strip()) + max(0, int(attached_chars or 0))
    if mode == "chat" and has_paid_target and total_chars < 180 and fences == 0 and attached_chars == 0:
        return {"level": "light", "suggest_local": True, "suggest_budget": "economic", "reason": "short_simple"}
    if total_chars >= 4000 or fences >= 2:
        return {"level": "heavy", "suggest_local": False, "suggest_budget": "deep", "reason": "heavy_context"}
    return {"level": "normal", "suggest_local": False, "suggest_budget": None, "reason": "balanced"}
