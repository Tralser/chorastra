"""Period report (F4): accepted work, usage by provider, and failures. Deterministic, without models.

"Accepted" = completed task that no one marked as rejected (`synodia verdict <tarea> rechazada`). The human
verdict is optional; without it, the completed task counts as "completed without review", never as accepted.
In a council judged only per answer (`verdict --intento`), the task is accepted if any answer was.
"""
from __future__ import annotations

import json
import time

from .handoff import usage_by_provider


def task_verdict(meta: dict) -> tuple[str | None, str | None]:
    """(verdict, source) of the task. The task verdict takes precedence; if absent, it is derived from the per-answer verdicts:
    accepted if at least one answer worked, rejected if all judged ones failed. Source is human if
    any answer was judged by the user."""
    if meta.get("verdict"):
        return meta["verdict"], meta.get("verdict_by") or "humano"
    av = list((meta.get("attempt_verdicts") or {}).values())
    if not av:
        return None, None
    value = "aceptada" if any(x.get("value") == "aceptada" for x in av) else "rechazada"
    return value, "humano" if any(x.get("by") == "humano" for x in av) else "claude"


def build(store, days: float = 7.0) -> dict:
    since = time.time() - days * 86400
    tasks = store.query(
        "SELECT id, kind, status, meta, json_extract(meta, '$.automatic_audit') automatic_audit "
        "FROM tasks WHERE created_at>=? AND EXISTS "
        "(SELECT 1 FROM attempts WHERE task_id=tasks.id AND simulated=0)", (since,))
    real = [task for task in tasks if not task["automatic_audit"]]
    audits = [task for task in tasks if task["automatic_audit"]]
    verdict, by_source, both, agree = {}, {"humano": 0, "claude": 0}, 0, 0
    for t in real:
        meta = json.loads(t["meta"] or "{}")
        verdict[t["id"]], src = task_verdict(meta)
        if src:
            by_source[src] = by_source.get(src, 0) + 1
        if meta.get("verdict_humano") and meta.get("verdict_claude"):     # Claude vs user calibration
            both += 1; agree += meta["verdict_humano"] == meta["verdict_claude"]
    by_status, by_kind = {}, {}
    for t in real:
        by_status[t["status"]] = by_status.get(t["status"], 0) + 1
        by_kind[t["kind"]] = by_kind.get(t["kind"], 0) + 1
    accepted = sum(1 for t in real if t["status"] == "completed" and verdict.get(t["id"]) == "aceptada")
    rejected = sum(1 for t in real if verdict.get(t["id"]) == "rechazada")
    unreviewed = sum(1 for t in real if t["status"] == "completed" and verdict.get(t["id"]) is None)
    failures = store.query("SELECT provider, error_class, count(*) n FROM attempts WHERE simulated=0 AND "
                           "COALESCE(started_at,0)>=? AND status!='succeeded' GROUP BY provider, error_class "
                           "ORDER BY n DESC", (since,))
    usage = usage_by_provider(store, since)
    from . import adapters as ad
    commercial = {n for n, x in ad.registry().items() if x.commercial}      # includes claude (previously omitted)
    commercial_in = sum((u.get("input_total") or 0) for p, u in usage.items() if p in commercial)
    marks = ",".join("?" * len(commercial)) or "''"
    def task_commercial_in(tid):
        return store.query(
            f"SELECT COALESCE(sum(json_extract(usage,'$.input_total')),0) s FROM attempts WHERE task_id=? AND "
            f"simulated=0 AND provider IN ({marks})", (tid, *commercial))[0]["s"]

    audit_status = {}
    for audit in audits:
        status = audit["status"]
        audit_status[status] = audit_status.get(status, 0) + 1
    audit_stats = {"total": len(audits), "por_estado": audit_status,
                   "entrada_comercial": sum(task_commercial_in(a["id"]) for a in audits)}
    modes = {}
    for t in real:
        m = modes.setdefault(t["kind"], {"tareas": 0, "aceptadas": 0, "rechazadas": 0, "sin_revisar": 0,
                                         "fallidas": 0, "entrada_comercial": 0})
        m["tareas"] += 1
        v = verdict.get(t["id"])
        if v == "aceptada" and t["status"] == "completed":
            m["aceptadas"] += 1
        elif v == "rechazada":
            m["rechazadas"] += 1
        elif t["status"] == "completed":
            m["sin_revisar"] += 1
        else:
            m["fallidas"] += 1
        m["entrada_comercial"] += task_commercial_in(t["id"])
    return {"dias": days, "tareas_reales": len(real), "por_estado": by_status, "por_tipo": by_kind,
            "aceptadas": accepted, "rechazadas": rejected, "veredictos_por": by_source,
            "sugerencias": __import__("synodia.quality", fromlist=["x"]).suggestions(store, max(days, 30)),
            "calibracion": {"ambos": both, "coinciden": agree}, "completadas_sin_revisar": unreviewed,
            "fallos": failures, "uso": usage, "auditorias_automaticas": audit_stats, "entrada_comercial_total": commercial_in, "por_modo": modes,
            "entrada_comercial_por_aceptada": round(commercial_in / accepted) if accepted else None}


