"""Period report: accepted work, usage by provider, and failures. Deterministic, without models.

"Accepted" = completed task that no one marked as rejected (`chorastra verdict <task> rechazada`). The human
verdict is optional; without it, the completed task counts as "completed without review", never as accepted.
In a council judged only per answer (`verdict --intento`), the task is accepted if any answer was.
"""
from __future__ import annotations

import json
import time

from . import messages, term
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
    local_ok = sum(u.get("succeeded", 0) for p, u in usage.items() if p not in commercial)
    paid_ok = sum(u.get("succeeded", 0) for p, u in usage.items() if p in commercial)
    total_ok = local_ok + paid_ok
    local_share_pct = round(local_ok * 100.0 / total_ok, 1) if total_ok else None
    accepted_per_100k = round(accepted * 100_000.0 / commercial_in, 2) if (accepted and commercial_in > 0) else None
    ctx_full_chars = 0
    ctx_sent_chars = 0
    ctx_layered_tasks = 0
    for t in real:
        meta = json.loads(t["meta"] or "{}")
        sh = meta.get("session_history") or {}
        if isinstance(sh.get("completo_chars"), (int, float)) and isinstance(sh.get("chars"), (int, float)):
            ctx_full_chars += int(sh["completo_chars"])
            ctx_sent_chars += int(sh["chars"])
            ctx_layered_tasks += 1
    ctx_saved_chars = max(0, ctx_full_chars - ctx_sent_chars)
    ctx_savings = {
        "tasks": ctx_layered_tasks,
        "full_chars": ctx_full_chars,
        "sent_chars": ctx_sent_chars,
        "saved_chars": ctx_saved_chars,
        "saved_tokens_est": ctx_saved_chars // 4,
    }
    return {"dias": days, "tareas_reales": len(real), "por_estado": by_status, "por_tipo": by_kind,
            "aceptadas": accepted, "rechazadas": rejected, "veredictos_por": by_source,
            "sugerencias": __import__("chorastra.quality", fromlist=["x"]).suggestions(store, max(days, 30)),
            "calibracion": {"ambos": both, "coinciden": agree}, "completadas_sin_revisar": unreviewed,
            "fallos": failures, "uso": usage, "auditorias_automaticas": audit_stats, "entrada_comercial_total": commercial_in, "por_modo": modes,
            "entrada_comercial_por_aceptada": round(commercial_in / accepted) if accepted else None,
            "aceptadas_por_100k": accepted_per_100k,
            "local_ok": local_ok,
            "paid_ok": paid_ok,
            "cuota_local_pct": local_share_pct,
            "ahorro_contexto": ctx_savings}


def _fmt_counts(mapping: dict, empty: str) -> str:
    if not mapping:
        return empty
    return ", ".join(f"{k} {v}" for k, v in sorted(mapping.items()))


def _natural_table_width(headers, rows, *, indent: int = 2, gap: int = 2) -> int:
    ncols = len(headers)
    if ncols == 0:
        return 0
    widths = [term.visible_len(h) for h in headers]
    for r in rows:
        for i in range(min(ncols, len(r))):
            widths[i] = max(widths[i], term.visible_len(r[i]))
    return indent + sum(widths) + gap * (ncols - 1)


