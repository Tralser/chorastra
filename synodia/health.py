"""Chequeo de salud antes de trabajar (`synodia check`). Cero tokens: no llama a ningún modelo.

Responde a las cuatro preocupaciones del uso diario con datos, no con promesas:
- calidad: tareas sin veredicto y tasa de aceptación por modo (de `report`);
- consilio: qué proveedores están instalados y disponibles para consultas paralelas;
- recursos: reserva de cuota, cuenta declarada y freno de ráfaga en este momento;
- relevo: intentos huérfanos, tareas parciales relevables y propuestas de memoria pendientes.
"""
from __future__ import annotations

import os
import time
from pathlib import Path

from . import adapters as ad, messages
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
    out.append((OK if r == "ok" else FAIL, t("health_what_db"), f"quick_check: {r}"))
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


def render(rows, cfg=None) -> str:
    mark = {
        OK: messages.text("health_mark_ok", cfg),
        WARN: messages.text("health_mark_warn", cfg),
        FAIL: messages.text("health_mark_fail", cfg),
    }
    return "\n".join(f"{mark[s]} {what:<22} {detail}" for s, what, detail in rows)