def render(rep: dict) -> str:
    out = [f"# Informe de los últimos {rep['dias']:g} días", "",
           f"- Tareas reales: {rep['tareas_reales']} · por estado {rep['por_estado']} · por tipo {rep['por_tipo']}",
           f"- Aceptadas: {rep['aceptadas']} · rechazadas: {rep['rechazadas']} · completadas sin revisar: "
           f"{rep['completadas_sin_revisar']} (marca con `synodia verdict <tarea> aceptada|rechazada`)",
           f"- Veredictos efectivos: humano {rep['veredictos_por'].get('humano', 0)} · Claude "
           f"{rep['veredictos_por'].get('claude', 0)} · calibración (ambos juzgaron): "
           f"{rep['calibracion']['coinciden']}/{rep['calibracion']['ambos']} coinciden",
           f"- Entrada comercial total: {rep['entrada_comercial_total']:,} tokens · por tarea aceptada: "
           f"{rep['entrada_comercial_por_aceptada'] if rep['entrada_comercial_por_aceptada'] is not None else 'n/d'}",
           ]
    audit_stats = rep.get("auditorias_automaticas", {})
    if audit_stats.get("total"):
        out.append(f"- Auditorías automáticas: {audit_stats['total']} · por estado {audit_stats['por_estado']} "
                   f"· entrada comercial {audit_stats['entrada_comercial']:,} tokens")
    out += ["", "| Proveedor | Intentos | OK | Entrada | Caché | Salida | Razon. | Segundos |",
            "|---|---:|---:|---:|---:|---:|---:|---:|"]
    for p, u in sorted(rep["uso"].items()):
        f = lambda k: "desconocido" if u.get(k) is None else (f"≥{u[k]:,}" if k in u.get("partial_fields", []) else f"{u[k]:,}")
        out.append(f"| {p} | {u['attempts']} | {u['succeeded']} | {f('input_total')} | {f('input_cached')} | "
                   f"{f('output')} | {f('reasoning')} | {u['seconds']} |")
    if rep.get("por_modo"):
        names = {"ask": "consulta", "council": "consilio", "delegate": "delegación", "synthesize": "síntesis",
                 "critique": "crítica"}
        out += ["", "Calidad por modo (veredicto humano o, si falta, de Claude):", "",
                "| Modo | Tareas | Aceptadas | Rechazadas | Sin revisar | Fallidas | Entrada comercial |",
                "|---|---:|---:|---:|---:|---:|---:|"]
        for k, m in sorted(rep["por_modo"].items()):
            out.append(f"| {names.get(k, k)} | {m['tareas']} | {m['aceptadas']} | {m['rechazadas']} | "
                       f"{m['sin_revisar']} | {m['fallidas']} | {m['entrada_comercial']:,} |")
    if rep.get("sugerencias"):
        out += ["", "Sugerencias de enrutamiento (no cambian nada solas; D18):"] + [f"- {x}" for x in rep["sugerencias"]]
    if rep["fallos"]:
        out += ["", "Fallos: " + ", ".join(f"{x['provider']}/{x['error_class']}×{x['n']}" for x in rep["fallos"])]
    return "\n".join(out) + "\n"
