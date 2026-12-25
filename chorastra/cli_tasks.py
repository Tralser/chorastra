"""Task inspection, listing, verdict, cancel, reassign, delegate, and context commands."""
from __future__ import annotations

import json
import sys
from pathlib import Path

from . import adapters as ad
from . import term
from .cli_common import (
    _date_ts,
    ctx,
    find_terms,
    pick_model,
    pre_send_checks,
    resolve_adapters,
    start_local,
)
from .messages import text as msg_text
from .policy import PolicyError, admit, check_vision, is_credential_path


_STATUS_MSG_KEYS: dict[str, str] = {
    "cancelled": "cli_status_cancelled",
    "completed": "cli_status_completed",
    "failed": "cli_status_failed",
    "interrupted": "cli_status_interrupted",
    "partial": "cli_status_partial",
    "queued": "cli_status_queued",
    "rate_limited": "cli_status_rate_limited",
    "running": "cli_status_running",
    "succeeded": "cli_status_succeeded",
    "timeout": "cli_status_timeout",
    "waiting_quota": "cli_status_waiting_quota",
}


def status_label(status: str | None, cfg=None) -> str:
    """Return a localized human-readable label for a task or attempt status."""
    raw = (status or "").strip()
    key = _STATUS_MSG_KEYS.get(raw.lower())
    return msg_text(key, cfg) if key else raw


def _localize_provider_statuses(spec: str, cfg=None) -> str:
    out: list[str] = []
    for tok in (spec or "").split():
        if ":" in tok:
            prov, st = tok.rsplit(":", 1)
            out.append(f"{prov}:{status_label(st, cfg)}")
        else:
            out.append(tok)
    return " ".join(out)


def _format_usage_line(u: dict, cfg, th: term.Theme) -> str:
    parts: list[str] = []
    if u.get("input_total") is not None:
        in_str = msg_text("cli_show_usage_in", cfg, total=f"{u['input_total']:,}")
        if u.get("input_cached"):
            cached_str = msg_text("cli_show_usage_cached", cfg, cached=f"{u['input_cached']:,}")
            in_str += f" ({cached_str})"
        parts.append(in_str)
    if u.get("output") is not None:
        parts.append(msg_text("cli_show_usage_out", cfg, output=f"{u['output']:,}"))
    if u.get("reasoning"):
        parts.append(msg_text("cli_show_usage_reasoning", cfg, reasoning=f"{u['reasoning']:,}"))
    if u.get("models_used"):
        models_val = ", ".join(u["models_used"]) if isinstance(u["models_used"], list) else str(u["models_used"])
        parts.append(models_val)
    return f" {th.sym('dot')} ".join(parts)


