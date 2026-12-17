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

from . import adapters as ad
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


def checks(store, cfg, inside=frozenset()) -> list[tuple[str, str, str]]:
    out = []
    # Integridad de la base
    r = list(store.query("PRAGMA quick_check")[0].values())[0]
    out.append((OK if r == "ok" else FAIL, "base de datos", f"quick_check: {r}"))
    # Proveedores (consilio)
    reg = ad.registry(cfg)
    usable = []
    from .localserve import configured_launcher
    launchable = set()
    for name, x in reg.items():
        if x.simulated:
            continue
        if x.commercial:
            if not x.available():
                out.append((WARN, f"proveedor {name}", "no encontrado en PATH"))
                continue
            if x.account_key in inside:
                out.append((WARN, f"proveedor {name}", "instalado, pero bloqueado desde esta sesión (autollamada, D13)"))
                continue
            rem, win = reserve_state(store, cfg, x)
            pct = cfg.get("quota_reserve_pct", 5)
            acc = store.account(x.account_key)
            label = f"cuenta '{acc['label']}'" if acc and acc["label"] else "cuenta sin declarar"
            if rem is not None and rem < pct:
                out.append((WARN, f"proveedor {name}", f"en reserva: {rem:g}% en {win} (< {pct}%); {label}"))
            else:
                usable.append(name)
                q = f"{rem:g}% restante ({win})" if rem is not None else "sin observación de cuota vigente"
                out.append((OK, f"proveedor {name}", f"disponible; {q}; {label}"))
        elif getattr(x, "cloud_free", False):
            if x.available():
                last = store.query("SELECT error FROM attempts WHERE provider=? ORDER BY started_at DESC LIMIT 1", (name,))
                lim = last and last[0]["error"] and "limit" in (last[0]["error"] or "")
                (out.append((WARN, f"gratis {name}", f"último intento limitado: {last[0]['error']}")) if lim else
                 (usable.append(name), out.append((OK, f"gratis {name}", "instalado; solo datos públicos/sintéticos"))))
            else:
                out.append((WARN, f"gratis {name}", "no instalado"))
        else:
            launcher = configured_launcher(cfg, name)
            if launcher:
                launchable.add(name)
            if local_up(x):
                usable.append(name); out.append((OK, f"local {name}", "responde"))
            elif launcher is not None and launcher[0].is_file():
                usable.append(name)
                out.append((OK, f"local {name}", "apagado; se levanta solo al usarlo (~30–40 s) y se apaga al terminar"))
            else:
                out.append((WARN, f"local {name}", "no responde (servidor apagado)"))
    strata = [u for u in usable if u in launchable]
    if len(strata) > 1:                       # un solo perfil de Strata por vez
        usable = [u for u in usable if u not in launchable] + [strata[0]]
    out.append((OK if len(usable) >= 2 else WARN, "consilio",
                f"{len(usable)} proveedor(es) utilizables a la vez: {', '.join(usable) or 'ninguno'}"
                + (f" (Strata: {' o '.join(strata)}, uno por vez)" if len(strata) > 1 else "")))
    # Freno de gasto
    window, limit = cfg.get("burst_window_s", 600), cfg.get("burst_max_commercial", 15)
    comm = tuple(n for n, x in reg.items() if x.commercial) or ("",)
    n = store.query(f"SELECT count(*) n FROM attempts WHERE simulated=0 AND provider IN ({','.join('?' * len(comm))}) "
                    f"AND started_at>?", (*comm, time.time() - window))[0]["n"]
    out.append((OK if n < limit else WARN, "freno de ráfaga", f"{n}/{limit} intentos comerciales en {window // 60} min"))
    # Relevo
    running = store.query("SELECT id, pid, owner_pid, status FROM attempts WHERE status IN ('running','starting')")
    orphans = [r["id"] for r in running if not _alive(r["pid"] if r["status"] == "running" else r["owner_pid"])]
    if orphans:
        out.append((WARN, "relevo", f"{len(orphans)} intento(s) sin proceso vivo: ejecuta `synodia reconcile`"))
    relev = store.query("SELECT DISTINCT t.id FROM tasks t JOIN attempts a ON a.task_id=t.id WHERE a.simulated=0 AND "
                        "t.status IN ('partial','failed','waiting_quota') AND a.status IN ('failed','rate_limited','timeout',"
                        "'interrupted') AND a.superseded_by IS NULL AND t.created_at>? AND "
                        "json_extract(t.meta,'$.dismissed') IS NULL", (time.time() - 7 * 86400,))
    out.append((WARN if relev else OK, "relevo",
                f"{len(relev)} tarea(s) relevables con `synodia reassign <tarea> --to <proveedor>`"
                + (f": {', '.join(r['id'] for r in relev[:3])}" if relev else "")))
    # Memoria y calidad
    pend = store.query("SELECT count(*) n FROM notes WHERE state='proposed'")[0]["n"]
    block = store.query("SELECT count(*) n FROM notes WHERE kind='blocker' AND closed_at IS NULL AND state='active'")[0]["n"]
    out.append((WARN if pend else OK, "memoria", f"{pend} propuesta(s) de agentes pendientes; {block} bloqueo(s) abiertos"))
    from .report import build
    rep = build(store, 7)
    unrev = rep["completadas_sin_revisar"]
    out.append((WARN if unrev else OK, "calidad",
                f"{rep['aceptadas']} aceptadas, {rep['rechazadas']} rechazadas, {unrev} sin veredicto en 7 días"
                + (" (sin veredicto no hay medida de calidad)" if unrev else "")))
    return out


def render(rows) -> str:
    mark = {OK: "OK   ", WARN: "AVISO", FAIL: "FALLO"}
    return "\n".join(f"{mark[s]} {what:<22} {detail}" for s, what, detail in rows)
