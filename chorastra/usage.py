"""Token usage: measure it by mode, estimate it before sending, and trim what adds no value.

Everything here is deterministic and spends no tokens: it reads the local database or builds arguments and prompts.
- `por_modo`: actual input/output/reasoning by mode (ask, council, chat, delegation, critique,
  synthesis) and provider, from `attempts.usage` (what each client reported; never estimated).
- `estimate`: expected cost of a call = measured fixed cost of the client + prompt/4.
- `group_questions`: several questions in a single call (a single fixed cost).
- `claude_lean`: per-call switches so Claude Code does not add what chorastra does not use.
"""
from __future__ import annotations

import json
import statistics
import sys

from . import messages, term

# Per-call variables recognized by the Claude Code CLI (verified in binary 2.1.348). They are
# non-secret switches: guard.child_env lets them pass (KEEP). They do not touch global configuration.
CLAUDE_LEAN_ENV = {"CLAUDE_CODE_DISABLE_CLAUDE_MDS": "1", "CLAUDE_CODE_DISABLE_AUTO_MEMORY": "1",
                   "CLAUDE_CODE_DISABLE_GIT_INSTRUCTIONS": "1", "CLAUDE_CODE_DISABLE_BUNDLED_SKILLS": "1",
                   "CLAUDE_CODE_DISABLE_CLAUDE_API_SKILL": "1",
                   # A subscription writes the cache for one hour at twice the input price, but nothing rereads a
                   # single answer an hour later. Five minutes covers tools and resuming (measured: -36 % reported
                   # cost with 14K tokens of context).
                   "FORCE_PROMPT_CACHING_5M": "1"}


def claude_lean(argv: list, env: dict, system_prompt: str | None = None) -> None:
    """Lightens a tool-less `claude -p` call: no CLAUDE.md, auto memory, git instructions and
    status, or skills; no slash command expansion. With `system_prompt` (opt-in, config
    `claude_system_prompt`) replaces the agent prompt; without it, moves per-machine sections to the message
    (`--exclude-dynamic-system-prompt-sections`) so the base prompt is identical across calls."""
    argv += ["--disable-slash-commands"]
    argv += ["--system-prompt", system_prompt] if system_prompt else ["--exclude-dynamic-system-prompt-sections"]
    env.update(CLAUDE_LEAN_ENV)


# Codex exec per call (verified with `codex debug prompt-input`, 0.177.4, zero tokens): removes subagents,
# plugins and apps, tool suggestions, sleep, and system skills. Keeps shell (exploring the repo
# in council), image viewing, and reasoning. Measured: -18% of prompt without user
# configuration (47.9K -> 39.2K characters) and -30% with it (70.8K -> 49.5K).
CODEX_LEAN_ARGS = ["--disable", "plugins", "--disable", "apps", "--disable", "tool_suggest", "--disable", "sleep_tool",
                   "-c", "agents.enabled=false", "-c", "skills.bundled.enabled=false",
                   "-c", "skills.include_instructions=false"]


# Epoch timestamps from when each client runs in lean mode. Fixed cost is measured
# only with attempts since then: mixing regimes gave ~5.4K for Claude when lean spends ~2.6K.
LEAN_SINCE = {"claude": 1797988953,
              "codex": 1797437235}


def group_questions(questions: list[str]) -> str:
    """A single call for multiple questions: the client's fixed cost is paid once."""
    qs = [q.strip() for q in questions if q and q.strip()]
    if len(qs) < 2:
        return qs[0] if qs else ""
    body = "\n\n".join(f"{i}. {q}" for i, q in enumerate(qs, 1))
    return ("Answer every question separately and in order. Start each answer with the corresponding number "
            "(1., 2., …). Keep the answers separate.\n\n" + body)


def estimate(store, adapter, prompt_chars: int) -> dict:
    """Expected input tokens: measured client fixed cost + prompt/4. Without measurement, fixed remains None
    (never invented); local models have no quota to spend."""
    from .models import fixed_cost
    prompt_tokens = prompt_chars // 4
    if not adapter.commercial:
        return {"provider": adapter.name, "fixed": 0, "fixed_n": None, "prompt": prompt_tokens,
                "total": prompt_tokens, "commercial": False}
    fc = fixed_cost(store, adapter.name)
    fixed = fc["tokens"] if fc else None
    return {"provider": adapter.name, "fixed": fixed, "fixed_n": fc["n"] if fc else 0, "prompt": prompt_tokens,
            "total": None if fixed is None else fixed + prompt_tokens, "commercial": True,
            "regime": fc.get("regime") if fc else None}