def render_task(task: dict, attempts: list[dict], cfg=None, *, theme: term.Theme | None = None,
                compact: bool = False) -> str:
    """Render a task and all its attempts in Planetarium style without truncating useful content.

    `compact` leaves out what a conversation already shows: the task id, the question, and the totals.
    """
    from .models import display_name
    th = term.current() if theme is None else theme
    lines = [] if compact else [th.header(task["id"], status_label(task["status"], cfg)), ""]
    if task.get("objective") and not compact:
        lines.extend(th.wrap(task["objective"], indent=2, color="cream"))

    succeeded = 0
    for x in attempts:
        if x["status"] == "succeeded":
            succeeded += 1
        lines.append("")
        u = json.loads(x["usage"] or "{}")
        sim = msg_text("cli_simulated_tag", cfg) if x["simulated"] else ""
        label = display_name(x["provider"])
        icon = th.status_icon(x["status"])
        if x["status"] == "succeeded" and x["provider"] in ("codex", "claude", "agy", "agy-claude"):
            icon = th.icon("paid")
        meta_bits = [] if compact and x["status"] == "succeeded" else [status_label(x["status"], cfg)]
        if x.get("duration_s") is not None:
            meta_bits.append(f"{float(x['duration_s']):.1f} s")
        if x.get("model"):
            meta_bits.append(str(x["model"]))
        if x.get("native_id") and not compact:
            meta_bits.append(msg_text("cli_show_native_id", cfg, native_id=x["native_id"]))
        detail = f" {th.sym('dot')} ".join(meta_bits)
        lines.extend(th.wrap_item(icon, f"{label}{sim}", detail, name_width=12, detail_color=th.status_tone(x["status"])))
        if u:
            usage_str = _format_usage_line(u, cfg, th)
            if usage_str:
                lines.extend(th.wrap(usage_str, indent=4, color="muted"))
        if x.get("output"):
            from .memory import strip_memory_lines
            cleaned = strip_memory_lines(x["output"])
            if cleaned:
                lines.append("")
                lines.append(th.markdown(cleaned, indent=2))
        else:
            hint = _attempt_error_hint(task["id"], x["provider"], x.get("error_class"), x.get("error") or "", cfg)
            detail = hint or f"[{x['error_class']}] {x['error'] or ''}".strip()
            lines.extend(th.wrap(detail, indent=4, color="warn" if hint else "error"))

    if attempts and not compact:
        lines.append("")
        tone = "cyan" if succeeded == len(attempts) else ("warn" if succeeded else "error")
        lines.extend(
            th.summary_lines(
                msg_text("cli_show_summary", cfg, succeeded=succeeded, total=len(attempts)),
                color=tone,
            )
        )
    return "\n".join(lines)


def _attempt_error_hint(task_id: str, provider: str, error_class: str | None, error_text: str, cfg) -> str | None:
    """Return a localized actionable hint for common failure classes."""
    low = (error_text or "").lower()
    if error_class == "auth":
        from .models import display_name
        from .provider_setup import CLIENTS
        key = "agy" if provider == "agy-claude" else provider
        login_cmd = CLIENTS.get(key, (None, f"{provider} login", None))[1]
        return msg_text("cli_hint_auth", cfg, cmd=login_cmd, provider=display_name(provider))
    if error_class == "no_plan":
        from .models import display_name
        return msg_text("cli_hint_no_plan", cfg, provider=display_name(provider))
    if error_class == "rate_limited":
        return msg_text("cli_hint_rate_limited", cfg, task=task_id)
    if error_class == "unavailable" and provider not in ("claude", "codex", "agy", "agy-claude"):
        models = (cfg or {}).get("local_models") or []
        if provider == "ollama" or any(m.get("name") == provider and m.get("style") == "ollama" for m in models):
            return msg_text("cli_hint_ollama", cfg)
        return msg_text("cli_hint_unavailable", cfg)
    if any(tok in low for tok in ("enotfound", "getaddrinfo", "nameresolutionerror", "eai_again", "network error", "connection refused")):
        return msg_text("cli_hint_network", cfg)
    return None


def show(task, attempts, as_json=False, *, cfg=None, theme: term.Theme | None = None, compact: bool = False):
    if as_json:
        print(json.dumps({"task": task, "attempts": attempts}, ensure_ascii=False, indent=2, default=str))
        return
    print(render_task(task, attempts, cfg, theme=theme, compact=compact))