def render(rep: dict, cfg=None, *, theme: term.Theme | None = None) -> str:
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    na = t("report_na")
    per_acc = f"{rep['entrada_comercial_por_aceptada']:,}" if rep["entrada_comercial_por_aceptada"] is not None else na

    out = [
        th.header(t("report_title", days=rep["dias"]), t("cli_zero_tokens")),
        "",
        th.section(t("report_section_overview")),
    ]
    out.extend(
        th.kv(
            t("report_label_tasks"),
            t(
                "report_real_tasks",
                count=rep["tareas_reales"],
                by_status=_fmt_counts(rep["por_estado"], na),
                by_kind=_fmt_counts(rep["por_tipo"], na),
            ),
        )
    )
    out.extend(
        th.kv(
            t("report_label_verdicts"),
            t(
                "report_verdicts_line",
                accepted=rep["aceptadas"],
                rejected=rep["rechazadas"],
                unreviewed=rep["completadas_sin_revisar"],
            ),
            value_color="warn" if rep["completadas_sin_revisar"] else "cream",
        )
    )
    if rep["completadas_sin_revisar"]:
        out.extend(th.wrap(t("report_verdicts_hint"), indent=17, color="muted"))
    out.extend(
        th.kv(
            t("report_label_effective"),
            t(
                "report_effective_verdicts",
                human=rep["veredictos_por"].get("humano", 0),
                claude=rep["veredictos_por"].get("claude", 0),
                agree=rep["calibracion"]["coinciden"],
                both=rep["calibracion"]["ambos"],
            ),
            value_color="muted",
        )
    )
    out.extend(
        th.kv(
            t("report_label_paid_in"),
            t("report_commercial_input", total=rep["entrada_comercial_total"], per_accepted=per_acc),
        )
    )
    if rep.get("aceptadas_por_100k") is not None:
        out.extend(
            th.kv(
                t("report_label_efficiency"),
                t("report_efficiency_line", rate=rep["aceptadas_por_100k"]),
            )
        )
    if rep.get("cuota_local_pct") is not None:
        out.extend(
            th.kv(
                t("report_label_local_share"),
                t("report_local_share_line", pct=rep["cuota_local_pct"], local=rep.get("local_ok", 0), paid=rep.get("paid_ok", 0)),
            )
        )
    ctx_sav = rep.get("ahorro_contexto") or {}
    if ctx_sav.get("tasks"):
        out.extend(
            th.kv(
                t("report_label_ctx_saved"),
                t(
                    "report_ctx_saved_line",
                    tokens=ctx_sav["saved_tokens_est"],
                    saved=ctx_sav["saved_chars"],
                    full=ctx_sav["full_chars"],
                    tasks=ctx_sav["tasks"],
                ),
            )
        )
    audit_stats = rep.get("auditorias_automaticas", {})
    if audit_stats.get("total"):
        out.extend(
            th.kv(
                t("report_label_audits"),
                t(
                    "report_auto_audits",
                    total=audit_stats["total"],
                    by_status=_fmt_counts(audit_stats["por_estado"], na),
                    paid=audit_stats["entrada_comercial"],
                ),
            )
        )

    out.extend(["", th.section(t("report_usage_header"))])
    unknown = t("cli_unknown_word")
    if not rep["uso"]:
        out.append(th.item(th.icon("off"), t("report_no_usage"), name_width=1, name_color="muted"))
    else:
        u_headers = [
            t("report_col_provider"),
            t("report_col_attempts"),
            t("report_col_ok"),
            t("report_col_input"),
            t("report_col_cache"),
            t("report_col_output"),
            t("report_col_reasoning"),
            t("report_col_seconds"),
        ]
        u_rows = []
        u_raw = []
        ge = ">=" if not th.unicode_ok else "≥"
        for p, u in sorted(rep["uso"].items()):
            f = lambda k, _u=u: unknown if _u.get(k) is None else (f"{ge}{_u[k]:,}" if k in _u.get("partial_fields", []) else f"{_u[k]:,}")
            vals = (p, str(u["attempts"]), str(u["succeeded"]), f("input_total"), f("input_cached"), f("output"), f("reasoning"), str(u["seconds"]))
            u_raw.append(vals)
            u_rows.append([th.style(vals[0], "cream"), *vals[1:]])
        if _natural_table_width(u_headers, u_rows) <= th.width:
            out.extend(th.table(u_headers, u_rows, aligns=["<", ">", ">", ">", ">", ">", ">", ">"]))
        else:
            for p, att, ok, inp, cache, outp, reas, sec in u_raw:
                detail = t("report_usage_narrow", ok=ok, att=att, inp=inp, cache=cache, out=outp, reas=reas, sec=sec)
                out.extend(th.wrap_item(th.icon("local"), p, detail, name_width=12, detail_color="muted"))

    if rep.get("por_modo"):
        names = {
            "ask": t("kind_ask"),
            "council": t("kind_council"),
            "delegate": t("kind_delegate"),
            "synthesize": t("kind_synthesize"),
            "critique": t("kind_critique"),
        }
        out.extend(["", th.section(t("report_quality_by_mode"))])
        m_headers = [
            t("report_col_mode"),
            t("report_col_tasks"),
            t("report_col_accepted"),
            t("report_col_rejected"),
            t("report_col_unreviewed"),
            t("report_col_failed"),
            t("report_col_paid_in"),
        ]
        m_rows = []
        m_raw = []
        for k, m in sorted(rep["por_modo"].items()):
            label = names.get(k, k)
            m_raw.append((label, m))
            m_rows.append([
                th.style(label, "cream"),
                str(m["tareas"]),
                str(m["aceptadas"]),
                str(m["rechazadas"]),
                str(m["sin_revisar"]),
                str(m["fallidas"]),
                f"{m['entrada_comercial']:,}",
            ])
        if _natural_table_width(m_headers, m_rows) <= th.width:
            out.extend(th.table(m_headers, m_rows, aligns=["<", ">", ">", ">", ">", ">", ">"]))
        else:
            for label, m in m_raw:
                detail = t(
                    "report_mode_narrow",
                    tasks=m["tareas"],
                    acc=m["aceptadas"],
                    rej=m["rechazadas"],
                    unrev=m["sin_revisar"],
                    fail=m["fallidas"],
                    paid=m["entrada_comercial"],
                )
                out.extend(th.wrap_item(th.icon("local"), label, detail, name_width=12, detail_color="muted"))

    if rep.get("sugerencias"):
        out.extend(["", th.section(t("report_suggestions_header"))])
        for x in rep["sugerencias"]:
            out.extend(th.wrap_item(th.icon("warn"), "", x, name_width=0, detail_color="cream"))

    if rep["fallos"]:
        out.extend(["", th.section(t("report_failures_prefix"))])
        mul = "x" if not th.unicode_ok else "×"
        for x in rep["fallos"]:
            out.extend(th.wrap_item(th.icon("error"), x["provider"], f"{x['error_class']} {mul}{x['n']}", name_width=12, detail_color="error"))

    out.append("")
    out.extend(
        th.summary_lines(
            t(
                "report_summary",
                tasks=rep["tareas_reales"],
                accepted=rep["aceptadas"],
                paid=rep["entrada_comercial_total"],
            ),
            color="cream",
        )
    )
    return "\n".join(out)
