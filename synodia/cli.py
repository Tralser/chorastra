"""Minimal command-line interface. `python -m synodia --help`."""
from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import threading
import time
from pathlib import Path

from . import adapters as ad, term
from .messages import catalog as msg_catalog, installation_language, text as msg_text
from .policy import PolicyError, admit, build_context, check_vision, load_config, state_home, prompt_sha

ROOT = Path(__file__).resolve().parent.parent
CONTEXT_RULE = ("\n\nResponde solo con el contexto adjunto; no uses herramientas ni abras archivos. "
                "Si te falta información, nombra la referencia exacta (ruta:líneas) que necesitas.")


def ctx():
    from .store import Store
    home = state_home()
    return home, Store(home / "synodia.db"), load_config(home)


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


AGY_MARGIN = 6000      # rules, omitted note, images, and Windows quoting added to the prompt


def context_budget(cfg: dict, adapters, prompt: str) -> int:
    """agy receives the prompt as a CLI argument (Windows limit); with --find auto, context could exceed that
    limit and get rejected. When agy is among the destinations, cap the budget so it fits."""
    budget = cfg["context_char_budget"]
    if any(isinstance(x, ad.Antigravity) for x in adapters):
        budget = max(2000, min(budget, ad.AGY_ARG_LIMIT - len(prompt) - AGY_MARGIN))
    return budget