def cmd_context(a):
    """Preview the context package. Pure tool: calls no model."""
    from .context import select
    _, _, cfg = ctx()
    spec = getattr(a, "find_opt", None) or a.find
    if not spec:
        raise PolicyError(msg_text("cli_context_err_missing_find", cfg))
    repo = Path(a.repo or ".").resolve()
    sel = select(repo, find_terms(spec, a.question or "", repo), a.budget or cfg["context_char_budget"])
    if a.json:
        print(json.dumps(sel, ensure_ascii=False, indent=2))
        return
    th = term.current()
    out = [
        th.header(msg_text("cli_context_title", cfg), msg_text("cli_zero_tokens", cfg)),
        "",
        *th.wrap(msg_text("cli_context_header", cfg, chars=sel["chars"], budget=sel["budget"], terms=sel["terms"]), indent=2, color="muted"),
    ]
    if sel["chosen"]:
        out.extend(["", th.section(msg_text("cli_context_chosen_section", cfg))])
        for c in sel["chosen"]:
            detail = f"{c['label']} {th.sym('dot')} {','.join(c['terms'])}"
            out.extend(th.wrap_item(th.icon("local"), c["spec"], detail, name_width=24, name_color="cyan", detail_color="muted"))
    if sel["omitted"]:
        out.extend(["", th.section(msg_text("cli_context_omitted_section", cfg))])
        omitted_tag = msg_text("cli_omitted_tag", cfg)
        for c in sel["omitted"]:
            detail = f"{c['label']} {th.sym('dot')} {omitted_tag}"
            out.extend(th.wrap_item(th.icon("off"), c["spec"], detail, name_width=24, name_color="muted", detail_color="faint"))
    print("\n".join(out))


def cmd_show(a):
    _, store, cfg = ctx()
    t, att = store.task(a.task)
    if not t:
        raise PolicyError(msg_text("cli_err_task_not_found", cfg, task=a.task))
    show(t, att, a.json, cfg=cfg)


def render_sessions(rows: list[dict], cfg=None, *, theme: term.Theme | None = None) -> str:
    th = term.current() if theme is None else theme
    out = [th.header(msg_text("cli_sessions_title", cfg), str(len(rows))), ""]
    if not rows:
        out.append(th.item(th.icon("off"), msg_text("cli_sessions_empty", cfg), name_width=1, name_color="muted"))
        return "\n".join(out)
    for r in rows:
        where = f"{r['project']}/{r['session']}"
        turns = msg_text("cli_sessions_turns", cfg, count=r["n"])
        title = " ".join((r.get("title") or "").split())
        detail = f"{turns} {th.sym('dot')} {title}" if title else turns
        out.extend(th.wrap_item(th.icon("local"), where, detail, name_width=22, name_color="brass", detail_color="cream"))
    out.append("")
    out.extend(th.summary_lines(f"{len(rows)} {msg_text('cli_sessions_title', cfg)}", color="cream"))
    return "\n".join(out)


def cmd_sessions(a):
    from .sessions import listing
    _, store, cfg = ctx()
    print(render_sessions(listing(store), cfg, theme=term.current()))


def render_list(rows: list[dict], cfg=None, *, pending: bool = False, theme: term.Theme | None = None) -> str:
    """Render recent tasks (or pending verdicts) in Planetarium style without hiding text at 80 cols."""
    th = term.current() if theme is None else theme
    title = msg_text("cli_list_pending_title" if pending else "cli_list_title", cfg)
    count_key = "cli_list_count_one" if len(rows) == 1 else "cli_list_count_other"
    lines = [th.header(title, msg_text(count_key, cfg, count=len(rows))), ""]
    if not rows:
        empty_key = "cli_list_pending_empty" if pending else "cli_list_empty"
        lines.append(th.item(th.icon("off"), msg_text(empty_key, cfg), name_width=1, name_color="muted"))
        return "\n".join(lines)

    for t in rows:
        icon = th.status_icon(t["status"])
        tone = th.status_tone(t["status"])
        st_lbl = status_label(t["status"], cfg)
        provs = _localize_provider_statuses((t.get("s") or "").strip(), cfg)
        meta = f"{st_lbl}  {th.sym('dot')}  {provs}" if provs else st_lbl
        obj = " ".join((t.get("objective") or "").split())
        # On wide terminals (>= 108 cols), place short objectives inline if the whole row fits without clipping.
        inline_candidate = f"  {icon} {t['id']}  {meta}  {th.sym('dot')}  {obj}"
        if th.width >= 108 and obj and term.visible_len(inline_candidate) <= th.width:
            lines.append(
                f"  {icon} {th.style(t['id'], 'brass', bold=True)}  "
                f"{th.style(st_lbl, tone)}"
                + (f"{th.dot()}{th.style(provs, 'muted')}" if provs else "")
                + f"{th.dot()}{th.style(obj, 'cream')}"
            )
        else:
            lines.extend(th.wrap_item(icon, t["id"], meta, name_width=14, name_color="brass", detail_color=tone))
            if obj:
                lines.extend(th.wrap(obj, indent=4, color="cream"))

    lines.append("")
    summary = msg_text(count_key, cfg, count=len(rows))
    if pending:
        summary += f"  {th.sym('dot')}  {msg_text('cli_list_pending_hint', cfg)}"
    lines.extend(th.summary_lines(summary, color="cream"))
    return "\n".join(lines)