def route_cost(store, name: str, cfg=None) -> tuple[float, str]:
    """Router sort key among commercial providers of equal quality: measured fixed cost in thousands of
    tokens (differences under 1K do not outweigh quota). Unmeasured goes behind."""
    from .models import fixed_cost
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    fc = fixed_cost(store, name)
    if not fc:
        return float("inf"), t("router_cost_unmeasured")
    old = t("consumo_est_old_regime") if fc.get("regime") == "anterior" else ""
    return round(fc["tokens"] / 1000), t("router_cost_fixed", tokens=fc["tokens"]) + old


def render_estimate(rows: list[dict], cfg=None) -> str:
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    out = []
    for e in rows:
        if not e["commercial"]:
            out.append(t("consumo_est_local", provider=e["provider"], prompt=e["prompt"]))
        elif e["fixed"] is None:
            out.append(t("consumo_est_unmeasured", provider=e["provider"], prompt=e["prompt"]))
        else:
            old = t("consumo_est_old_regime") if e.get("regime") == "anterior" else ""
            out.append(t("consumo_est_measured", provider=e["provider"], total=e["total"],
                         fixed=e["fixed"], n=e["fixed_n"], old=old, prompt=e["prompt"]))
    paid = [e["total"] for e in rows if e["commercial"] and e["total"] is not None]
    if len(paid) > 1:
        out.append(t("consumo_est_paid_total", total=sum(paid)))
    return "\n".join(out)


def mode_of(kind: str, meta: dict) -> str:
    if meta.get("session"):
        return "chat"
    return {"ask": "consulta", "council": "consilio", "delegate": "delegación", "critique": "crítica",
            "synthesize": "síntesis"}.get(kind, kind)


