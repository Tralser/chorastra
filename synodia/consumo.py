"""Token usage (D25): measure it by mode, estimate it before sending, and trim what adds no value.

Everything here is deterministic and spends no tokens: it reads the local database or builds arguments and prompts.
- `por_modo`: actual input/output/reasoning by mode (ask, council, chat, delegation, critique,
  synthesis) and provider, from `attempts.usage` (what each client reported; never estimated).
- `estimate`: expected cost of a call = measured fixed cost of the client (D23) + prompt/4.
- `group_questions`: several questions in a single call (a single fixed cost).
- `claude_lean`: per-call switches so Claude Code does not add what synodia does not use.
"""
from __future__ import annotations

import json
import statistics
import sys

from . import messages

# Per-call variables recognized by the Claude Code CLI (verified in binary 2.1.348). They are
# non-secret switches: guard.child_env lets them pass (KEEP). They do not touch global configuration.
CLAUDE_LEAN_ENV = {"CLAUDE_CODE_DISABLE_CLAUDE_MDS": "1", "CLAUDE_CODE_DISABLE_AUTO_MEMORY": "1",
                   "CLAUDE_CODE_DISABLE_GIT_INSTRUCTIONS": "1", "CLAUDE_CODE_DISABLE_BUNDLED_SKILLS": "1",
                   "CLAUDE_CODE_DISABLE_CLAUDE_API_SKILL": "1"}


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
# in council), image viewing (D26), and reasoning. Measured: -18% of prompt without user
# configuration (47.9K -> 39.2K characters) and -30% with it (70.8K -> 49.5K).
CODEX_LEAN_ARGS = ["--disable", "plugins", "--disable", "apps", "--disable", "tool_suggest", "--disable", "sleep_tool",
                   "-c", "agents.enabled=false", "-c", "skills.bundled.enabled=false",
                   "-c", "skills.include_instructions=false"]


# Since when each client runs in lean mode (date of the commit that enabled it, epoch). Fixed cost is
# measured only with attempts since then: mixing regimes gave ~5.4K for Claude when lean spends ~2.6K.
LEAN_SINCE = {"claude": 1797403533,   # 8daa4aa, 16-12-2026 03:45
              "codex": 1797437235}    # 2017df5, 16-12-2026 13:07


def group_questions(questions: list[str]) -> str:
    """A single call for multiple questions: the client's fixed cost is paid once (D23)."""
    qs = [q.strip() for q in questions if q and q.strip()]
    if len(qs) < 2:
        return qs[0] if qs else ""
    body = "\n\n".join(f"{i}. {q}" for i, q in enumerate(qs, 1))
    return ("Responde cada pregunta por separado, en orden, encabezando cada respuesta con su número "
            "(1., 2., …). No mezcles las respuestas.\n\n" + body)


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


def route_cost(store, name: str) -> tuple[float, str]:
    """Router sort key among commercial providers of equal quality: measured fixed cost in thousands of
    tokens (differences under 1K do not outweigh quota). Unmeasured goes behind."""
    from .models import fixed_cost
    fc = fixed_cost(store, name)
    if not fc:
        return float("inf"), "coste fijo sin medir"
    old = " (antes del modo liviano)" if fc.get("regime") == "anterior" else ""
    return round(fc["tokens"] / 1000), f"coste fijo ~{fc['tokens']:,} tokens/llamada{old}"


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
    }.get(mode)
    return messages.text(key, cfg) if key else mode


def render_por_modo(rows: list[dict], cfg=None) -> str:
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    head = (f"{t('consumo_col_mode'):<11} {t('consumo_col_provider'):<13} {'n':>3} "
            f"{t('consumo_col_in_med'):>12} {t('consumo_col_prompt_med'):>11} "
            f"{t('consumo_col_in_total'):>13} {t('consumo_col_cached'):>9} "
            f"{t('consumo_col_out_total'):>12} {t('consumo_col_reasoning'):>9}")
    lines = [t("consumo_mode_title"), "", head]
    for r in rows:
        lines.append(f"{_mode_label(r['mode'], cfg):<11} {r['provider']:<13} {r['n']:>3} {r['input_median']:>12,} "
                     f"{r['prompt_median']:>11,} {r['input_sum']:>13,} {r['cached_sum']:>9,} "
                     f"{r['output_sum']:>12,} {r['reasoning_sum']:>9,}")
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


def render_por_modelo(rows: list[dict], cfg=None) -> str:
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    fmt = (lambda v: "—" if v is None else f"{v:,}")
    head = (f"{t('consumo_col_provider'):<10} {t('consumo_col_model'):<26} {t('consumo_col_type'):<9} {'auto':<4} "
            f"{t('consumo_col_ok'):>7} {t('consumo_col_fixed'):>10} {t('consumo_col_in_med'):>12} "
            f"{t('consumo_col_out_med'):>11} {t('consumo_col_in_total'):>13} {t('consumo_col_out_total'):>12} "
            f"{t('consumo_col_reasoning'):>9} {t('consumo_col_sec_med'):>9}  {t('consumo_col_modes')}")
    lines = [t("consumo_model_title"), "", head]
    for r in rows:
        modes = ", ".join(f"{_mode_label(m, cfg)} {k}" for m, k in sorted(r["modes"].items(), key=lambda kv: -kv[1])) or t("consumo_no_data")
        model_label = t("cli_model_client_choice") if r["model"] == "elección del cliente" else r["model"]
        kind_label = t("consumo_type_paid") if r["commercial"] else t("consumo_type_local")
        auto_label = t("classic_yes_lower") if r["auto"] else t("classic_no_lower")
        lines.append(f"{r['provider']:<10} {model_label[:26]:<26} {kind_label:<9} "
                     f"{auto_label:<4} {r['succeeded']:>3}/{r['attempts']:<3} "
                     f"{fmt(r['fixed']) + ('*' if r.get('fixed_regime') == 'anterior' else ''):>10} {fmt(r['input_median']):>12} {fmt(r['output_median']):>11} "
                     f"{r['input_sum']:>13,} {r['output_sum']:>12,} {r['reasoning_sum']:>9,} "
                     f"{fmt(r['seconds_median']):>9}  {modes}")
    if any(r.get("fixed_regime") == "anterior" for r in rows):
        lines += ["", t("consumo_old_footnote")]
    return "\n".join(lines)


def cmd(a):
    """`synodia consumo [--por modo|modelo] [--dias N] [--json]`: zero tokens. Without --por, text shows both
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
        print("\n\n".join(t for t in (model_rows and render_por_modelo(model_rows, cfg),
                                      by != "modelo" and render_por_modo(mode_rows, cfg)) if t))
    return 0


def preview(a, store, adapters, prompt: str, cfg=None) -> bool:
    """Shows the expected cost before sending. Returns True if the user asked only to estimate."""
    detail = "; ".join(render_estimate([estimate(store, x, len(prompt)) for x in adapters
                                        if not x.simulated], cfg).splitlines())
    print(messages.text("consumo_preview_prefix", cfg, detail=detail), file=sys.stderr)
    return bool(getattr(a, "estimate_only", False))