def cmd_list(a):
    _, store, cfg = ctx()
    cond, args = [], []
    if a.pending:
        cond.append("t.status IN ('completed','partial') AND json_extract(t.meta,'$.verdict') IS NULL "
                    "AND json_extract(t.meta,'$.attempt_verdicts') IS NULL")    # council judged per answer
    if a.since:
        cond.append("t.created_at >= ?"); args.append(_date_ts(a.since))
    where = ("WHERE " + " AND ".join(cond) + " ") if cond else ""
    rows = store.query("SELECT t.id, t.status, t.objective, group_concat(a.provider||':'||a.status, ' ') s "
                       f"FROM tasks t JOIN attempts a ON a.task_id=t.id {where}GROUP BY t.id "
                       "ORDER BY t.created_at DESC LIMIT ?", (*args, a.n))
    print(render_list(rows, cfg, pending=a.pending, theme=term.current()))


def cmd_cancel(a):
    _, store, cfg = ctx()
    th = term.current()
    ok = store.request_cancel(a.task)
    msg = msg_text("cli_cancel_requested", cfg) if ok else msg_text("cli_task_missing", cfg)
    print("\n".join([
        th.header(msg_text("cli_cancel_title", cfg), a.task),
        "",
        *th.summary_lines(msg, color="cyan" if ok else "warn"),
    ]))
    return 0 if ok else 2


def cmd_reconcile(a):
    from .runner import pid_alive, process_started
    _, store, cfg = ctx()
    th = term.current()
    fixed = store.reconcile(pid_alive, process_started)
    msg = msg_text("cli_reconciled", cfg, count=len(fixed), items=", ".join(fixed) or "-")
    print("\n".join([
        th.header(msg_text("cli_reconcile_title", cfg), msg_text("cli_zero_tokens", cfg)),
        "",
        *th.summary_lines(msg, color="warn" if fixed else "cyan"),
    ]))


def cmd_reassign(a):
    """Reassign a failed or quota-limited attempt to another relevant authorized provider with the same prompt."""
    home, store, cfg = ctx()
    from .guard import check_nesting
    check_nesting(store)
    t, att = store.task(a.task)
    if not t:
        raise PolicyError(msg_text("cli_err_task_not_found", cfg, task=a.task))
    meta = json.loads(t["meta"])
    if "prompt" not in meta:
        raise PolicyError(msg_text("cli_err_task_no_prompt", cfg))
    (adapter,) = resolve_adapters([a.to], ad.registry(cfg))
    imgs = meta.get("images") or []      # re-sent from their path; the adapter checks the hash
    check_vision(adapter, len(imgs))
    if not adapter.simulated:
        admit(cfg, adapter, meta.get("data", "personal"), len(imgs))
        pre_send_checks(store, cfg, adapter, a.use_reserve, allow_self=getattr(a, "allow_self", False))
    pending = [x for x in att if x["id"] == a.attempt] if a.attempt else \
              [x for x in att if x["status"] not in ("succeeded",) and not x["superseded_by"]]
    if len(pending) != 1:
        raise PolicyError(msg_text("cli_err_choose_attempt", cfg, count=len(pending)))
    try:
        a.model, _ = pick_model(cfg, adapter, t["kind"], a.model, meta.get("effort"))
        _, new = store.supersede(pending[0]["id"], adapter.name, a.model, adapter.simulated)
    except (LookupError, ValueError) as e:
        raise PolicyError(str(e))
    print(msg_text("cli_reassigned_line", cfg, old=pending[0]["id"], provider=pending[0]["provider"],
                   status=pending[0]["status"], new=new, to=adapter.name,
                   kept=sum(x["status"] == "succeeded" for x in att)), file=sys.stderr)
    from .runner import run_attempt
    from . import cli as _cli
    _cli._run_with_progress(
        lambda: run_attempt(store, t["id"], new, adapter, meta["prompt"], a.model, home / "runs" / new,
                            a.timeout or cfg["timeout_s"], opts={"images": imgs, "effort": meta.get("effort")}),
        [adapter.name],
        home / "runs",
        [new],
        cfg,
        enabled=not a.json,
        non_streaming=not ad.supports_streaming(adapter),
    )
    t, att = store.task(t["id"])
    show(t, att, a.json, cfg=cfg)
    return 0 if t["status"] == "completed" else 3