def por_modo(store, since: float | None = None) -> list[dict]:
    """Actual usage by mode and provider (only real attempts with reported usage)."""
    rows = store.query(
        "SELECT t.kind, t.meta, a.provider, a.prompt_chars, a.usage, a.status FROM attempts a "
        "JOIN tasks t ON t.id=a.task_id WHERE a.simulated=0 AND a.started_at IS NOT NULL"
        + (" AND a.started_at>=?" if since else ""), (since,) if since else ())
    groups: dict[tuple, list] = {}
    for r in rows:
        u = json.loads(r["usage"] or "{}")
        if u.get("input_total") is None:
            continue
        meta = json.loads(r["meta"] or "{}")
        groups.setdefault((mode_of(r["kind"], meta), r["provider"]), []).append((r, u))
    out = []
    for (mode, prov), items in sorted(groups.items()):
        ins = [u["input_total"] for _, u in items]
        outs = [u.get("output") or 0 for _, u in items]
        reas = [u.get("reasoning") or 0 for _, u in items]
        cached = [u.get("input_cached") or 0 for _, u in items]
        prompt = [(r["prompt_chars"] or 0) // 4 for r, _ in items]
        out.append({"mode": mode, "provider": prov, "n": len(items),
                    "input_median": round(statistics.median(ins)), "input_sum": sum(ins),
                    "cached_sum": sum(cached), "prompt_median": round(statistics.median(prompt)),
                    "output_median": round(statistics.median(outs)), "output_sum": sum(outs),
                    "reasoning_sum": sum(reas)})
    return out


def _mode_label(mode: str, cfg=None) -> str:
    key = {
        "consulta": "kind_ask",
        "consilio": "kind_council",
        "delegación": "kind_delegate",
        "crítica": "kind_critique",
        "síntesis": "kind_synthesize",
        "compaction": "compact_title",
    }.get(mode)
    return messages.text(key, cfg) if key else mode


def _natural_table_width(headers, rows, *, indent: int = 2, gap: int = 2) -> int:
    ncols = len(headers)
    if ncols == 0:
        return 0
    widths = [term.visible_len(h) for h in headers]
    for r in rows:
        for i in range(min(ncols, len(r))):
            widths[i] = max(widths[i], term.visible_len(r[i]))
    return indent + sum(widths) + gap * (ncols - 1)


def render_por_modo(rows: list[dict], cfg=None, *, theme: term.Theme | None = None) -> str:
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    lines = [th.section(t("consumo_mode_title"))]
    if not rows:
        lines.append(th.item(th.icon("off"), t("cli_consumo_no_mode_data"), name_width=1, name_color="muted"))
        return "\n".join(lines)
    headers = [
        t("consumo_col_mode"),
        t("consumo_col_provider"),
        "n",
        t("consumo_col_in_med"),
        t("consumo_col_prompt_med"),
        t("consumo_col_in_total"),
        t("consumo_col_cached"),
        t("consumo_col_out_total"),
        t("consumo_col_reasoning"),
    ]
    table_rows = [
        [
            th.style(_mode_label(r["mode"], cfg), "cream"),
            th.style(r["provider"], "cyan"),
            str(r["n"]),
            f"{r['input_median']:,}",
            f"{r['prompt_median']:,}",
            f"{r['input_sum']:,}",
            f"{r['cached_sum']:,}",
            f"{r['output_sum']:,}",
            f"{r['reasoning_sum']:,}",
        ]
        for r in rows
    ]
    if _natural_table_width(headers, table_rows) <= th.width:
        lines.extend(th.table(headers, table_rows, aligns=["<", "<", ">", ">", ">", ">", ">", ">", ">"]))
    else:
        for r in rows:
            head = f"{_mode_label(r['mode'], cfg)}  {th.sym('dot')}  {r['provider']}"
            lines.extend(th.wrap_item(th.icon("local"), head, f"n={r['n']}", name_width=24, detail_color="muted"))
            stats = t(
                "cli_consumo_mode_stats",
                in_med=f"{r['input_median']:,}",
                in_tot=f"{r['input_sum']:,}",
                cached=f"{r['cached_sum']:,}",
                prompt=f"{r['prompt_median']:,}",
                out_tot=f"{r['output_sum']:,}",
                reasoning=f"{r['reasoning_sum']:,}",
            )
            lines.extend(th.wrap(stats, indent=4, color="muted"))
    return "\n".join(lines)


def default_model(name: str, adapter, cfg: dict) -> str:
    """Model used by the provider when no other is requested (config `model_defaults` or the adapter's)."""
    rule = ((cfg.get("model_defaults") or {}).get(name) or {}).get("*")
    return rule or getattr(adapter, "default_model", None) or "elección del cliente"


def por_modelo(store, cfg: dict, registry: dict, since: float | None = None) -> list[dict]:
    """Actual usage by available provider (enabled and present in the registry), with its default
    model. Those without real attempts are still listed, with n=0: available is not the same as measured."""
    from .models import fixed_cost
    from .policy import in_auto
    rows = store.query(
        "SELECT t.kind, t.meta, a.provider, a.model, a.status, a.usage, a.duration_s FROM attempts a "
        "JOIN tasks t ON t.id=a.task_id WHERE a.simulated=0 AND a.started_at IS NOT NULL"
        + (" AND a.started_at>=?" if since else ""), (since,) if since else ())
    out = []
    for name, x in registry.items():
        if x.simulated or ((cfg.get("providers") or {}).get(name) or {}).get("enabled") is False:
            continue
        mine = [r for r in rows if r["provider"] == name]
        used = [(r, json.loads(r["usage"] or "{}")) for r in mine]
        used = [(r, u) for r, u in used if u.get("input_total") is not None]
        modes: dict[str, int] = {}
        for r, _ in used:
            m = mode_of(r["kind"], json.loads(r["meta"] or "{}"))
            modes[m] = modes.get(m, 0) + 1
        med = (lambda xs: round(statistics.median(xs)) if xs else None)
        fc = fixed_cost(store, name) if x.commercial else None
        out.append({
            "provider": name, "model": default_model(name, x, cfg),
            "models_seen": sorted({r["model"] for r in mine if r["model"]}),
            "commercial": x.commercial, "auto": in_auto(cfg, name),
            "attempts": len(mine), "succeeded": sum(r["status"] == "succeeded" for r in mine), "n": len(used),
            "fixed": (fc["tokens"] if fc else None) if x.commercial else 0,
            "fixed_regime": fc.get("regime") if fc else None,
            "input_median": med([u["input_total"] for _, u in used]),
            "output_median": med([u.get("output") or 0 for _, u in used]),
            "input_sum": sum(u["input_total"] for _, u in used),
            "output_sum": sum(u.get("output") or 0 for _, u in used),
            "reasoning_sum": sum(u.get("reasoning") or 0 for _, u in used),
            "seconds_median": med([r["duration_s"] for r in mine if r["duration_s"]]),
            "modes": modes})
    return out


def render_por_modelo(rows: list[dict], cfg=None, *, theme: term.Theme | None = None) -> str:
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    dash = th.sym("minus")
    fmt = (lambda v: dash if v is None else f"{v:,}")
    lines = [th.section(t("consumo_model_title"))]
    headers = [
        t("consumo_col_provider"),
        t("consumo_col_model"),
        t("consumo_col_type"),
        "auto",
        t("consumo_col_ok"),
        t("consumo_col_fixed"),
        t("consumo_col_in_med"),
        t("consumo_col_out_med"),
        t("consumo_col_in_total"),
        t("consumo_col_out_total"),
        t("consumo_col_sec_med"),
    ]
    table_rows = []
    mode_notes = []
    for r in rows:
        modes = ", ".join(f"{_mode_label(m, cfg)} {k}" for m, k in sorted(r["modes"].items(), key=lambda kv: -kv[1])) or t("consumo_no_data")
        model_label = t("cli_model_client_choice") if r["model"] == "elección del cliente" else r["model"]
        kind_label = t("consumo_type_paid") if r["commercial"] else t("consumo_type_local")
        auto_label = t("classic_yes_lower") if r["auto"] else t("classic_no_lower")
        fixed_str = fmt(r["fixed"]) + ("*" if r.get("fixed_regime") == "anterior" else "")
        table_rows.append([
            th.style(r["provider"], "cream"),
            th.style(model_label, "muted"),
            kind_label,
            auto_label,
            f"{r['succeeded']}/{r['attempts']}",
            fixed_str,
            fmt(r["input_median"]),
            fmt(r["output_median"]),
            f"{r['input_sum']:,}",
            f"{r['output_sum']:,}",
            fmt(r["seconds_median"]),
        ])
        mode_notes.append((r["provider"], modes, r["attempts"]))

    if _natural_table_width(headers, table_rows) <= th.width:
        lines.extend(th.table(headers, table_rows, aligns=["<", "<", "<", "<", ">", ">", ">", ">", ">", ">", ">"]))
        for prov, modes, attempts in mode_notes:
            if attempts:
                lines.extend(th.wrap(f"{prov}: {modes}", indent=4, color="muted"))
    else:
        for r in rows:
            modes = ", ".join(f"{_mode_label(m, cfg)} {k}" for m, k in sorted(r["modes"].items(), key=lambda kv: -kv[1])) or t("consumo_no_data")
            model_label = t("cli_model_client_choice") if r["model"] == "elección del cliente" else r["model"]
            kind_label = t("consumo_type_paid") if r["commercial"] else t("consumo_type_local")
            auto_label = t("cli_consumo_auto_yes") if r["auto"] else t("cli_consumo_auto_no")
            fixed_str = fmt(r["fixed"]) + ("*" if r.get("fixed_regime") == "anterior" else "")
            icon = th.icon("paid") if r["commercial"] else th.icon("local")
            if r["attempts"] == 0:
                icon = th.icon("off")
            meta = f"{model_label} {th.sym('dot')} {kind_label} {th.sym('dot')} {auto_label}"
            lines.extend(th.wrap_item(icon, r["provider"], meta, name_width=12, detail_color="muted"))
            if r["attempts"]:
                stats = t(
                    "cli_consumo_model_stats",
                    ok=r["succeeded"],
                    total=r["attempts"],
                    fixed=fixed_str,
                    in_med=fmt(r["input_median"]),
                    in_tot=f"{r['input_sum']:,}",
                    out_med=fmt(r["output_median"]),
                    out_tot=f"{r['output_sum']:,}",
                    sec=fmt(r["seconds_median"]),
                )
                lines.extend(th.wrap(stats, indent=4, color="cream"))
                lines.extend(th.wrap(f"{t('consumo_col_modes')}: {modes}", indent=4, color="muted"))
            else:
                lines.extend(th.wrap(modes, indent=4, color="faint"))
    if any(r.get("fixed_regime") == "anterior" for r in rows):
        lines.append("")
        lines.extend(th.wrap(t("consumo_old_footnote"), indent=2, color="muted"))
    return "\n".join(lines)


def render_consumo(
    model_rows: list[dict],
    mode_rows: list[dict],
    cfg=None,
    *,
    by: str | None = None,
    theme: term.Theme | None = None,
) -> str:
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    parts = [th.header(t("cli_consumo_title"), t("cli_zero_tokens")), ""]
    if by != "modo":
        parts.append(render_por_modelo(model_rows, cfg, theme=th))
    if by != "modelo":
        if by != "modo":
            parts.append("")
        parts.append(render_por_modo(mode_rows, cfg, theme=th))
    calls = sum(r["n"] for r in mode_rows) if by != "modelo" else sum(r["attempts"] for r in model_rows)
    n_models = len(model_rows) if by != "modo" else len({r["provider"] for r in mode_rows})
    parts.append("")
    parts.extend(th.summary_lines(t("cli_consumo_summary", models=n_models, calls=calls), color="cream"))
    return "\n".join(parts)


def cmd(a):
    """`chorastra consumo [--por modo|modelo] [--dias N] [--json]`: zero tokens. Without --por, text shows both
    tables and JSON remains the list by mode."""
    import time
    from . import adapters as ad
    from .cli import ctx
    _, store, cfg = ctx()
    since = time.time() - a.days * 86400 if a.days else None
    by = getattr(a, "by", None)
    model_rows = por_modelo(store, cfg, ad.registry(cfg), since) if by != "modo" else []
    mode_rows = por_modo(store, since) if by != "modelo" else []
    if a.json:
        print(json.dumps(model_rows if by == "modelo" else mode_rows, ensure_ascii=False, indent=2))
    else:
        print(render_consumo(model_rows, mode_rows, cfg, by=by, theme=term.current()))
    return 0


CONTEXT_PARTS = ("instructions", "memory", "knowledge", "history", "files")


def render_breakdown(breakdown: list[dict], cfg=None, *, theme: term.Theme | None = None) -> str:
    """Render deterministic token breakdown by context part for `ask --estimate`."""
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    lines = [
        th.header(t("cli_estimate_title"), t("cli_zero_tokens")),
        "",
        th.section(t("consumo_breakdown_title")),
    ]
    shown = [row for row in breakdown if row.get("chars", 0) > 0 or row.get("excluded")]
    if not shown:
        lines.append(th.item(th.icon("off"), t("consumo_breakdown_empty"), name_width=1, name_color="muted"))
        return "\n".join(lines)
    total_chars = sum(int(r.get("chars") or 0) for r in shown if not r.get("excluded"))
    total_tokens = sum(
        int(r.get("tokens") if r.get("tokens") is not None else int(r.get("chars") or 0) // 4)
        for r in shown if not r.get("excluded")
    )
    bar_w = 10 if th.unicode_ok else 11
    for row in shown:
        key = row["key"]
        label = t(f"ctx_part_{key}")
        if row.get("excluded"):
            bar = th.prop_bar(0, 1, cells=8)
            lines.extend(th.wrap_item(th.icon("off"), bar, t("consumo_breakdown_excluded", label=label),
                                      name_width=bar_w, detail_color="muted"))
        else:
            chars = int(row.get("chars") or 0)
            tokens = int(row.get("tokens") if row.get("tokens") is not None else chars // 4)
            bar = th.prop_bar(chars, max(total_chars, 1), cells=8)
            lines.extend(th.wrap_item(th.icon("local"), bar,
                                      t("consumo_breakdown_row", label=label, tokens=tokens, chars=chars),
                                      name_width=bar_w, detail_color="cream"))
    lines.append("")
    lines.extend(th.wrap(t("cli_estimate_total_ctx", tokens=f"{total_tokens:,}", chars=f"{total_chars:,}"),
                         indent=2, color="brass"))
    lines.extend(th.wrap(t("consumo_breakdown_hint"), indent=2, color="muted"))
    return "\n".join(lines)


def preview(a, store, adapters, prompt: str, cfg=None, *, breakdown: list[dict] | None = None) -> bool:
    """Shows the expected cost (and breakdown on `--estimate`) before sending. Returns True if estimate-only."""
    th = term.current(sys.stderr)
    est_only = bool(getattr(a, "estimate_only", False))
    detail = "; ".join(render_estimate([estimate(store, x, len(prompt)) for x in adapters
                                        if not x.simulated], cfg).splitlines())
    if est_only and breakdown is not None:
        print(render_breakdown(breakdown, cfg, theme=th), file=sys.stderr)
        if detail:
            print("", file=sys.stderr)
    if getattr(a, "quiet", False) and not any(x.commercial for x in adapters):
        detail = ""                             # nothing to warn about: local answers cost no quota
    if detail:
        msg = messages.text("consumo_preview_prefix", cfg, detail=detail)
        out_lines = th.summary_lines(msg, color="cream") if est_only else th.wrap(msg, indent=2, color="muted")
        for line in out_lines:
            print(line, file=sys.stderr)
    return est_only
