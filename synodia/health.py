"""Pre-work health check (`synodia check`). Zero tokens: calls no models.

Answers four day-to-day concerns with data rather than promises:
- quality: unreviewed tasks and acceptance rate by mode (from `report`);
- council: which providers are installed and available for parallel queries;
- resources: quota reserve, declared account, and current burst brake state;
- handoff: orphan attempts, reassignable partial tasks, and pending memory proposals.
"""
from __future__ import annotations

import os
import time
from pathlib import Path

from . import adapters as ad, messages, term
from .router import local_up, reserve_state

OK, WARN, FAIL = "ok", "aviso", "fallo"


def _alive(pid) -> bool:
    if not pid:
        return False
    try:
        os.kill(pid, 0) if os.name != "nt" else None
    except OSError:
        return False
    if os.name == "nt":
        import ctypes
        k = ctypes.WinDLL("kernel32")
        k.OpenProcess.restype = ctypes.c_void_p
        h = k.OpenProcess(0x1000, 0, int(pid))       # PROCESS_QUERY_LIMITED_INFORMATION
        if not h:
            return False
        code = ctypes.c_ulong(0)
        k.GetExitCodeProcess(ctypes.c_void_p(h), ctypes.byref(code)); k.CloseHandle(ctypes.c_void_p(h))
        return code.value == 259                       # STILL_ACTIVE
    return True


def _win_label(win: str | None, cfg) -> str:
    raw = (win or "").split(" / ")[-1].strip()
    mapped = {
        "weekly limit remaining": "models_window_weekly",
        "semanal": "models_window_weekly",
        "five hour limit remaining": "models_window_five_hours",
        "5 horas": "models_window_five_hours",
        "cuota": "cli_quota_word",
    }.get(raw.casefold())
    if mapped:
        prefix = (win or "").rpartition(" / ")[0].strip()
        label = messages.text(mapped, cfg)
        return f"{prefix} / {label}" if prefix else label
    return win or messages.text("cli_quota_word", cfg)