def cmd_delegate(a):
    from .delegate import delegate
    home, store, cfg = ctx()
    from .guard import check_nesting
    check_nesting(store)
    if a.provider == "auto":         # local first, ranked by measured delegation quality
        from .router import route
        (adapter,), why = route(store, cfg, ad.registry(cfg), a.data, n=1, prefer="local", kind="delegate",
                                chars=len(a.instruction))
        print(msg_text("cli_routed", cfg, reasons="; ".join(why)), file=sys.stderr)
    else:
        (adapter,) = resolve_adapters([a.provider], ad.registry(cfg))
    if not adapter.simulated:
        admit(cfg, adapter, a.data)
        pre_send_checks(store, cfg, adapter, a.use_reserve, allow_self=getattr(a, "allow_self", False))
    hint = ""
    if a.test_hint:   # relative to target repo (like --file); if missing there, relative to current directory
        hp = Path(a.repo) / a.test_hint
        hp = hp if hp.exists() else Path(a.test_hint)
        if is_credential_path(hp):
            raise PolicyError(msg_text("sec_credential_file_rejected", cfg, name=hp.name))
        if not hp.is_file():
            raise PolicyError(msg_text("err_not_file", cfg, path=hp))
        try:
            hint = hp.read_text(encoding="utf-8")
        except UnicodeDecodeError as e:
            raise PolicyError(msg_text("err_not_utf8", cfg, name=hp.name)) from e
    from .runner import run_task
    served = start_local([adapter], cfg)
    try:
        eff = a.effort or (cfg.get("context_effort", "low") if adapter.commercial else None)
        model, src = pick_model(cfg, adapter, "delegate", a.model, eff)
        if adapter.commercial:
            print(msg_text("cli_model_chosen", cfg, provider=adapter.name,
                           model=model or msg_text("cli_model_client_choice", cfg), source=src), file=sys.stderr)
        tid = delegate(store, adapter, Path(a.repo), a.file, a.function, a.instruction, a.tests, home / "runs",
                       base=a.base, test_hint=hint, max_attempts=a.max_attempts, model=model, effort=eff)
    except (RuntimeError, LookupError) as e:
        raise PolicyError(str(e))
    finally:
        for s in served:
            s.close()
    t, att = store.task(tid)
    meta = json.loads(t["meta"])
    th = term.current()
    out = [
        th.header(f"{msg_text('cli_delegate_title', cfg)} {th.sym('dot')} {tid}", status_label(t["status"], cfg)),
        "",
    ]
    if meta.get("worktree"):
        out.extend(th.kv("worktree", str(meta.get("worktree")), label_width=10, value_color="muted"))
    for x in att:
        u = json.loads(x["usage"] or "{}")
        usage_s = _format_usage_line(u, cfg, th)
        bits = [status_label(x["status"], cfg)]
        if x.get("duration_s") is not None:
            bits.append(f"{x['duration_s']}s")
        if usage_s:
            bits.append(usage_s)
        detail = f" {th.sym('dot')} ".join(bits)
        out.extend(th.wrap_item(th.status_icon(x["status"]), x["provider"], detail, name_width=12, detail_color=th.status_tone(x["status"])))
    if meta.get("diff"):
        out.append("")
        out.append(meta["diff"])
    elif meta.get("last_error"):
        out.append("")
        out.extend(th.wrap(meta["last_error"][-800:], indent=2, color="error"))
    print("\n".join(out))
    return 0 if t["status"] == "completed" else 3