def cmd_ask(a):
    home, store, cfg = ctx()
    from .guard import check_nesting
    check_nesting(store)
    if a.prompt == "-":
        a.prompt = sys.stdin.read()
    if not (a.prompt or "").strip():
        raise PolicyError(msg_text("cli_err_empty_prompt", cfg))
    if getattr(a, "more", None):          # multiple questions, one call, one fixed overhead
        from .consumo import group_questions
        a.prompt = group_questions([a.prompt] + a.more)
        print(msg_text("cli_grouped_questions", cfg, count=len(a.more) + 1), file=sys.stderr)
    resume = None
    if a.continue_from:   # resume native session from a previous attempt to reuse provider cache
        prev = store.query("SELECT provider, native_id, status FROM attempts WHERE id=?", (a.continue_from,))
        if not prev or not prev[0]["native_id"]:
            raise PolicyError(msg_text("cli_err_no_native_session", cfg, attempt=a.continue_from))
        if a.provider and a.provider != [prev[0]["provider"]]:
            raise PolicyError(msg_text("cli_err_resume_same_provider", cfg))
        if prev[0]["provider"] in ("agy", "agy-claude"):   # resuming in agy cost more than starting fresh
            print(msg_text("cli_warn_agy_resume", cfg), file=sys.stderr)
        a.provider, resume = [prev[0]["provider"]], prev[0]["native_id"]
    if not a.provider:
        raise PolicyError(msg_text("cli_err_choose_provider", cfg))
    if len(set(a.provider)) != len(a.provider):
        raise PolicyError(msg_text("cli_err_duplicate_provider", cfg))
    imgs = ask_images(a, cfg)      # validate before selecting: without vision no provider can handle them
    auditor = None
    if a.auditor_model and not a.auditor:
        raise PolicyError(msg_text("cli_err_auditor_model_needs_auditor", cfg))
    if a.auditor:
        if len(a.provider) != 1 or a.provider[0] == "auto" or resume:
            raise PolicyError(msg_text("cli_err_audit_needs_explicit", cfg))
        (auditor,) = resolve_adapters([a.auditor], ad.registry(cfg), cfg)
        check_vision(auditor, len(imgs), cfg)
        if not auditor.simulated:
            admit(cfg, auditor, a.data, len(imgs), allow_disabled_commercial=bool(a.estimate_only))
            if not a.estimate_only:
                pre_send_checks(store, cfg, auditor, a.use_reserve, allow_self=a.allow_self)
            elif auditor.commercial and cfg.get("allow_commercial") is not True:
                print(msg_text("cli_estimate_paid_disabled_note", cfg, provider=auditor.name), file=sys.stderr)
    route_reasons = None
    if a.provider[0] == "auto":
        from .router import route
        n = int(a.provider[1]) if len(a.provider) > 1 and a.provider[1].isdigit() else 1
        if cfg.get("account_check", True) and ad.Antigravity().available():
            refresh_agy_safe(store, cfg.get("account_check_ttl_s", 60))   # if it fails, agy has no observed
        # quota and pre_send_checks requires an observation again before sending anything
        adapters, route_reasons = route(store, cfg, ad.registry(cfg), a.data, n=n, prefer=a.prefer,
                                       kind="council" if n > 1 else "ask", images=len(imgs))
        print(msg_text("cli_routed", cfg, reasons="; ".join(route_reasons)), file=sys.stderr)
    else:
        adapters = resolve_adapters(a.provider, ad.registry(cfg), cfg)
    from .images import TOKENS_PER_IMAGE_MAX, prompt_note
    if a.herramienta:                    # enabled for this call only, warning about fixed overhead first
        from .herramientas import aviso, flags
        for x in adapters:
            flags(x.name, a.herramienta)        # providers that do not support them fail here, before creating the task
            x.herramientas = list(a.herramienta)
            print(aviso(x.name, a.herramienta), file=sys.stderr)
    for x in adapters:
        check_vision(x, len(imgs), cfg)
        if not x.simulated:
            admit(cfg, x, a.data, len(imgs), allow_disabled_commercial=bool(a.estimate_only))
            if not a.estimate_only:
                pre_send_checks(store, cfg, x, a.use_reserve, allow_self=a.allow_self,
                                planned=sum(1 for y in adapters if y.commercial),   # upper bound: prompt + context
                                est_tokens=(len(a.prompt) + 60000) // 4 + TOKENS_PER_IMAGE_MAX * len(imgs))
            elif x.commercial and cfg.get("allow_commercial") is not True:
                print(msg_text("cli_estimate_paid_disabled_note", cfg, provider=x.name), file=sys.stderr)
    files, selection = list(a.file or []), None
    destinations = [*adapters, auditor] if auditor else adapters
    budget = context_budget(cfg, destinations, a.prompt)
    if budget < cfg["context_char_budget"]:
        print(msg_text("cli_context_capped_agy", cfg, budget=budget), file=sys.stderr)
    if a.find and a.find.strip().lower() == "auto":
        from .context import QUOTED, CODEISH
        if not (QUOTED.findall(a.prompt) + CODEISH.findall(a.prompt)):
            chosen = _choose_symbols(a.prompt, Path(a.repo or ".").resolve())
            if chosen:
                a.find = ",".join(chosen)
            else:
                print(msg_text("cli_no_clear_symbols", cfg), file=sys.stderr)
                a.find, a.map = None, True
    if a.find:
        from .context import select
        repo = Path(a.repo or ".").resolve()
        selection = select(repo, find_terms(a.find, a.prompt, repo), min(a.budget or budget, budget))
        files += [str(repo / c["spec"]) for c in selection["chosen"]]
        if selection["omitted"]:
            print(msg_text("cli_omitted_budget", cfg, count=len(selection["omitted"]),
                           specs=", ".join(o["spec"] for o in selection["omitted"])), file=sys.stderr)
    if a.map:
        from .structure import build_map
        mp = home / "maps" / "mapa.md"
        mp.parent.mkdir(parents=True, exist_ok=True)
        mp.write_text(build_map(Path(a.repo or ".")), encoding="utf-8")
        files.insert(0, str(mp))
    context, refs = build_context(files, budget)
    if selection and selection["omitted"]:
        context += "\n\nOmitido por presupuesto (pídelo si lo necesitas): " + \
                   ", ".join(o["spec"] for o in selection["omitted"])
    prompt = a.prompt + (CONTEXT_RULE + f"\n\nContexto adjunto (referencias verificables):\n{context}"
                         if context else "") + (prompt_note(imgs) if imgs else "")
    hist = None
    if a.session:                     # bounded session summary, not the full history
        from .sessions import valid
        if not (valid(a.session) and valid(a.project)):
            raise PolicyError(msg_text("cli_err_invalid_project_or_session", cfg))
        if not a.no_history:          # layered memory; full history stays local
            from .capas import ratio
            from .sessions import paquete_sesion
            pk = paquete_sesion(store, cfg, home, a.project, a.session, a.prompt, a.presupuesto)
            hist = {"tasks": pk["literal_ids"] + pk["recuperados_ids"], "chars": pk["chars"], "capas": pk["capas"],
                    "presupuesto": pk["presupuesto"], "resumen": pk["resumen"], "completo_chars": pk["completo_chars"],
                    "resumen_error": pk.get("resumen_error")}
            from .proyectos import seleccionar_conocimiento        # snippets selected for the question
            kn = seleccionar_conocimiento(home, a.project, a.prompt, cfg.get("knowledge_char_budget", 4000))
            if kn["text"]:
                pk["text"] = (pk["text"] + "\n\n" if pk["text"] else "") + kn["text"]
                hist["conocimiento"] = kn["fragmentos"]
                print(msg_text("cli_project_knowledge_attached", cfg, count=len(kn["fragmentos"]), chars=kn["chars"]),
                      file=sys.stderr)
            if pk["text"]:
                prompt = pk["text"] + "\n\n## Pregunta actual\n" + prompt
                r = ratio(pk)
                ratio_str = msg_text("cli_session_ratio", cfg, pct=f"{r:.0%}") if r is not None else ""
                print(msg_text("cli_session_summary", cfg, project=a.project, session=a.session,
                               budget=pk["presupuesto"], chars=pk["chars"], tokens=pk["chars"] // 4,
                               ratio=ratio_str, layers=pk["capas"]), file=sys.stderr)
                if pk.get("resumen_error"):
                    print(msg_text("cli_warn_local_summary", cfg, error=pk["resumen_error"]), file=sys.stderr)
    memo = None
    if a.memory:
        from .memory import brief, MEMORY_RULE
        memo = brief(store, a.memory, a.prompt, cfg.get("memory_char_budget", 3000), cfg=cfg)
        prompt += f"\n\n{memo['text']}{MEMORY_RULE}"
        print(msg_text("cli_memory_attached", cfg, included=len(memo["included"]), total=memo["notes_total"],
                       tokens=memo["tokens_est"]), file=sys.stderr)
    elif a.session:              # in a chat, memory is already in the package; only ask to propose new items
        from .memory import MEMORY_RULE
        prompt += MEMORY_RULE
    if context and a.effort is None and any(x.commercial for x in adapters):
        a.effort = cfg.get("context_effort", "low")   # bounded question with attached context
        print(msg_text("cli_effort_context_rule", cfg, effort=a.effort), file=sys.stderr)
    if a.model and len(adapters) > 1:
        raise PolicyError(msg_text("cli_err_model_single_provider", cfg))
    kind = "council" if len(adapters) > 1 else "ask"
    a.models = [pick_model(cfg, x, kind, a.model, a.effort) for x in adapters]
    for x, (m, src) in zip(adapters, a.models):
        if x.commercial:
            print(msg_text("cli_model_chosen", cfg, provider=x.name,
                           model=m or msg_text("cli_model_client_choice", cfg), source=src), file=sys.stderr)
    audit_model = pick_model(cfg, auditor, "critique", a.auditor_model, a.effort)[0] if auditor else None
    if auditor and auditor.name == adapters[0].name:
        if not (a.models[0][0] and audit_model and a.models[0][0] != audit_model):
            raise PolicyError(msg_text("cli_err_audit_different_model", cfg))
    if auditor and a.estimate_only:
        print(msg_text("cli_audit_estimate_note", cfg), file=sys.stderr)
    from .consumo import preview
    if preview(a, store, adapters, prompt, cfg):     # estimated cost; --estimar sends nothing
        return 0
    served = start_local(adapters, cfg)      # Strata on demand; shut down on exit (finally)
    try:
        return _ask_run(a, store, cfg, home, adapters, prompt, resume, route_reasons, selection, refs, memo, hist,
                        imgs, auditor, audit_model)
    finally:
        for s in served:
            s.close()


def ask_images(a, cfg) -> list[dict]:
    """Images from --imagen, validated (type by content, size, count) and described by hash."""
    if not getattr(a, "image", None):
        return []
    from .images import MAX_IMAGE_BYTES, MAX_IMAGES, load_images
    imgs = load_images(a.image, cfg.get("image_max_count", MAX_IMAGES), cfg.get("image_max_bytes", MAX_IMAGE_BYTES))
    print(msg_text("cli_images_attached", cfg,
                   items=", ".join(f"{r['name']} {r['mime']} {r['bytes']} B sha256:{r['sha256_16']}" for r in imgs)),
          file=sys.stderr)
    return imgs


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


def _peek_stream_tokens(runs_dir: Path, attempt_ids: list[str]) -> int | None:
    """Best-effort token count observed in active stream.jsonl files; returns None if unavailable."""
    total = 0
    found = False
    for aid in attempt_ids:
        path = runs_dir / aid / "stream.jsonl"
        try:
            if not path.is_file():
                continue
            data = path.read_bytes()[-16384:].decode("utf-8", errors="replace")
        except OSError:
            continue
        for line in reversed(data.splitlines()):
            line = line.strip()
            if not line.startswith("{"):
                continue
            try:
                obj = json.loads(line)
            except json.JSONDecodeError:
                continue
            usage = obj.get("usage") if isinstance(obj, dict) else None
            if not isinstance(usage, dict) and isinstance(obj, dict):
                msg = obj.get("message")
                usage = msg.get("usage") if isinstance(msg, dict) else None
            if isinstance(usage, dict):
                toks = sum(
                    int(usage[k])
                    for k in ("input_tokens", "output_tokens", "cache_read_input_tokens", "cache_read_tokens")
                    if isinstance(usage.get(k), (int, float))
                )
                if toks > 0:
                    total += toks
                    found = True
                    break
    return total if found else None


def _parse_progress_step() -> tuple[int, int] | None:
    """Parse optional SYNODIA_PROGRESS_STEP='n/total' passed by `synodia plan run`."""
    raw = os.environ.get("SYNODIA_PROGRESS_STEP", "").strip()
    if not raw or "/" not in raw:
        return None
    left, right = raw.split("/", 1)
    try:
        cur, total = int(left), int(right)
    except ValueError:
        return None
    if cur < 1 or total < cur:
        return None
    return (cur, total)


def _run_with_progress(
    fn,
    providers: list[str],
    runs_dir: Path,
    attempt_ids: list[str],
    cfg: dict,
    *,
    enabled: bool = True,
    stream=None,
    theme: term.Theme | None = None,
    status_key: str | None = None,
    step: tuple[int, int] | None = None,
    non_streaming: bool = False,
    activity_fn=None,
):
    """Run a blocking model call while showing a uniform Planetarium progress line on interactive stderr."""
    target = sys.stderr if stream is None else stream
    th = term.current(target) if theme is None else theme
    if not enabled:
        return fn()
    prog = term.Progress(th, stream=target)
    if not prog._active:
        return fn()
    from .models import display_name
    who = ", ".join(display_name(p) for p in providers)
    step_label = msg_text("cli_progress_step", cfg, step=step[0], total=step[1]) if step else None
    stop = threading.Event()
    t0 = time.monotonic()

    def _tick():
        while not stop.is_set():
            secs = max(0, int(time.monotonic() - t0))
            elapsed = msg_text("cli_progress_elapsed", cfg, secs=secs)
            toks = _peek_stream_tokens(runs_dir, attempt_ids)
            activity = None
            if activity_fn is not None:
                try:
                    activity = activity_fn()
                except Exception:
                    activity = None
            if status_key:
                status = msg_text(status_key, cfg)
            elif non_streaming and not toks:
                status = msg_text("cli_progress_waiting_full", cfg)
            else:
                status = msg_text("cli_progress_waiting", cfg)
            if activity:
                detail = activity
            elif toks:
                detail = msg_text("cli_progress_streaming", cfg, tokens=toks)
            elif status_key and non_streaming:
                detail = msg_text("cli_progress_waiting_full", cfg)
            else:
                detail = None
            prog.update(prog.format_line(who, elapsed, status, step=step_label, detail=detail))
            stop.wait(0.25)

    worker = threading.Thread(target=_tick, daemon=True)
    worker.start()
    try:
        return fn()
    finally:
        stop.set()
        worker.join(timeout=1.0)
        prog.clear()


def _ask_run(a, store, cfg, home, adapters, prompt, resume, route_reasons, selection, refs, memo, hist=None,
             imgs=None, auditor=None, audit_model=None):
    sha = prompt_sha(prompt)
    tid, aids = store.create_task(
        "council" if len(adapters) > 1 else "ask", a.prompt,
        [{"provider": x.name, "model": m, "simulated": x.simulated, "prompt_sha": sha,
          "prompt_chars": len(prompt)} for x, (m, _) in zip(adapters, a.models)],
        meta={"data": a.data, "context_refs": refs, "images": imgs or None, "prompt": prompt, "resumed_native": resume, "effort": a.effort, "route": route_reasons,
              "accounts": {x.name: (store.account(x.account_key) or {}).get("label") for x in adapters if x.commercial},
              "models": {x.name: {"model": m, "source": src} for x, (m, src) in zip(adapters, a.models)},
              "continue_from": a.continue_from, "selection": selection,
              "memory": {"project": a.memory, "notes": memo["included"]} if memo else None,
              "project": a.project if a.session else None, "session": a.session,
              "session_history": hist, "herramientas": a.herramienta or None,
              **({"audit": {"provider": auditor.name, "model": audit_model, "status": "pending"}} if auditor else {})})
    err_th = term.current(sys.stderr)
    for line in err_th.wrap(msg_text("cli_task_created", cfg, task=tid, count=len(adapters)), indent=2, color="muted"):
        print(line, file=sys.stderr)
    from .runner import run_task
    task, attempts = _run_with_progress(
        lambda: run_task(store, tid, list(zip(aids, adapters, [m for m, _ in a.models])), prompt,
                         home / "runs", timeout_s=a.timeout or cfg["timeout_s"],
                         opts={"resume": resume, "effort": a.effort, "images": imgs}),
        [x.name for x in adapters],
        home / "runs",
        aids,
        cfg,
        enabled=not a.json,
        step=_parse_progress_step(),
        non_streaming=all(not ad.supports_streaming(x) for x in adapters),
    )
    if resume and adapters[0].name == "agy":
        turn_usage_from_cumulative(store, attempts[0], a.continue_from)
        task, attempts = store.task(tid)
    from .memory import record_proposals
    props = record_proposals(store, attempts, a.memory or (a.project if a.session else None) or "synodia")
    if auditor:
        rc = _audit_after_ask(a, store, cfg, home, task, attempts, auditor, audit_model, imgs)
    else:
        show(task, attempts, a.json, cfg=cfg)
        rc = 0 if task["status"] == "completed" else 3
    if props:
        for line in err_th.wrap(msg_text("cli_pending_proposals_hint", cfg, count=len(props)), indent=2, color="warn"):
            print(line, file=sys.stderr)
    return rc


def _audit_after_ask(a, store, cfg, home, task, attempts, auditor, model, imgs):
    from .stages import answers, review_prompt

    audit_task = None
    audit_attempts = []
    error = None
    status = "skipped"
    if task["status"] == "completed" and answers(attempts):
        status = "failed"
        try:
            if not auditor.simulated:
                pre_send_checks(store, cfg, auditor, a.use_reserve, allow_self=a.allow_self)
            prompt = review_prompt("audit", task, attempts)
            audit_task, audit_attempts = _run_review(
                store, home, cfg, "critique", task, auditor, model, prompt, a.data, a.effort, a.timeout,
                imgs=imgs, session={"project": a.project, "session": a.session} if a.session else {},
            )
            status = audit_task["status"]
        except (OSError, PolicyError, ValueError) as exc:
            error = str(exc)
    else:
        error = msg_text("cli_err_audit_no_answer", cfg)

    audit = {"provider": auditor.name, "model": model, "status": status,
             "task": audit_task["id"] if audit_task else None, "error": error}
    store.set_meta(task["id"], "audit.result", audit=audit)
    task, _ = store.task(task["id"])
    if a.json:
        print(json.dumps({"task": task, "attempts": attempts, "audit": audit,
                          "audit_attempts": audit_attempts}, ensure_ascii=False, indent=2))
    else:
        show(task, attempts, cfg=cfg)
        if audit_task:
            show(audit_task, audit_attempts, cfg=cfg)
        if error:
            print(msg_text("cli_audit_error_line", cfg, error=error), file=sys.stderr)
    return 0 if status == "completed" else 3


def turn_usage_from_cumulative(store, att, prev_id):
    """agy -p reports cumulative conversation usage when resuming; store only this turn's delta."""
    prev = store.query("SELECT usage FROM attempts WHERE id=?", (prev_id,))
    cur, before = json.loads(att["usage"] or "{}").get("raw") or {}, json.loads(prev[0]["usage"] or "{}")
    before_raw = before.get("raw_cumulative") or before.get("raw") or {}
    if not cur or not before_raw:
        return
    delta = {k: cur[k] - before_raw.get(k, 0) for k in cur if isinstance(cur[k], (int, float))}
    unc, cached = delta.get("input_tokens"), delta.get("cache_read_tokens")
    store.update_usage(att["id"], {
        "input_total": (unc or 0) + (cached or 0), "input_cached": cached, "input_uncached": unc,
        "output": delta.get("output_tokens"), "reasoning": delta.get("thinking_tokens"),
        "coverage": "native-delta", "raw": delta, "raw_cumulative": cur}, "agy informa acumulado al reanudar")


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


def render_task(task: dict, attempts: list[dict], cfg=None, *, theme: term.Theme | None = None) -> str:
    """Render a task and all its attempts in Planetarium style without truncating useful content."""
    from .models import display_name
    th = term.current() if theme is None else theme
    lines = [th.header(task["id"], task["status"]), ""]
    if task.get("objective"):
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
        meta_bits = [x["status"]]
        if x.get("duration_s") is not None:
            meta_bits.append(f"{x['duration_s']}s")
        if x.get("model"):
            meta_bits.append(str(x["model"]))
        if x.get("native_id"):
            meta_bits.append(msg_text("cli_show_native_id", cfg, native_id=x["native_id"]))
        detail = f" {th.sym('dot')} ".join(meta_bits)
        lines.extend(th.wrap_item(icon, f"{label}{sim}", detail, name_width=12, detail_color=th.status_tone(x["status"])))
        if u:
            usage_str = _format_usage_line(u, cfg, th)
            if usage_str:
                lines.extend(th.wrap(usage_str, indent=4, color="muted"))
        if x.get("output"):
            lines.append("")
            lines.append(x["output"])
        else:
            err_text = f"[{x['error_class']}] {x['error'] or ''}".strip()
            lines.extend(th.wrap(err_text, indent=4, color="error"))
            hint = _attempt_error_hint(task["id"], x["provider"], x.get("error_class"), x.get("error") or "", cfg)
            if hint:
                lines.extend(th.wrap(hint, indent=4, color="warn"))

    if attempts:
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
        from .provider_setup import CLIENTS
        key = "agy" if provider == "agy-claude" else provider
        login_cmd = CLIENTS.get(key, (None, f"{provider} login", None))[1]
        return msg_text("cli_hint_auth", cfg, cmd=login_cmd)
    if error_class == "rate_limited":
        return msg_text("cli_hint_rate_limited", cfg, task=task_id)
    if error_class == "unavailable":
        return msg_text("cli_hint_unavailable", cfg)
    if any(tok in low for tok in ("enotfound", "getaddrinfo", "nameresolutionerror", "eai_again", "network error", "connection refused")):
        return msg_text("cli_hint_network", cfg)
    return None


def show(task, attempts, as_json=False, *, cfg=None, theme: term.Theme | None = None):
    if as_json:
        print(json.dumps({"task": task, "attempts": attempts}, ensure_ascii=False, indent=2, default=str))
        return
    print(render_task(task, attempts, cfg, theme=theme))


def _choose_symbols(question: str, repo: Path) -> list[str]:
    """Select symbols from the question (no model) and print their scores to stderr."""
    from .context import pick_symbols, symbol_terms
    hits = symbol_terms(question, repo)
    chosen = pick_symbols(hits)
    if chosen:
        scores = dict(hits)
        scored = ", ".join(f"{name}={scores[name]}" for name in chosen)
        print(msg_text("cli_symbols_chosen", scored=scored), file=sys.stderr)
    return chosen


def find_terms(spec, question, repo):
    """'auto' derives terms from the question (deterministic); otherwise a comma-separated list."""
    if spec.strip().lower() == "auto":
        from .context import QUOTED, CODEISH, derive_terms
        strong = QUOTED.findall(question) + CODEISH.findall(question)
        terms = [] if strong else _choose_symbols(question, repo)
        if not terms:
            terms = derive_terms(question, repo)
            print(msg_text("cli_terms_derived", terms=", ".join(terms) or msg_text("cli_none_paren")), file=sys.stderr)
        if not terms:
            raise PolicyError(msg_text("cli_err_no_terms_found"))
        return terms
    return [t.strip() for t in spec.split(",") if t.strip()]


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
        provs = (t.get("s") or "").strip()
        meta = f"{t['status']}  {th.sym('dot')}  {provs}" if provs else t["status"]
        obj = " ".join((t.get("objective") or "").split())
        # On wide terminals (>= 108 cols), place short objectives inline if the whole row fits without clipping.
        inline_candidate = f"  {icon} {t['id']}  {meta}  {th.sym('dot')}  {obj}"
        if th.width >= 108 and obj and term.visible_len(inline_candidate) <= th.width:
            lines.append(
                f"  {icon} {th.style(t['id'], 'brass', bold=True)}  "
                f"{th.style(t['status'], tone)}"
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
    from .runner import pid_alive
    _, store, cfg = ctx()
    th = term.current()
    fixed = store.reconcile(pid_alive)
    msg = msg_text("cli_reconciled", cfg, count=len(fixed), items=", ".join(fixed) or "-")
    print("\n".join([
        th.header(msg_text("cli_reconcile_title", cfg), msg_text("cli_zero_tokens", cfg)),
        "",
        *th.summary_lines(msg, color="warn" if fixed else "cyan"),
    ]))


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
    if not adapter.available():
        from .provider_setup import CLIENTS
        key = adapter.account_key if adapter.account_key in CLIENTS else adapter.name
        install_url = CLIENTS.get(key, (None, None, "https://ollama.com"))[2]
        raise PolicyError(msg_text("cli_err_client_missing", cfg, provider=adapter.name, url=install_url))
    from .guard import check_self_call, check_spend
    check_self_call(adapter, allow_self, inside_clients())
    commercial = tuple(n for n, x in ad.registry(cfg).items() if x.commercial)
    check_spend(store, cfg, adapter, planned=planned, est_tokens=est_tokens, commercial=commercial)
    if adapter.name == "codex" and not refreshed:           # real quota before spending (no tokens)
        from .router import refresh_codex, ObservationError
        try:
            refresh_codex(store)
        except (ObservationError, OSError, subprocess.SubprocessError, ValueError) as e:
            print(msg_text("cli_warn_codex_quota_fallback", cfg, error=e), file=sys.stderr)
    if adapter.account_key == "agy" and cfg.get("account_check", True) and not refreshed:
        refresh_agy_safe(store, cfg.get("account_check_ttl_s", 60), required=True)
    from .router import account_guard
    account_guard(store, adapter, cfg)
    reserve_guard(store, cfg, adapter, use_reserve)


def render_quota(rows: list[dict], cfg=None, *, reserve_pct: float = 5.0, theme: term.Theme | None = None) -> str:
    """Render recorded quota observations in Planetarium style with bars and clean window labels."""
    from .models import display_name, format_reset, format_window_line, short_window_label
    th = term.current() if theme is None else theme
    lines = [th.header(msg_text("cli_quota_title", cfg), msg_text("cli_zero_tokens", cfg)), ""]
    if not rows:
        lines.append(th.item(th.icon("off"), msg_text("cli_quota_empty", cfg), name_width=1, name_color="muted"))
        return "\n".join(lines)
    unknown = msg_text("cli_unknown_word", cfg)
    state_keys = {"available": "cli_quota_state_available", "limited": "cli_quota_state_limited"}
    grouped: dict[str, list[dict]] = {}
    for q in rows:
        grouped.setdefault(q["provider"], []).append(q)
    for prov, items in grouped.items():
        label = display_name(prov)
        low = any(q["remaining"] is not None and q["unit"] == "%" and q["remaining"] < reserve_pct for q in items)
        limited = any(q["state"] == "limited" for q in items)
        icon = th.icon("warn") if (low or limited) else th.icon("paid")
        for idx, q in enumerate(items):
            if q["remaining"] is not None and (q["unit"] or "%") == "%":
                detail = format_window_line(
                    {"window": q["window"] or "cuota", "remaining": q["remaining"], "resets_at": q["resets_at"]},
                    th,
                    cfg,
                    reserve=reserve_pct,
                )
                if idx == 0:
                    lines.append(th.item(icon, label, detail))
                else:
                    lines.append(th.subitem(detail))
            else:
                wlabel = short_window_label(q["window"] or "cuota", cfg)
                rem = f"{q['remaining']}{q['unit'] or ''}" if q["remaining"] is not None else unknown
                qstate = msg_text(state_keys[q["state"]], cfg) if q["state"] in state_keys else q["state"]
                parts = [wlabel, qstate, rem]
                if q["resets_at"]:
                    parts.append(format_reset(q["resets_at"], cfg) or q["resets_at"])
                detail = f" {th.sym('dot')} ".join(parts)
                if idx == 0:
                    lines.extend(th.wrap_item(icon, label, detail, name_width=12, detail_color="muted"))
                else:
                    lines.extend(th.wrap(detail, indent=17, color="muted"))
    lines.append("")
    lines.extend(
        th.summary_lines(
            msg_text("cli_quota_summary", cfg, providers=len(grouped), windows=len(rows)),
            color="cream",
        )
    )
    return "\n".join(lines)


def cmd_quota(a):
    """Observe quota via official client mechanisms. Unexposed fields remain 'unknown'."""
    _, store, cfg = ctx()
    if a.action == "set":
        if a.provider is None or a.remaining is None:
            raise PolicyError(msg_text("cli_err_quota_usage", cfg))
        if not 0 <= a.remaining <= 100:
            raise PolicyError(msg_text("cli_err_quota_range", cfg))
        store.observe_quota(a.provider, "limited" if a.remaining <= cfg_reserve() else "available",
                            a.source, window=a.window, unit="%", remaining=a.remaining, resets_at=a.resets)
    if a.refresh:
        refresh_agy_safe(store)
        from .router import refresh_codex, ObservationError
        try:
            refresh_codex(store)
        except (ObservationError, OSError, subprocess.SubprocessError) as e:
            print(msg_text("cli_warn_codex_quota", cfg, error=e), file=sys.stderr)
    rows = store.query("SELECT provider, window, remaining, unit, resets_at, state, max(observed_at) o "
                       "FROM quota_obs GROUP BY provider, window ORDER BY provider, window")
    print(render_quota(rows, cfg, reserve_pct=cfg.get("quota_reserve_pct", 5), theme=term.current()))


def cmd_models(a):
    """Remaining quota for each paid model and which model each rule selects. No tokens."""
    from .models import overview, render, agy_models
    from . import term
    _, store, cfg = ctx()
    if a.refresh and ad.Antigravity().available():
        refresh_agy_safe(store)
    if a.refresh and ad.Codex().available():
        from .router import refresh_codex, ObservationError
        try:
            refresh_codex(store)
        except (ObservationError, OSError, subprocess.SubprocessError) as e:
            print(msg_text("cli_warn_codex_quota", cfg, error=e), file=sys.stderr)
    families = agy_models() if a.list and ad.Antigravity().available() else None
    print(render(overview(store, cfg), cfg, theme=term.current(),
                 reserve_pct=cfg.get("quota_reserve_pct", 5), families=families))


def cmd_local_models(a):
    from .local_models import add_profile, discover_all, discover_url, profiles, remove_profile, test_profile
    home, _, cfg = ctx()
    th = term.current()
    raw_action = (getattr(a, "action", None) or "").strip().lower()
    action_aliases = {
        "": "discover" if getattr(a, "discover", None) else "list",
        "list": "list",
        "listar": "list",
        "discover": "discover",
        "descubrir": "discover",
        "add": "add",
        "agregar": "add",
        "anadir": "add",
        "añadir": "add",
        "remove": "remove",
        "rm": "remove",
        "quitar": "remove",
        "test": "test",
        "probar": "test",
    }
    action = action_aliases.get(raw_action)
    if action is None:
        raise PolicyError(msg_text("cli_local_models_err_action", cfg, action=a.action))

    as_json = bool(getattr(a, "json", False))

    if action == "discover":
        custom_url = None
        if getattr(a, "discover", None) and a.discover != "__ALL__":
            custom_url = a.discover
        elif getattr(a, "target", None):
            custom_url = a.target
        found = discover_url(custom_url, cfg=cfg) if custom_url else discover_all()
        if as_json:
            print(json.dumps(found, indent=2, ensure_ascii=False))
            return 0
        out = [th.header(msg_text("cli_local_models_discovered", cfg), msg_text("cli_zero_tokens", cfg)), ""]
        if not found:
            out.extend(th.wrap_item(th.icon("off"), "", msg_text("cli_local_models_discover_empty", cfg),
                                    name_width=0, detail_color="muted"))
        else:
            for item in found:
                detail = f"{item['model']} {th.sym('dot')} {item['url']}"
                out.extend(th.wrap_item(th.icon("local"), item["label"], detail,
                                        name_width=10, name_color="cyan", detail_color="cream"))
            out.extend(["", *th.summary_lines(msg_text("cli_local_models_add_hint", cfg), color="muted")])
        print("\n".join(out))
        return 0

    if action == "add":
        target = getattr(a, "target", None)
        if not target:
            raise PolicyError(msg_text("cli_local_models_err_need_model", cfg))
        entry = add_profile(
            home,
            target,
            name=getattr(a, "name", None),
            url=getattr(a, "url", None),
            style=getattr(a, "style", None),
            vision=bool(getattr(a, "vision", False)),
            cfg=cfg,
        )
        if as_json:
            print(json.dumps(entry, indent=2, ensure_ascii=False))
            return 0
        out = [
            th.header(msg_text("cli_local_models_title", cfg), entry["name"]),
            "",
            *th.wrap_item(
                th.icon("local"),
                entry["name"],
                msg_text("cli_local_models_added", cfg, name=entry["name"], model=entry["model"],
                         style=entry["style"], url=entry["url"]),
                name_width=12,
                name_color="cyan",
                detail_color="cream",
            ),
            "",
            *th.summary_lines(msg_text("cli_local_models_added_next", cfg, name=entry["name"]), color="muted"),
        ]
        print("\n".join(out))
        return 0

    if action == "remove":
        target = getattr(a, "target", None)
        if not target:
            raise PolicyError(msg_text("cli_local_models_err_need_name", cfg, action="remove"))
        removed = remove_profile(home, target, cfg=cfg)
        if as_json:
            print(json.dumps(removed, indent=2, ensure_ascii=False))
            return 0
        out = [
            th.header(msg_text("cli_local_models_title", cfg), removed["name"]),
            "",
            *th.summary_lines(msg_text("cli_local_models_removed", cfg, name=removed["name"]), color="cyan"),
        ]
        print("\n".join(out))
        return 0

    if action == "test":
        target = getattr(a, "target", None)
        if not target:
            raise PolicyError(msg_text("cli_local_models_err_need_name", cfg, action="test"))
        res = test_profile(cfg, target)
        if as_json:
            print(json.dumps(res, indent=2, ensure_ascii=False))
            return 0 if res["ok"] else 1
        out = [th.header(msg_text("cli_local_models_test_title", cfg), res["name"]), ""]
        if res["ok"]:
            detail = msg_text("cli_local_models_test_ok", cfg, secs=res["elapsed_s"], reply=res["reply"])
            out.extend(th.wrap_item(th.icon("local"), res["name"], detail,
                                    name_width=12, name_color="cyan", detail_color="cream"))
        else:
            detail = msg_text("cli_local_models_test_fail", cfg, secs=res["elapsed_s"], error=res["error"] or "")
            out.extend(th.wrap_item(th.icon("error"), res["name"], detail,
                                    name_width=12, name_color="error", detail_color="warn"))
        print("\n".join(out))
        return 0 if res["ok"] else 1

    # action == "list"
    data = profiles(cfg)
    if as_json:
        print(json.dumps(data, indent=2, ensure_ascii=False))
        return 0
    out = [th.header(msg_text("cli_local_models_title", cfg), msg_text("cli_zero_tokens", cfg)), ""]
    if not data:
        out.append(th.item(th.icon("off"), msg_text("cli_local_models_empty", cfg), name_width=1, name_color="muted"))
        out.extend(["", *th.summary_lines(msg_text("cli_local_models_empty_hint", cfg), color="muted")])
    else:
        for entry in data:
            detail = f"{entry.get('model') or '-'} {th.sym('dot')} {entry.get('style') or '-'} {th.sym('dot')} {entry.get('url') or '-'}"
            out.extend(th.wrap_item(th.icon("local"), entry["name"], detail, name_width=12, name_color="cyan", detail_color="muted"))
    print("\n".join(out))
    return 0


def cmd_note(a):
    from .memory import KINDS
    _, store, cfg = ctx()
    th = term.current()
    if a.action == "add":
        if a.kind not in KINDS or not a.text:
            raise PolicyError(msg_text("cli_err_note_usage", cfg, kinds="|".join(KINDS)))
        nid = store.add_note(a.kind, a.text, a.ref, project=a.project)
        print("\n".join([
            th.header(msg_text("cli_note_title", cfg), a.project),
            "",
            *th.summary_lines(msg_text("cli_note_added", cfg, id=nid), color="cyan"),
        ]))
    elif a.action == "close":
        ok = store.close_note(int(a.kind))
        print("\n".join([
            th.header(msg_text("cli_note_title", cfg), f"#{a.kind}"),
            "",
            *th.summary_lines(msg_text("cli_note_closed", cfg, id=a.kind) if ok else msg_text("cli_none_paren", cfg),
                              color="cyan" if ok else "muted"),
        ]))
    elif a.action == "show":
        closed = msg_text("cli_closed_suffix", cfg)
        kind_keys = {k: f"cli_memory_kind_{k}" for k in KINDS}
        state_keys = {"active": "cli_note_state_active", "proposed": "cli_note_state_proposed", "rejected": "cli_note_state_rejected"}
        rows = store.query("SELECT * FROM notes WHERE id=?", (int(a.kind),))
        out = [th.header(msg_text("cli_note_title", cfg), f"#{a.kind}"), ""]
        if not rows:
            out.append(th.item(th.icon("off"), msg_text("cli_none_paren", cfg), name_width=1, name_color="muted"))
        for n in rows:
            klabel = msg_text(kind_keys[n["kind"]], cfg).lower() if n["kind"] in kind_keys else n["kind"]
            slabel = msg_text(state_keys[n["state"]], cfg) if n["state"] in state_keys else n["state"]
            meta = f"{klabel} {th.sym('dot')} {n['project']} {th.sym('dot')} {slabel}{closed if n['closed_at'] else ''}"
            out.extend(th.wrap_item(th.status_icon(n["state"]), f"[{n['id']}]", meta, name_width=6, name_color="brass", detail_color="muted"))
            out.extend(th.wrap(n["text"], indent=4, color="cream"))
            if n["ref"]:
                out.extend(th.wrap(f"ref: {n['ref']}", indent=4, color="muted"))
        print("\n".join(out))
    else:
        kind_keys = {k: f"cli_memory_kind_{k}" for k in KINDS}
        rows = store.query("SELECT * FROM notes WHERE closed_at IS NULL AND state='active' AND project IN (?, 'global') "
                           "ORDER BY kind, id", (a.project,))
        out = [th.header(msg_text("cli_note_title", cfg), a.project), ""]
        if not rows:
            out.append(th.item(th.icon("off"), msg_text("cli_note_empty", cfg), name_width=1, name_color="muted"))
        for n in rows:
            klabel = msg_text(kind_keys[n["kind"]], cfg).lower() if n["kind"] in kind_keys else n["kind"]
            out.extend(th.wrap_item(th.icon("local"), f"[{n['id']}] {klabel}", n["text"], name_width=15, name_color="brass", detail_color="cream"))
        print("\n".join(out))


def cmd_local(a):
    """Keep a local launcher model running until Ctrl+C (long sessions: avoids reloading on every command)."""
    from .localserve import ensure_up
    _, _, cfg = ctx()
    th = term.current()
    x = ad.registry(cfg).get(a.name)
    if x is None:
        raise PolicyError(msg_text("cli_err_provider_missing", cfg, name=a.name))
    s = ensure_up(x, cfg)
    if not s:
        print("\n".join([
            th.header(msg_text("cli_local_title", cfg), a.name),
            "",
            *th.summary_lines(msg_text("cli_local_already_up", cfg, name=a.name), color="cyan"),
        ]))
        return 0
    print("\n".join([
        th.header(msg_text("cli_local_title", cfg), a.name),
        "",
        *th.wrap_item(th.icon("local"), a.name, msg_text("cli_local_running", cfg, name=a.name, address=s.address), name_width=10, detail_color="cyan"),
    ]))
    try:
        s.proc.wait()
    except KeyboardInterrupt:
        pass
    finally:
        s.close()
    return 0


def cmd_check(a):
    from .health import render_check
    from .provider_setup import inspect
    from . import term
    _, store, cfg = ctx()
    setup = inspect(store, cfg)
    text, rc = render_check(store, cfg, frozenset(inside_clients()), setup=setup, theme=term.current())
    print(text)
    return rc


def cmd_memory(a):
    from .memory import brief, render_brief
    _, store, cfg = ctx()
    th = term.current()
    if a.action == "brief":
        b = brief(store, a.project, a.task, a.budget, cfg=cfg)
        print(render_brief(b, a.project, cfg, theme=th))
    elif a.action == "pending":
        rows = store.query("SELECT * FROM notes WHERE state='proposed' ORDER BY id")
        out = [th.header(msg_text("cli_memory_pending_title", cfg), str(len(rows))), ""]
        for n in rows:
            out.extend(
                th.wrap_item(
                    th.icon("warn"),
                    f"[{n['id']}] {n['kind']}",
                    f"({n['project']}, {n['source']}) {n['text']}",
                    name_width=14,
                    name_color="brass",
                    detail_color="cream",
                )
            )
        if not rows:
            out.append(th.item(th.icon("off"), msg_text("cli_memory_no_proposals", cfg), name_width=1, name_color="muted"))
        print("\n".join(out))
    elif a.action in ("accept", "reject"):
        if not a.task:
            raise PolicyError(msg_text("cli_err_memory_usage", cfg, action=a.action))
        new = "active" if a.action == "accept" else "rejected"
        with store.tx() as c:
            n = c.execute("UPDATE notes SET state=? WHERE id=? AND state='proposed'", (new, int(a.task))).rowcount
        out = [
            th.header(msg_text("cli_memory_action_title", cfg), a.action),
            "",
            *th.summary_lines(msg_text("cli_memory_updated", cfg, count=n, state=new), color="cyan" if n else "muted"),
        ]
        print("\n".join(out))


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
    _run_with_progress(
        lambda: run_attempt(store, t["id"], new, adapter, meta["prompt"], a.model, home / "runs" / new,
                            a.timeout or cfg["timeout_s"], opts={"images": imgs}),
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
        (adapter,), why = route(store, cfg, ad.registry(cfg), a.data, n=1, prefer="local", kind="delegate")
        print(msg_text("cli_routed", cfg, reasons="; ".join(why)), file=sys.stderr)
    else:
        (adapter,) = resolve_adapters([a.provider], ad.registry(cfg))
    if not adapter.simulated:
        admit(cfg, adapter, a.data)
        pre_send_checks(store, cfg, adapter, a.use_reserve, allow_self=getattr(a, "allow_self", False))
    hint = ""
    if a.test_hint:   # relative to target repo (like --file); if missing there, relative to current directory
        hp = Path(a.repo) / a.test_hint
        hint = (hp if hp.exists() else Path(a.test_hint)).read_text(encoding="utf-8")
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
        th.header(f"{msg_text('cli_delegate_title', cfg)} {th.sym('dot')} {tid}", t["status"]),
        "",
    ]
    if meta.get("worktree"):
        out.extend(th.kv("worktree", str(meta.get("worktree")), label_width=10, value_color="muted"))
    for x in att:
        u = json.loads(x["usage"] or "{}")
        detail = f"{x['status']} {th.sym('dot')} {x['duration_s']}s {th.sym('dot')} in={u.get('input_total')} out={u.get('output')}"
        out.extend(th.wrap_item(th.status_icon(x["status"]), x["provider"], detail, name_width=12, detail_color=th.status_tone(x["status"])))
    if meta.get("diff"):
        out.append("")
        out.append(meta["diff"])
    elif meta.get("last_error"):
        out.append("")
        out.extend(th.wrap(meta["last_error"][-800:], indent=2, color="error"))
    print("\n".join(out))
    return 0 if t["status"] == "completed" else 3


_ACCOUNT_SOURCE_KEYS = {
    "primera observación: falta declarar la cuenta": "account_src_first",
    "huella asociada a la cuenta declarada": "account_src_linked",
    "ventana semanal renovada": "account_src_renewed",
    "la renovación semanal cambió antes de cumplirse: posible cambio de cuenta": "account_src_changed",
    "declarada por el usuario": "account_src_declared",
}


def cmd_account(a):
    """User-declared account label per provider. No credentials and no user system."""
    from .models import display_name
    _, store, cfg = ctx()
    th = term.current()
    out = [th.header(msg_text("cli_account_title", cfg), msg_text("cli_zero_tokens", cfg)), ""]
    if a.action == "set":
        if not (a.provider and a.label):
            raise PolicyError(msg_text("cli_err_account_usage", cfg))
        fp, cur = None, store.account(a.provider)
        if a.provider == "agy":
            acc = refresh_agy_safe(store) or {}
            fp = acc.get("fingerprint")
            cur = store.account("agy")
        if cur and cur["confirmed"] and cur["label"] == a.label and (fp is None or cur["fingerprint"] == fp):
            out.extend(th.wrap(msg_text("cli_account_unchanged", cfg, provider=a.provider, label=a.label), indent=2, color="muted"))
            out.append("")
        else:   # an account change resets observed quota: the previous one belonged to another account
            store.record_account(a.provider, a.label, fp, True, "declarada por el usuario")
    for prov in ("agy", "codex"):
        acc = store.account(prov)
        label = display_name(prov)
        if acc:
            confirmed = bool(acc["confirmed"])
            st = msg_text("cli_account_confirmed", cfg) if confirmed else msg_text("cli_account_unconfirmed", cfg)
            src_key = _ACCOUNT_SOURCE_KEYS.get(acc["source"])
            src = msg_text(src_key, cfg) if src_key else acc["source"]
            detail = f"{acc['label'] or '-'} {th.sym('dot')} {st} {th.sym('dot')} {src}"
            out.extend(th.wrap_item(th.icon("paid" if confirmed else "warn"), label, detail, name_width=10,
                                    detail_color="cyan" if confirmed else "warn"))
        else:
            undeclared = msg_text("cli_account_undeclared", cfg)
            hint = msg_text("cli_account_declare_hint", cfg, provider=prov)
            detail = f"{undeclared} {th.sym('dot')} {hint}"
            out.extend(th.wrap_item(th.icon("off"), label, detail, name_width=10, name_color="muted", detail_color="muted"))
    print("\n".join(out))


def cmd_follow(a):
    """Explicit optional stage on an existing task: compare (local, 0 tokens), critique, synthesize."""
    from .stages import compare, review_prompt
    home, store, cfg = ctx()
    if a.op != "compare":
        from .guard import check_nesting
        check_nesting(store)
    t, att = store.task(a.task)
    if not t:
        raise PolicyError(msg_text("cli_err_task_not_found", cfg, task=a.task))
    if a.op == "compare":
        cmp = compare(t, att)
        if a.json:
            print(json.dumps(cmp, ensure_ascii=False, indent=2))
            return 0
        th = term.current()
        out = [th.header(msg_text("cli_compare_title", cfg), t["id"]), ""]
        for ans in cmp.get("answers", []):
            meta = f"{ans.get('chars', 0)} chars {th.sym('dot')} {ans.get('duration_s')}s"
            out.extend(th.wrap_item(th.icon("local"), ans.get("provider", ""), meta, name_width=12, detail_color="muted"))
        if cmp.get("shared"):
            out.extend(["", *th.kv("shared", ", ".join(cmp["shared"]), label_width=10, value_color="cyan")])
        for prov, uniq in (cmp.get("unique") or {}).items():
            if uniq:
                out.extend(th.kv(prov, ", ".join(uniq), label_width=10, value_color="muted"))
        print("\n".join(out))
        return 0
    if not a.by:
        raise PolicyError(msg_text("cli_err_follow_by", cfg, op=a.op))
    (adapter,) = resolve_adapters([a.by], ad.registry(cfg))
    meta = json.loads(t["meta"] or "{}")
    data = meta.get("data", "personal")
    if not adapter.simulated:
        admit(cfg, adapter, data)
        pre_send_checks(store, cfg, adapter, a.use_reserve, allow_self=getattr(a, "allow_self", False))
    try:
        prompt = review_prompt(a.op, t, att, with_context=not a.no_context)
    except ValueError as e:
        raise PolicyError(str(e))
    model, _ = pick_model(cfg, adapter, a.op, a.model, a.effort)
    src_session = {k: meta[k] for k in ("project", "session") if meta.get(k)} or None
    task, attempts = _run_review(store, home, cfg, a.op, t, adapter, model, prompt, data, a.effort, a.timeout,
                                 session=src_session, automatic_audit=False)
    show(task, attempts, a.json, cfg=cfg)
    return 0 if task["status"] == "completed" else 3


def _run_review(store, home, cfg, op, source, adapter, model, prompt, data, effort, timeout,
                *, imgs=None, session=None, automatic_audit=None):
    from .runner import run_task
    served = start_local([adapter], cfg)
    if automatic_audit is None:
        automatic_audit = session is not None
    try:
        tid, aids = store.create_task(op, f"{'Auditoría' if automatic_audit else op} de {source['id']}", [{
            "provider": adapter.name, "model": model, "simulated": adapter.simulated,
            "prompt_sha": prompt_sha(prompt), "prompt_chars": len(prompt)}],
            meta={"data": data, "prompt": prompt, "source_task": source["id"], "effort": effort,
                  "automatic_audit": automatic_audit, **(session or {})}, parent_id=source["id"])
        print(msg_text("cli_review_task_created", cfg, task=tid, op=op, source=source["id"], provider=adapter.name), file=sys.stderr)
        return _run_with_progress(
            lambda: run_task(store, tid, [(aids[0], adapter, model)], prompt, home / "runs",
                             timeout_s=timeout or cfg["timeout_s"], opts={"effort": effort, "images": imgs}),
            [adapter.name],
            home / "runs",
            [aids[0]],
            cfg,
            non_streaming=not ad.supports_streaming(adapter),
        )
    finally:
        for service in served:
            service.close()


def _cmd_consumo_lazy(a):
    from .consumo import cmd as cmd_consumo
    return cmd_consumo(a)


def cmd_map(a):
    """Deterministic repository map (no inference)."""
    from .structure import build_map
    text = build_map(Path(a.repo or "."))
    if a.write:
        out = Path(a.write)
        out.write_text(text, encoding="utf-8")
        err_th = term.current(sys.stderr)
        for line in err_th.summary_lines(msg_text("cli_map_written", path=out, chars=len(text)), color="cyan"):
            print(line, file=sys.stderr)
    else:
        print(text)


def _date_ts(text):
    import datetime as dt
    try:
        return dt.datetime.strptime(text, "%Y-%m-%d").timestamp()
    except ValueError:
        raise PolicyError(msg_text("cli_err_invalid_date"))


def cmd_report(a):
    from .report import build, render as render_report
    _, store, cfg = ctx()
    days = a.days
    if a.since:      # count from the day real usage started, excluding build tests
        days = (time.time() - _date_ts(a.since)) / 86400
    rep = build(store, days)
    print(json.dumps(rep, ensure_ascii=False, indent=2) if a.json else render_report(rep, cfg, theme=term.current()))


def cmd_verdict(a):
    """Verdict on a task, from a human or Claude. Stored separately; the human verdict takes precedence if
    present. Claude's verdict requires a note so judgments from Synodia's builder remain auditable."""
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
        from .ficha_cli import al_terminar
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


def cmd_ui(a):
    from .ui import serve
    serve(a.port, open_browser=a.open)


def cmd_app(a):
    from . import app
    try:
        if a.shortcut is not None:
            folder = Path(a.shortcut) if a.shortcut else app.desktop()
            th = term.current()
            print("\n".join([
                th.header(msg_text("cli_app_title", cfg=None)),
                "",
                *th.summary_lines(msg_text("cli_shortcut_created", path=app.create_shortcut(folder, state_home())), color="cyan"),
            ]))
            return 0
        return app.run_app(a.port)
    except (SystemExit, OSError) as e:
        app.alert(str(e))
        return 1


def cmd_settings(a):
    """View global settings or update CLI/UI language (`synodia settings language en|es`)."""
    from . import messages, provider_setup
    from .local_models import profiles
    home, _, cfg = ctx()
    th = term.current()
    key = (a.key or "").strip().lower()
    if key in ("language", "idioma"):
        if a.value is None:
            lang = messages.language(cfg)
            print("\n".join([
                th.header(msg_text("cli_settings_title", cfg), msg_text("cli_zero_tokens", cfg)),
                "",
                *th.kv(msg_text("cli_settings_label_language", cfg), lang, label_width=14, value_color="cyan"),
                "",
                *th.summary_lines(msg_text("cli_settings_language_hint", cfg), color="muted"),
            ]))
            return 0
        val = a.value.strip().lower()
        if val not in ("en", "es"):
            raise PolicyError(msg_text("cli_settings_err_language", cfg, value=a.value))
        provider_setup.configure_language(home, val)
        new_cfg = load_config(home)
        print("\n".join([
            th.header(msg_text("cli_settings_title", new_cfg), msg_text("cli_zero_tokens", new_cfg)),
            "",
            *th.summary_lines(msg_text("cli_settings_language_saved", new_cfg, language=val), color="cyan"),
        ]))
        return 0
    if key:
        raise PolicyError(msg_text("cli_settings_err_unknown", cfg, setting=a.key))
    lang = messages.language(cfg)
    enabled = msg_text("cli_settings_enabled", cfg)
    disabled = msg_text("cli_settings_disabled", cfg)
    out = [
        th.header(msg_text("cli_settings_title", cfg), msg_text("cli_zero_tokens", cfg)),
        "",
        *th.kv(msg_text("cli_settings_label_language", cfg), lang, label_width=16, value_color="cyan"),
        *th.kv(msg_text("cli_settings_label_paid", cfg), enabled if cfg.get("allow_commercial") else disabled, label_width=16, value_color="cream" if cfg.get("allow_commercial") else "muted"),
        *th.kv(msg_text("cli_settings_label_auto_paid", cfg), enabled if cfg.get("auto_commercial") else disabled, label_width=16, value_color="cream" if cfg.get("auto_commercial") else "muted"),
        *th.kv(msg_text("cli_settings_label_local", cfg), str(len(profiles(cfg))), label_width=16, value_color="cream"),
        *th.kv(msg_text("cli_settings_label_config", cfg), str(home / "config.json"), label_width=16, value_color="muted"),
        "",
        *th.summary_lines(msg_text("cli_settings_language_hint", cfg), color="muted"),
    ]
    print("\n".join(out))
    return 0


def cmd_handoff(a):
    from .handoff import render as render_handoff
    _, store, cfg = ctx()
    text = render_handoff(store, ROOT, cfg=cfg)
    if a.write:
        private = ROOT / "privado"
        path = (private if private.is_dir() else ROOT) / "RELEVO.md"
        path.write_text(text, encoding="utf-8")
        th = term.current()
        print("\n".join([
            th.header(msg_text("cli_handoff_title", cfg), msg_text("cli_zero_tokens", cfg)),
            "",
            *th.summary_lines(msg_text("cli_handoff_written", cfg, path=path), color="cyan"),
        ]))
    else:
        print(text)


HELP_GROUPS: tuple[tuple[str, tuple[str, ...]], ...] = (
    ("cli_help_group_start", ("setup", "app", "ui", "check", "models", "settings", "init")),
    ("cli_help_group_ask", ("ask", "show", "list", "follow", "context", "verdict", "reassign", "cancel", "dismiss")),
    ("cli_help_group_agents", ("agent", "changes", "apply", "discard", "commit-task", "delegate", "plan", "orchestrator", "approve-plan", "permissions", "approvals")),
    ("cli_help_group_projects", ("project", "brief", "sessions", "chat", "search", "memory", "note", "map", "gh")),
    ("cli_help_group_quotas", ("quota", "usage", "report", "account", "statusline", "tools")),
    ("cli_help_group_maintenance", ("reconcile", "local", "local-models", "eval", "handoff")),
)

ESSENTIAL_COMMANDS: frozenset[str] = frozenset({
    "setup", "app", "ui", "check", "models", "settings", "init",
    "ask", "show", "list",
    "agent", "changes", "apply", "plan",
    "brief", "memory",
    "quota", "usage",
})

SPANISH_COMMAND_ALIASES: dict[str, str] = {
    "asistente": "setup",
    "ajustes": "settings",
    "agente": "agent",
    "cambios": "changes",
    "aplicar": "apply",
    "descartar": "discard",
    "commit-tarea": "commit-task",
    "orquestador": "orchestrator",
    "aprobar-plan": "approve-plan",
    "permisos": "permissions",
    "aprobaciones": "approvals",
    "proyecto": "project",
    "ficha": "brief",
    "buscar": "search",
    "consumo": "usage",
    "herramientas": "tools",
    "nuevo": "init",
}


def choice_map(mapping: dict[str, str], valid_display: str):
    """Return an argparse type callable that normalizes English and hidden Spanish values."""
    def _parse(value: str) -> str:
        key = value.strip()
        if key in mapping:
            return mapping[key]
        raise argparse.ArgumentTypeError(f"invalid choice: {value!r} (choose from {valid_display})")
    return _parse


def render_help(
    labels: dict[str, str],
    cmd_helps: dict[str, str],
    *,
    show_all: bool = False,
    theme: term.Theme | None = None,
) -> str:
    """Render Planetarium grouped help for `synodia --help` (essential ~16) and `--help all` (all)."""
    th = term.current() if theme is None else theme
    lines = [
        th.header(labels["cli_help_usage_line"]),
        "",
        *th.wrap(labels["cli_help_tagline"], indent=2, color="muted"),
    ]

    cmd_col = 14
    seen: set[str] = set()
    shown_count = 0
    for group_key, names in HELP_GROUPS:
        present = [n for n in names if n in cmd_helps and (show_all or n in ESSENTIAL_COMMANDS)]
        if not present:
            continue
        lines.append("")
        lines.append(th.section(labels[group_key]))
        for name in present:
            seen.add(name)
            shown_count += 1
            desc = cmd_helps[name]
            pad = max(2, cmd_col - len(name))
            head = f"  {th.style(name, 'cyan')}{' ' * pad}"
            avail = th.width - (2 + len(name) + pad)
            if avail >= 20 and len(th.safe(desc)) <= avail:
                lines.append(f"{head}{th.style(desc, 'cream')}")
            else:
                lines.extend(th.wrap_item(th.icon("local"), name, desc, name_width=12, name_color="cyan", detail_color="cream"))

    if show_all:
        extras = [n for n in cmd_helps if n not in seen]
        if extras:
            lines.append("")
            lines.append(th.section(labels["cli_help_group_maintenance"]))
            for name in extras:
                shown_count += 1
                lines.extend(th.wrap_item(th.icon("local"), name, cmd_helps[name], name_width=12, name_color="cyan", detail_color="cream"))

    lines.append("")
    lines.append(th.section(labels["cli_help_section_symbols"]))
    sym_pairs = [
        (th.icon("brand"), labels["cli_help_sym_brand"]),
        (th.icon("paid"), labels["cli_help_sym_paid"]),
        (th.icon("local"), labels["cli_help_sym_local"]),
        (th.icon("warn"), labels["cli_help_sym_warn"]),
        (th.icon("off"), labels["cli_help_sym_off"]),
        (th.icon("error"), labels["cli_help_sym_error"]),
        (th.icon("summary"), labels["cli_help_sym_summary"]),
    ]
    # Pack symbol legend cleanly across lines without exceeding th.width.
    sep = f"  {th.style(th.sym('dot'), 'faint')}  "
    sep_w = term.visible_len(sep)
    cur = "  "
    cur_w = 2
    for icon, lbl in sym_pairs:
        piece = f"{icon} {th.style(lbl, 'muted')}"
        pw = term.visible_len(piece)
        if cur_w > 2 and cur_w + sep_w + pw > th.width:
            lines.append(cur)
            cur = f"  {piece}"
            cur_w = 2 + pw
        else:
            if cur_w > 2:
                cur += sep + piece
                cur_w += sep_w + pw
            else:
                cur += piece
                cur_w += pw
    if cur_w > 2:
        lines.append(cur)

    lines.append("")
    lines.append(th.section(labels["cli_help_group_options"]))
    lines.extend(th.kv("--plain", labels["cli_help_plain"], label_width=13, value_color="muted"))
    lines.extend(th.kv("-h, --help", labels["cli_help_opt_help"], label_width=13, value_color="muted"))

    lines.append("")
    lines.append(th.section(labels["cli_help_section_example"]))
    examples = [
        ("synodia check", labels["cli_help_ex_check"]),
        (labels["cli_help_ex_ask_cmd"], labels["cli_help_ex_ask"]),
        ("synodia app", labels["cli_help_ex_app"]),
    ]
    ex_w = 36
    for cmd_s, desc in examples:
        if 2 + ex_w + 2 + len(th.safe(desc)) <= th.width:
            pad = " " * max(2, ex_w - len(cmd_s))
            lines.append(f"  {th.style(cmd_s, 'brass')}{pad}{th.style(desc, 'muted')}")
        else:
            lines.extend(th.wrap(cmd_s, indent=2, color="brass"))
            lines.extend(th.wrap(desc, indent=4, color="muted"))

    lines.append("")
    if not show_all and shown_count < len(cmd_helps):
        footer = labels["cli_help_footer_more"].format(shown=shown_count, total=len(cmd_helps))
    else:
        footer = labels["cli_help_footer"]
    lines.extend(th.summary_lines(footer, color="cream"))
    return "\n".join(lines) + "\n"


class _PlanetariumParser(argparse.ArgumentParser):
    """Root ArgumentParser that renders Planetarium grouped help on `synodia --help`."""

    def __init__(self, *args, labels: dict[str, str] | None = None, **kwargs):
        super().__init__(*args, **kwargs)
        self._synodia_labels = labels
        self._synodia_sub = None

    def format_help(self, *, show_all: bool = False) -> str:
        if self._synodia_labels is None or self._synodia_sub is None:
            return super().format_help()
        cmd_helps: dict[str, str] = {}
        for action in self._synodia_sub._choices_actions:
            cmd_helps[action.dest] = action.help or ""
        return render_help(self._synodia_labels, cmd_helps, show_all=show_all, theme=term.current())


def main(argv=None):
    from . import term
    labels = msg_catalog(installation_language())
    budget_type = choice_map(
        {"economic": "economico", "normal": "normal", "deep": "profundo",
         "economico": "economico", "profundo": "profundo"},
        "economic, normal, deep",
    )
    usage_by_type = choice_map(
        {"mode": "modo", "model": "modelo", "modo": "modo", "modelo": "modelo"},
        "mode, model",
    )
    verdict_val_type = choice_map(
        {"accepted": "aceptada", "rejected": "rechazada", "aceptada": "aceptada", "rechazada": "rechazada"},
        "accepted, rejected",
    )
    verdict_by_type = choice_map(
        {"human": "humano", "claude": "claude", "humano": "humano"},
        "human, claude",
    )

    p = _PlanetariumParser(prog="synodia", description=labels["cli_description"], labels=labels)
    p.add_argument("--plain", action="store_true", help=labels["cli_help_plain"])
    s = p.add_subparsers(dest="cmd", required=True)
    p._synodia_sub = s
    q = s.add_parser("ask", help=labels["cli_help_ask"])
    q.add_argument("prompt")
    q.add_argument("-p", "--provider", action="append",
                   help=labels["cli_help_ask_provider"])
    q.add_argument("--map", action="store_true", help=labels["cli_help_ask_map"])
    q.add_argument("--memory", nargs="?", const="synodia", metavar="PROJECT",
                   help=labels["cli_help_ask_memory"])
    q.add_argument("--prefer", choices=["auto", "local", "commercial"], default="auto", help=labels["cli_help_ask_preference"])
    q.add_argument("-m", "--model")
    q.add_argument("--auditor", help=labels["cli_help_ask_auditor"])
    q.add_argument("--auditor-model", help=labels["cli_help_ask_auditor_model"])
    q.add_argument("-f", "--file", action="append", help=labels["cli_help_ask_file"])
    q.add_argument("--tool", dest="herramienta", action="append", metavar="NAME",
                   help=labels["cli_help_ask_tool"])
    q.add_argument("--herramienta", dest="herramienta", action="append", help=argparse.SUPPRESS)
    q.add_argument("--image", dest="image", action="append", metavar="PATH",
                   help=labels["cli_help_ask_image"])
    q.add_argument("--imagen", dest="image", action="append", help=argparse.SUPPRESS)
    q.add_argument("--data", default="personal", help=labels["cli_help_ask_data"])
    q.add_argument("--timeout", type=float)
    q.add_argument("--json", action="store_true")
    q.add_argument("--use-reserve", action="store_true", help=labels["cli_help_ask_reserve"])
    q.add_argument("--allow-self", action="store_true",
                   help=labels["cli_help_ask_self"])
    q.add_argument("--find", help=labels["cli_help_ask_find"])
    q.add_argument("--effort", choices=["none", "low", "medium", "high", "xhigh", "max"],
                   help=labels["cli_help_ask_effort"])
    q.add_argument("--repo", help=labels["cli_help_ask_repo"])
    q.add_argument("--budget", type=int, help=labels["cli_help_ask_character_budget"])
    q.add_argument("--project", default="general", help=labels["cli_help_ask_project"])
    q.add_argument("--session", help=labels["cli_help_ask_session"])
    q.add_argument("--history-budget", dest="presupuesto", type=budget_type, metavar="{economic,normal,deep}",
                   help=labels["cli_help_ask_history_budget"])
    q.add_argument("--presupuesto", dest="presupuesto", type=budget_type, help=argparse.SUPPRESS)
    q.add_argument("--no-history", dest="no_history", action="store_true",
                   help=labels["cli_help_ask_no_history"])
    q.add_argument("--sin-historial", dest="no_history", action="store_true", help=argparse.SUPPRESS)
    q.add_argument("--continue", dest="continue_from", metavar="ATTEMPT",
                   help=labels["cli_help_ask_resume"])
    q.add_argument("--and", dest="more", action="append", metavar="QUESTION",
                   help=labels["cli_help_ask_additional_question"])
    q.add_argument("--y", dest="more", action="append", help=argparse.SUPPRESS)
    q.add_argument("--estimate", dest="estimate_only", action="store_true",
                   help=labels["cli_help_ask_estimate"])
    q.add_argument("--estimar", dest="estimate_only", action="store_true", help=argparse.SUPPRESS)
    q.set_defaults(fn=cmd_ask)

    x = s.add_parser("context", help=labels["cli_help_context"])
    x.add_argument("find", nargs="?", help=labels["cli_help_context_terms"])
    x.add_argument("--find", dest="find_opt", metavar="TERMS", help=labels["cli_help_context_terms"])
    x.add_argument("--question")
    x.add_argument("--repo"); x.add_argument("--budget", type=int)
    x.add_argument("--json", action="store_true"); x.set_defaults(fn=cmd_context)
    x = s.add_parser("show", help=labels["cli_help_show"]); x.add_argument("task"); x.add_argument("--json", action="store_true"); x.set_defaults(fn=cmd_show)
    x = s.add_parser("sessions", help=labels["cli_help_session_list"])
    x.set_defaults(fn=cmd_sessions)
    x = s.add_parser("list", help=labels["cli_help_list"]); x.add_argument("-n", type=int, default=15)
    x.add_argument("--pending", dest="pending", action="store_true", help=labels["cli_help_session_pending"])
    x.add_argument("--pendientes", dest="pending", action="store_true", help=argparse.SUPPRESS)
    x.add_argument("--since", dest="since", help=labels["cli_help_session_since"])
    x.add_argument("--desde", dest="since", help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_list)
    x = s.add_parser("cancel", help=labels["cli_help_cancel"]); x.add_argument("task"); x.set_defaults(fn=cmd_cancel)
    x = s.add_parser("reconcile", help=labels["cli_help_reconcile"]); x.set_defaults(fn=cmd_reconcile)
    x = s.add_parser("quota", help=labels["cli_help_quota"])
    x.add_argument("action", nargs="?", choices=["show", "set"], default="show"); x.add_argument("provider", nargs="?")
    x.add_argument("--remaining", type=float); x.add_argument("--window"); x.add_argument("--resets")
    x.add_argument("--source", default="observación manual del usuario")
    x.add_argument("--refresh", action="store_true"); x.set_defaults(fn=cmd_quota)
    x = s.add_parser("models", help=labels["cli_help_model_list"])
    x.add_argument("--refresh", action="store_true", help=labels["cli_help_model_refresh"])
    x.add_argument("--list", action="store_true", help=labels["cli_help_model_families"])
    x.set_defaults(fn=cmd_models)
    x = s.add_parser("note", help=labels["cli_help_note"])
    x.add_argument("action", choices=["add", "close", "list", "show"])
    x.add_argument("kind", nargs="?"); x.add_argument("text", nargs="?"); x.add_argument("--ref")
    x.add_argument("--project", default="synodia", help=labels["cli_help_note_project"])
    x.set_defaults(fn=cmd_note)
    x = s.add_parser("dismiss", help=labels["cli_help_dismiss"])
    x.add_argument("task"); x.add_argument("--reason", required=True); x.set_defaults(fn=cmd_dismiss)
    x = s.add_parser("local", help=labels["cli_help_local"])
    x.add_argument("name", choices=["qwen-iq4"]); x.set_defaults(fn=cmd_local)
    x = s.add_parser("check", help=labels["cli_help_check"])
    x.set_defaults(fn=cmd_check)
    x = s.add_parser("settings", aliases=["ajustes"], help=labels["cli_help_settings"])
    x.add_argument("key", nargs="?", metavar="SETTING", help=labels["cli_help_settings_key"])
    x.add_argument("value", nargs="?", metavar="VALUE", help=labels["cli_help_settings_value"])
    x.set_defaults(fn=cmd_settings)
    x = s.add_parser("memory", help=labels["cli_help_memory"])
    x.add_argument("action", choices=["brief", "pending", "accept", "reject"])
    x.add_argument("task", nargs="?", help=labels["cli_help_memory_task"])
    x.add_argument("--project", default="synodia"); x.add_argument("--budget", type=int, default=3000)
    x.set_defaults(fn=cmd_memory)
    x = s.add_parser("reassign", help=labels["cli_help_reassign"])
    x.add_argument("task"); x.add_argument("--to", required=True); x.add_argument("--attempt")
    x.add_argument("-m", "--model"); x.add_argument("--timeout", type=float); x.add_argument("--json", action="store_true")
    x.add_argument("--use-reserve", action="store_true"); x.add_argument("--allow-self", action="store_true")
    x.set_defaults(fn=cmd_reassign)
    x = s.add_parser("delegate", help=labels["cli_help_delegate"])
    x.add_argument("--repo", required=True); x.add_argument("--file", required=True)
    x.add_argument("--function", required=True); x.add_argument("--instruction", required=True)
    x.add_argument("--tests", required=True, help=labels["cli_help_delegate_tests"])
    x.add_argument("--test-hint", help=labels["cli_help_delegate_test_file"])
    x.add_argument("-p", "--provider", default="auto", help=labels["cli_help_delegate_provider"])
    x.add_argument("-m", "--model")
    x.add_argument("--base"); x.add_argument("--max-attempts", type=int, default=2)
    x.add_argument("--data", default="personal"); x.add_argument("--use-reserve", action="store_true")
    x.add_argument("--allow-self", action="store_true")
    x.add_argument("--effort", help=labels["cli_help_delegate_effort"])
    x.set_defaults(fn=cmd_delegate)
    x = s.add_parser("account", help=labels["cli_help_account"])
    x.add_argument("action", nargs="?", choices=["show", "set"], default="show")
    x.add_argument("provider", nargs="?"); x.add_argument("label", nargs="?"); x.set_defaults(fn=cmd_account)
    x = s.add_parser("follow", help=labels["cli_help_follow"])
    x.add_argument("task"); x.add_argument("--op", required=True, choices=["compare", "critique", "synthesize"])
    x.add_argument("--by"); x.add_argument("-m", "--model"); x.add_argument("--effort")
    x.add_argument("--no-context", action="store_true", help=labels["cli_help_follow_no_context"])
    x.add_argument("--timeout", type=float); x.add_argument("--json", action="store_true")
    x.add_argument("--use-reserve", action="store_true"); x.add_argument("--allow-self", action="store_true")
    x.set_defaults(fn=cmd_follow)
    x = s.add_parser("map", help=labels["cli_help_map"])
    x.add_argument("--repo"); x.add_argument("--write", metavar="FILE"); x.set_defaults(fn=cmd_map)
    x = s.add_parser("usage", aliases=["consumo"], help=labels["cli_help_usage"])
    x.add_argument("--days", dest="days", type=float)
    x.add_argument("--dias", dest="days", type=float, help=argparse.SUPPRESS)
    x.add_argument("--json", action="store_true")
    x.add_argument("--by", dest="by", type=usage_by_type, metavar="{mode,model}", help=labels["cli_help_usage_view"])
    x.add_argument("--por", dest="by", type=usage_by_type, help=argparse.SUPPRESS)
    x.set_defaults(fn=_cmd_consumo_lazy)
    x = s.add_parser("report", help=labels["cli_help_report"])
    x.add_argument("--days", dest="days", type=float, default=7)
    x.add_argument("--dias", dest="days", type=float, help=argparse.SUPPRESS)
    x.add_argument("--json", action="store_true")
    x.add_argument("--since", dest="since", help=labels["cli_help_report_since"])
    x.add_argument("--desde", dest="since", help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_report)
    x = s.add_parser("verdict", help=labels["cli_help_verdict"])
    x.add_argument("task")
    x.add_argument("value", type=verdict_val_type, metavar="{accepted,rejected}")
    x.add_argument("--note")
    x.add_argument("--attempt", dest="attempt", help=labels["cli_help_verdict_attempt"])
    x.add_argument("--intento", dest="attempt", help=argparse.SUPPRESS)
    x.add_argument("--by", dest="by", type=verdict_by_type, default="humano", metavar="{human,claude}",
                   help=labels["cli_help_verdict_reviewer"])
    x.add_argument("--por", dest="by", type=verdict_by_type, help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_verdict)
    x = s.add_parser("ui", help=labels["cli_help_web_ui"])
    x.add_argument("--port", type=int, default=18800); x.add_argument("--open", action="store_true")
    x.set_defaults(fn=cmd_ui)
    x = s.add_parser("app", help=labels["cli_help_desktop_app"])
    x.add_argument("--port", type=int, default=18800)
    x.add_argument("--shortcut", dest="shortcut", nargs="?", const="", metavar="FOLDER",
                   help=labels["cli_help_app_shortcut"])
    x.add_argument("--acceso-directo", dest="shortcut", nargs="?", const="", help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_app)
    from . import agent                     # agent, changes, apply, discard, approve-plan, permissions, approvals
    local = s.add_parser("local-models", help=labels["cli_help_local_models"])
    local.add_argument("action", nargs="?", help=labels["cli_help_local_models_action"])
    local.add_argument("target", nargs="?", help=labels["cli_help_local_models_target"])
    local.add_argument("--name", help=labels["cli_help_local_models_name"])
    local.add_argument("--url", help=labels["cli_help_local_models_url"])
    local.add_argument("--style", choices=["ollama", "openai"], help=labels["cli_help_local_models_style"])
    local.add_argument("--vision", action="store_true", help=labels["cli_help_local_models_vision"])
    local.add_argument("--discover", nargs="?", const="__ALL__", metavar="URL", help=labels["cli_help_local_models_discover"])
    local.add_argument("--json", action="store_true", help=labels["cli_help_local_models_json"])
    local.set_defaults(fn=cmd_local_models)
    agent.register(s)
    from . import commit_tarea
    commit_tarea.register(s)
    from . import orquestar
    orquestar.register(s)
    from . import proyectos_cli          # project, chat, search
    proyectos_cli.register(s)
    from . import ficha_cli
    ficha_cli.register(s)
    from . import eval_recuerda
    eval_recuerda.register(s)
    from . import asistente; asistente.register(s)
    from . import setup_cli; setup_cli.register(s)
    from . import statusline; statusline.register(s)
    from . import herramientas_cli; herramientas_cli.register(s)     # tools (table and audit) and gh
    x = s.add_parser("handoff", help=labels["cli_help_handoff"]); x.add_argument("--write", action="store_true"); x.set_defaults(fn=cmd_handoff)
    raw_args = list(sys.argv[1:] if argv is None else argv)
    # Allow --plain anywhere on the command line (except inside `synodia gh` passthrough args).
    first_pos = next((tok for tok in raw_args if not tok.startswith("-")), None)
    want_plain = False
    if "--plain" in raw_args and first_pos != "gh":
        sep_idx = raw_args.index("--") if "--" in raw_args else len(raw_args)
        if "--plain" in raw_args[:sep_idx]:
            want_plain = True
            raw_args = ["--plain"] + [t for i, t in enumerate(raw_args) if not (i < sep_idx and t == "--plain")]
    prev_plain = term.set_plain(want_plain)
    try:
        non_plain = [t for t in raw_args if t != "--plain"]
        if non_plain in (["--help", "all"], ["-h", "all"], ["all", "--help"], ["all", "-h"]):
            print(p.format_help(show_all=True), end="")
            raise SystemExit(0)
        a = p.parse_args(raw_args)
        term.set_plain(bool(getattr(a, "plain", False)))
        return a.fn(a) or 0
    except PolicyError as e:
        err_th = term.current(sys.stderr)
        for line in err_th.wrap_item(err_th.icon("error"), msg_text("cli_rejected_word"), str(e), name_width=9, name_color="error", detail_color="cream"):
            print(line, file=sys.stderr)
        return 2
    finally:
        term.set_plain(prev_plain)