def checks(store, cfg, inside=frozenset()) -> list[tuple[str, str, str]]:
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    out = []
    # Database integrity
    r = list(store.query("PRAGMA quick_check")[0].values())[0]
    db_detail = t("cli_check_db_ok") if r == "ok" else t("cli_check_db_err", detail=r)
    out.append((OK if r == "ok" else FAIL, t("health_what_db"), db_detail))
    # Providers (council)
    reg = ad.registry(cfg)
    usable = []
    from .localserve import configured_launcher
    launchable = set()
    for name, x in reg.items():
        if x.simulated:
            continue
        if x.commercial:
            what = t("health_what_provider", name=name)
            if not x.available():
                out.append((WARN, what, t("health_not_in_path")))
                continue
            if x.account_key in inside:
                out.append((WARN, what, t("health_self_call_blocked")))
                continue
            rem, win = reserve_state(store, cfg, x)
            win_label = _win_label(win, cfg)
            pct = cfg.get("quota_reserve_pct", 5)
            acc = store.account(x.account_key)
            label = t("health_account_labeled", label=acc["label"]) if acc and acc["label"] else t("health_account_undeclared")
            if rem is not None and rem < pct:
                out.append((WARN, what, t("health_in_reserve", rem=rem, win=win_label, pct=pct, label=label)))
            else:
                usable.append(name)
                q = t("health_quota_remaining", rem=rem, win=win_label) if rem is not None else t("health_no_quota_obs")
                out.append((OK, what, t("health_available_detail", quota=q, label=label)))
        elif getattr(x, "cloud_free", False):
            what = t("health_what_free", name=name)
            if x.available():
                last = store.query("SELECT error FROM attempts WHERE provider=? ORDER BY started_at DESC LIMIT 1", (name,))
                lim = last and last[0]["error"] and "limit" in (last[0]["error"] or "")
                (out.append((WARN, what, t("health_free_limited", error=last[0]["error"]))) if lim else
                 (usable.append(name), out.append((OK, what, t("health_free_ready")))))
            else:
                out.append((WARN, what, t("health_not_installed")))
        else:
            what = t("health_what_local", name=name)
            launcher = configured_launcher(cfg, name)
            if launcher:
                launchable.add(name)
            if local_up(x):
                usable.append(name); out.append((OK, what, t("health_local_up")))
            elif launcher is not None and launcher[0].is_file():
                usable.append(name)
                out.append((OK, what, t("health_local_ondemand")))
            else:
                out.append((WARN, what, t("health_local_down")))
    strata = [u for u in usable if u in launchable]
    if len(strata) > 1:                       # one Strata profile at a time
        usable = [u for u in usable if u not in launchable] + [strata[0]]
    strata_note = t("health_strata_one_at_a_time", names=t("health_or_word").join(strata)) if len(strata) > 1 else ""
    out.append((OK if len(usable) >= 2 else WARN, t("health_what_council"),
                t("health_council_detail", count=len(usable),
                  providers=", ".join(usable) or t("health_none_word"), strata=strata_note)))
    # Burst guard
    window, limit = cfg.get("burst_window_s", 600), cfg.get("burst_max_commercial", 15)
    comm = tuple(n for n, x in reg.items() if x.commercial) or ("",)
    n = store.query(f"SELECT count(*) n FROM attempts WHERE simulated=0 AND provider IN ({','.join('?' * len(comm))}) "
                    f"AND started_at>?", (*comm, time.time() - window))[0]["n"]
    out.append((OK if n < limit else WARN, t("health_what_burst"),
                t("health_burst_detail", count=n, limit=limit, mins=window // 60)))
    # Handoff
    running = store.query("SELECT id, pid, owner_pid, status FROM attempts WHERE status IN ('running','starting')")
    orphans = [r["id"] for r in running if not _alive(r["pid"] if r["status"] == "running" else r["owner_pid"])]
    if orphans:
        out.append((WARN, t("health_what_handoff"), t("health_orphans_detail", count=len(orphans))))
    relev = store.query("SELECT DISTINCT t.id FROM tasks t JOIN attempts a ON a.task_id=t.id WHERE a.simulated=0 AND "
                        "t.status IN ('partial','failed','waiting_quota') AND a.status IN ('failed','rate_limited','timeout',"
                        "'interrupted') AND a.superseded_by IS NULL AND t.created_at>? AND "
                        "json_extract(t.meta,'$.dismissed') IS NULL", (time.time() - 7 * 86400,))
    ids = f": {', '.join(r['id'] for r in relev[:3])}" if relev else ""
    out.append((WARN if relev else OK, t("health_what_handoff"),
                t("health_reassignable_detail", count=len(relev), ids=ids)))
    # Memory and quality
    pend = store.query("SELECT count(*) n FROM notes WHERE state='proposed'")[0]["n"]
    block = store.query("SELECT count(*) n FROM notes WHERE kind='blocker' AND closed_at IS NULL AND state='active'")[0]["n"]
    out.append((WARN if pend else OK, t("health_what_memory"),
                t("health_memory_detail", pending=pend, blockers=block)))
    from .report import build
    rep = build(store, 7)
    unrev = rep["completadas_sin_revisar"]
    out.append((WARN if unrev else OK, t("health_what_quality"),
                t("health_quality_detail", accepted=rep["aceptadas"], rejected=rep["rechazadas"],
                  unreviewed=unrev, hint=t("health_quality_hint") if unrev else "")))
    return out


def render(rows, cfg=None, *, theme: term.Theme | None = None) -> str:
    th = term.current() if theme is None else theme
    icons = {OK: th.icon("local"), WARN: th.icon("warn"), FAIL: th.icon("error")}
    tones = {OK: "muted", WARN: "warn", FAIL: "error"}
    return "\n".join(
        th.item(icons[s], what, th.style(detail, tones[s]), name_width=20)
        for s, what, detail in rows
    )


def render_check(
    store,
    cfg,
    inside=frozenset(),
    *,
    setup: dict | None = None,
    theme: term.Theme | None = None,
) -> tuple[str, int]:
    """Render `synodia check` in Planetarium style without losing diagnostic detail."""
    from .localserve import configured_launcher
    from .models import display_name, format_window_line, ordered_windows, windows
    from .report import build

    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    reg = ad.registry(cfg)
    pct = cfg.get("quota_reserve_pct", 5)

    clients_by_key: dict[str, dict] = {}
    if setup and setup.get("clients"):
        for c in setup["clients"]:
            clients_by_key[c["name"]] = c

    paid_lines: list[str] = []
    local_lines: list[str] = []
    free_lines: list[str] = []
    paid_ready = 0
    local_ready = 0
    warnings = 0
    errors = 0
    launchable = set()
    strata_ready = []

    for name, x in reg.items():
        if x.simulated:
            continue
        if x.commercial:
            label = display_name(name)
            client_info = clients_by_key.get(x.account_key)
            if not x.available():
                warnings += 1
                hint = client_info["install"] if client_info and client_info.get("status") == "missing" else t("health_not_in_path")
                paid_lines.extend(th.wrap_item(th.icon("off"), label, hint, name_color="muted", detail_color="muted"))
                continue
            if x.account_key in inside:
                warnings += 1
                paid_lines.extend(th.wrap_item(th.icon("warn"), label, t("health_self_call_blocked"), detail_color="warn"))
                continue
            if client_info and client_info.get("status") == "signed_out":
                warnings += 1
                paid_lines.extend(th.wrap_item(th.icon("warn"), label, client_info["login"], detail_color="warn"))
                continue

            wins = ordered_windows(windows(store, x.account_key, x.family))
            rem, _ = reserve_state(store, cfg, x)
            in_reserve = rem is not None and rem < pct
            paid_disabled = bool(client_info and client_info.get("status") == "ready" and not client_info.get("enabled"))
            if in_reserve or paid_disabled:
                warnings += 1
            else:
                paid_ready += 1

            icon = th.icon("warn") if (in_reserve or paid_disabled) else th.icon("paid")
            if wins:
                first_detail = format_window_line(wins[0], th, cfg, reserve=pct)
                if paid_disabled:
                    first_detail += th.dot() + th.style(t("paid_disabled"), "warn")
                elif in_reserve:
                    first_detail += th.dot() + th.style(t("cli_check_in_reserve"), "warn")
                paid_lines.append(th.item(icon, label, first_detail))
                for extra in wins[1:]:
                    paid_lines.append(th.subitem(format_window_line(extra, th, cfg, reserve=pct)))
            else:
                detail = t("paid_disabled") if paid_disabled else t("cli_check_no_quota")
                tone = "warn" if paid_disabled else "muted"
                paid_lines.append(th.item(icon, label, th.style(detail, tone)))
        elif getattr(x, "cloud_free", False):
            if x.available():
                last = store.query("SELECT error FROM attempts WHERE provider=? ORDER BY started_at DESC LIMIT 1", (name,))
                lim = last and last[0]["error"] and "limit" in (last[0]["error"] or "")
                if lim:
                    warnings += 1
                    free_lines.extend(th.wrap_item(th.icon("warn"), name, t("health_free_limited", error=last[0]["error"]), detail_color="warn"))
                else:
                    free_lines.extend(th.wrap_item(th.icon("local"), name, t("health_free_ready"), detail_color="muted"))
            else:
                warnings += 1
                free_lines.extend(th.wrap_item(th.icon("off"), name, t("health_not_installed"), name_color="muted", detail_color="muted"))
        else:
            launcher = configured_launcher(cfg, name)
            if launcher:
                launchable.add(name)
            if local_up(x):
                local_ready += 1
                if name in launchable:
                    strata_ready.append(name)
                local_lines.append(th.item(th.icon("local"), name, th.style(t("cli_check_ready"), "cyan")))
            elif launcher is not None and launcher[0].is_file():
                local_ready += 1
                strata_ready.append(name)
                local_lines.append(th.item(th.icon("off"), name, th.style(t("cli_check_off_ondemand"), "muted"), name_color="muted"))
            else:
                warnings += 1
                local_lines.append(th.item(th.icon("off"), name, th.style(t("cli_check_off"), "muted"), name_color="muted"))

    # One Strata profile can run at a time: avoid double-counting on-demand profiles in ready total.
    if len(strata_ready) > 1:
        local_ready -= len(strata_ready) - 1

    if setup and setup.get("detected"):
        local_lines.extend(
            th.wrap(f"{t('detected_ollama')}: {', '.join(setup['detected'])}", indent=4, color="muted")
        )

    # System diagnostics (database, burst limit, handoff/orphans, memory, 7-day quality)
    sys_lines: list[str] = []
    sys_keys = ("health_what_db", "health_what_burst", "health_what_handoff", "health_what_memory", "health_what_quality")
    sys_name_w = max(15, max(len(t(k)) for k in sys_keys) + 1)
    db_ok = list(store.query("PRAGMA quick_check")[0].values())[0]
    if db_ok == "ok":
        sys_lines.extend(th.wrap_item(th.icon("local"), t("health_what_db"), t("cli_check_db_ok"), name_width=sys_name_w, detail_color="muted"))
    else:
        errors += 1
        sys_lines.extend(th.wrap_item(th.icon("error"), t("health_what_db"), t("cli_check_db_err", detail=db_ok), name_width=sys_name_w, detail_color="error"))

    window_s, limit = cfg.get("burst_window_s", 600), cfg.get("burst_max_commercial", 15)
    comm = tuple(n for n, x in reg.items() if x.commercial) or ("",)
    burst_n = store.query(
        f"SELECT count(*) n FROM attempts WHERE simulated=0 AND provider IN ({','.join('?' * len(comm))}) AND started_at>?",
        (*comm, time.time() - window_s),
    )[0]["n"]
    burst_warn = burst_n >= limit
    if burst_warn:
        warnings += 1
    sys_lines.extend(
        th.wrap_item(
            th.icon("warn") if burst_warn else th.icon("local"),
            t("health_what_burst"),
            t("health_burst_detail", count=burst_n, limit=limit, mins=window_s // 60),
            name_width=sys_name_w,
            detail_color="warn" if burst_warn else "muted",
        )
    )

    running = store.query("SELECT id, pid, owner_pid, status FROM attempts WHERE status IN ('running','starting')")
    orphans = [r["id"] for r in running if not _alive(r["pid"] if r["status"] == "running" else r["owner_pid"])]
    if orphans:
        warnings += 1
        sys_lines.extend(th.wrap_item(th.icon("warn"), t("health_what_handoff"), t("health_orphans_detail", count=len(orphans)), name_width=sys_name_w, detail_color="warn"))
    relev = store.query(
        "SELECT DISTINCT t.id FROM tasks t JOIN attempts a ON a.task_id=t.id WHERE a.simulated=0 AND "
        "t.status IN ('partial','failed','waiting_quota') AND a.status IN ('failed','rate_limited','timeout',"
        "'interrupted') AND a.superseded_by IS NULL AND t.created_at>? AND "
        "json_extract(t.meta,'$.dismissed') IS NULL",
        (time.time() - 7 * 86400,),
    )
    if relev:
        warnings += 1
        ids = f": {', '.join(r['id'] for r in relev[:3])}"
        sys_lines.extend(th.wrap_item(th.icon("warn"), t("health_what_handoff"), t("health_reassignable_detail", count=len(relev), ids=ids), name_width=sys_name_w, detail_color="warn"))
    elif not orphans:
        sys_lines.extend(th.wrap_item(th.icon("local"), t("health_what_handoff"), t("cli_check_handoff_ok"), name_width=sys_name_w, detail_color="muted"))

    pend = store.query("SELECT count(*) n FROM notes WHERE state='proposed'")[0]["n"]
    block = store.query("SELECT count(*) n FROM notes WHERE kind='blocker' AND closed_at IS NULL AND state='active'")[0]["n"]
    if pend:
        warnings += 1
    sys_lines.extend(
        th.wrap_item(
            th.icon("warn") if pend else th.icon("local"),
            t("health_what_memory"),
            t("health_memory_detail", pending=pend, blockers=block),
            name_width=sys_name_w,
            detail_color="warn" if pend else "muted",
        )
    )

    rep = build(store, 7)
    unrev = rep["completadas_sin_revisar"]
    if unrev:
        warnings += 1
    sys_lines.extend(
        th.wrap_item(
            th.icon("warn") if unrev else th.icon("local"),
            t("health_what_quality"),
            t("health_quality_detail", accepted=rep["aceptadas"], rejected=rep["rechazadas"], unreviewed=unrev, hint=""),
            name_width=sys_name_w,
            detail_color="warn" if unrev else "muted",
        )
    )

    out = [th.header(t("cli_check_title"), t("cli_zero_tokens")), ""]
    if paid_lines:
        out.append(th.section(t("cli_section_paid")))
        out.extend(paid_lines)
        out.append("")
    if local_lines:
        out.append(th.section(t("cli_section_local")))
        out.extend(local_lines)
        out.append("")
    if free_lines:
        out.append(th.section(t("cli_section_free")))
        out.extend(free_lines)
        out.append("")
    out.append(th.section(t("cli_section_system")))
    out.extend(sys_lines)
    out.append("")

    counts = th.style(t("cli_check_summary_counts", paid=paid_ready, local=local_ready), "cream")
    tail_parts = [counts]
    if errors:
        ekey = "cli_check_errors_one" if errors == 1 else "cli_check_errors_other"
        tail_parts.append(th.style(t(ekey, count=errors), "error"))
    if warnings:
        wkey = "cli_check_warnings_one" if warnings == 1 else "cli_check_warnings_other"
        tail_parts.append(th.style(t(wkey, count=warnings), "warn"))
    elif not errors:
        tail_parts.append(th.style(t("cli_check_all_ok"), "cyan"))
    sep = f"  {th.style(th.sym('dot'), 'faint')}  "
    out.append(th.summary(sep.join(tail_parts)))
    return "\n".join(out), (1 if errors else 0)