def cmd_verdict(a):
    """Verdict on a task, from a human or Claude. Stored separately; the human verdict takes precedence if
    present. Claude's verdict requires a note so judgments from Chorastra's builder remain auditable."""
    home, store, cfg = ctx()
    th = term.current()
    t, _ = store.task(a.task)
    if not t:
        raise PolicyError(msg_text("cli_err_task_not_found", cfg, task=a.task))
    if a.by == "claude" and not (a.note or "").strip():
        raise PolicyError(msg_text("cli_err_claude_verdict_note", cfg))
    meta = json.loads(t["meta"] or "{}")
    if a.attempt:                    # verdict for a specific answer within a council
        if not any(x["id"] == a.attempt for x in store.task(a.task)[1]):
            raise PolicyError(msg_text("cli_err_attempt_not_in_task", cfg, attempt=a.attempt, task=a.task))
        av = meta.get("attempt_verdicts") or {}
        prev = av.get(a.attempt) or {}
        if a.by == "claude" and prev.get("by") == "humano":
            print("\n".join([
                th.header(msg_text("cli_verdict_title", cfg), a.task),
                "",
                *th.summary_lines(msg_text("cli_human_verdict_kept", cfg, attempt=a.attempt, value=prev["value"]), color="warn"),
            ]))
            return
        av[a.attempt] = {"value": a.value, "by": a.by, "note": a.note}
        store.set_meta(a.task, "attempt.verdict", attempt_verdicts=av)
        print("\n".join([
            th.header(msg_text("cli_verdict_title", cfg), a.task),
            "",
            *th.summary_lines(f"{a.task}/{a.attempt}: {a.value} ({a.by})", color="cyan"),
        ]))
        return
    human = a.value if a.by == "humano" else meta.get("verdict_humano")
    effective, by = (human, "humano") if human else (a.value, "claude")
    store.set_meta(a.task, "task.verdict", **{f"verdict_{a.by}": a.value, f"verdict_{a.by}_note": a.note,
                                              "verdict": effective, "verdict_by": by})
    if effective == "aceptada":
        from .brief_cli import al_terminar
        al_terminar(store, home, a.task)
    msg = (msg_text("cli_verdict_saved", cfg, task=a.task, value=a.value, by=a.by) if by == a.by
           else msg_text("cli_verdict_human_kept", cfg, task=a.task, value=a.value, by=a.by, effective=effective))
    print("\n".join([
        th.header(msg_text("cli_verdict_title", cfg), a.task),
        "",
        *th.summary_lines(msg, color="cyan" if by == a.by else "warn"),
    ]))


def cmd_dismiss(a):
    """Mark a failure as already resolved elsewhere so it no longer appears as reassignable. Not a quality verdict."""
    _, store, cfg = ctx()
    t, _ = store.task(a.task)
    if not t:
        raise PolicyError(msg_text("cli_err_task_not_found", cfg, task=a.task))
    if t["status"] not in ("failed", "partial", "waiting_quota"):
        raise PolicyError(msg_text("cli_err_dismiss_status", cfg))
    store.set_meta(a.task, "task.dismissed", dismissed=a.reason)
    th = term.current()
    print("\n".join([
        th.header(msg_text("cli_dismiss_title", cfg), a.task),
        "",
        *th.summary_lines(msg_text("cli_task_dismissed", cfg, task=a.task, reason=a.reason), color="cyan"),
    ]))
