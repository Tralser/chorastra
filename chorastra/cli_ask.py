"""Interactive query execution (`ask`), live progress, audit follow-up, and `follow` commands."""
from __future__ import annotations

import json
import os
import sys
import threading
import time
from pathlib import Path

from . import adapters as ad
from . import term
from .cli_common import (
    CONTEXT_RULE,
    _choose_symbols,
    context_budget,
    ctx,
    find_terms,
    pick_model,
    pre_send_checks,
    refresh_agy_safe,
    refresh_official,
    CLAUDE_TTL_S,
    resolve_adapters,
    start_local,
)
from .cli_tasks import show
from .messages import plural as msg_plural, text as msg_text
from .policy import PolicyError, admit, build_context, check_vision, prompt_sha


def _note_err(text: str, color: str = "muted") -> None:
    th = term.current(sys.stderr)
    for line in th.wrap(text, indent=2, color=color):
        print(line, file=sys.stderr)


def _around_chars(a, store, cfg, home, excluded) -> int:
    """Characters that memory, history and project knowledge will add around the question (0 tokens)."""
    from .sessions import memoria_proyecto, paquete_sesion, valid
    total = len(getattr(a, "handoff", None) or "")
    if a.memory and "memory" not in excluded:
        total += cfg.get("memory_char_budget", 3000)
    if a.session and valid(a.session) and valid(a.project):
        if "history" in excluded:
            total += len(memoria_proyecto(home, a.project, store, a.prompt, exclude=excluded) or "")
        else:
            total += paquete_sesion(store, cfg, home, a.project, a.session, a.prompt, a.presupuesto,
                                    exclude=excluded, en_seco=True)["chars"]
        if "knowledge" not in excluded:
            from .projects import seleccionar_conocimiento
            total += seleccionar_conocimiento(home, a.project, a.prompt, cfg.get("knowledge_char_budget", 4000))["chars"]
    return total


def _file_chars(a, cfg, excluded) -> int:
    """Characters of the files named in the request, as they would be attached without any provider's limit."""
    if "files" in excluded:
        return 0
    from .mentions import resolve_mentions
    budget = cfg["context_char_budget"]
    return (len(build_context(list(a.file or []), budget)[0])
            + resolve_mentions(a.prompt, Path(a.repo or ".").resolve(), budget, cfg, strict=False)["total_chars"])


def cmd_ask(a, *, stream_runner=None):
    home, store, cfg = ctx()
    note = (lambda _text: None) if getattr(a, "quiet", False) else _note_err     # the console shows only the answer
    from .guard import check_nesting
    check_nesting(store)
    if getattr(a, "template", None) is not None:
        from . import templates
        if a.prompt is not None:
            raise PolicyError(msg_text("template_prompt_conflict", cfg))
        a.prompt = templates.expand(store, a.project, a.template, templates.cli_values(a.var, cfg), cfg)
    elif getattr(a, "var", None):
        raise PolicyError(msg_text("template_var_requires_template", cfg))
    elif a.prompt == "-":
        a.prompt = sys.stdin.read()
    if not (a.prompt or "").strip():
        raise PolicyError(msg_text("cli_err_empty_prompt", cfg))
    if getattr(a, "more", None):          # multiple questions, one call, one fixed overhead
        from .usage import group_questions
        a.prompt = group_questions([a.prompt] + a.more)
        note(msg_text("cli_grouped_questions", cfg, count=len(a.more) + 1))
    resume = None
    if a.continue_from:   # resume native session from a previous attempt to reuse provider cache
        prev = store.query("SELECT provider, native_id, status FROM attempts WHERE id=?", (a.continue_from,))
        if not prev or not prev[0]["native_id"]:
            raise PolicyError(msg_text("cli_err_no_native_session", cfg, attempt=a.continue_from))
        if a.provider and a.provider != [prev[0]["provider"]]:
            raise PolicyError(msg_text("cli_err_resume_same_provider", cfg))
        if prev[0]["provider"] in ("agy", "agy-claude"):   # resuming in agy cost more than starting fresh
            _note_err(msg_text("cli_warn_agy_resume", cfg), color="warn")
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
                _note_err(msg_text("cli_estimate_paid_disabled_note", cfg, provider=auditor.name), color="warn")
    excluded = set(getattr(a, "exclude", None) or ())
    if a.no_history:
        excluded.add("history")
    around = _around_chars(a, store, cfg, home, excluded) if a.provider[0] in ("auto", "agy", "agy-claude") or len(a.provider) > 1 else 0
    route_reasons = None
    if a.provider[0] == "auto":
        from .router import route
        n = int(a.provider[1]) if len(a.provider) > 1 and a.provider[1].isdigit() else 1
        if cfg.get("auto_commercial") is True:        # otherwise no plan can be chosen, so none is read
            if cfg.get("account_check", True) and ad.Antigravity().available():
                refresh_agy_safe(store, cfg.get("account_check_ttl_s", 60))   # if it fails, agy has no observed
            refresh_official(store, cfg, ("claude",), ttl_s=CLAUDE_TTL_S)
        # quota and pre_send_checks requires an observation again before sending anything
        adapters, route_reasons = route(store, cfg, ad.registry(cfg), a.data, n=n, prefer=a.prefer,
                                       kind="council" if n > 1 else "ask", images=len(imgs),
                                       chars=len(a.prompt) + around + _file_chars(a, cfg, excluded))
        note(msg_text("cli_routed", cfg, reasons="; ".join(route_reasons)))
    else:
        adapters = resolve_adapters(a.provider, ad.registry(cfg), cfg)
    from .images import TOKENS_PER_IMAGE_MAX, prompt_note
    if a.herramienta:                    # enabled for this call only, warning about fixed overhead first
        from .tools import aviso, flags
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
                _note_err(msg_text("cli_estimate_paid_disabled_note", cfg, provider=x.name), color="warn")
    files, selection = list(a.file or []), None
    destinations = [*adapters, auditor] if auditor else adapters
    budget = context_budget(cfg, destinations, a.prompt, around)
    if budget < cfg["context_char_budget"]:
        _note_err(msg_text("cli_context_capped_agy", cfg, budget=budget), color="warn")
    mention_res = {"items": [], "text": "", "total_chars": 0}
    repo_root = Path(a.repo or ".").resolve()
    if "files" not in excluded:
        from .mentions import resolve_mentions
        if a.find and a.find.strip().lower() == "auto":
            from .context import QUOTED, CODEISH
            if not (QUOTED.findall(a.prompt) + CODEISH.findall(a.prompt)):
                chosen = _choose_symbols(a.prompt, repo_root)
                if chosen:
                    a.find = ",".join(chosen)
                else:
                    print(msg_text("cli_no_clear_symbols", cfg), file=sys.stderr)
                    a.find, a.map = None, True
        if a.find:
            from .context import select
            selection = select(repo_root, find_terms(a.find, a.prompt, repo_root), min(a.budget or budget, budget))
            files += [str(repo_root / c["spec"]) for c in selection["chosen"]]
            if selection["omitted"]:
                print(msg_text("cli_omitted_budget", cfg, count=len(selection["omitted"]),
                               specs=", ".join(o["spec"] for o in selection["omitted"])), file=sys.stderr)
        if a.map:
            from .structure import build_map
            mp = home / "maps" / "mapa.md"
            mp.parent.mkdir(parents=True, exist_ok=True)
            mp.write_text(build_map(Path(a.repo or ".")), encoding="utf-8")
            files.insert(0, str(mp))
        mention_res = resolve_mentions(a.prompt, repo_root, budget, cfg, strict=True)
        if mention_res["items"]:
            attached = ", ".join(f"{m['raw']} (~{m['tokens']} tok)" for m in mention_res["items"])
            note(msg_text("cli_mentions_attached", cfg, items=attached))
        checks_block = ""
        if getattr(a, "with_checks", False):
            from .project_tests import project_failures
            chk = project_failures(home, a.project, repo_root)
            if not chk["configured"]:
                print(msg_text("checks_not_configured", cfg), file=sys.stderr)
            elif chk["ok"]:
                print(msg_text("checks_all_passed", cfg, duration=chk["duration_s"]), file=sys.stderr)
            else:
                checks_block = f"## Current check failures ({chk['command']}, exit {chk['rc']})\n{chk['summary']}"
                print(msg_text("cli_checks_attached", cfg, rc=chk["rc"], tokens=len(checks_block) // 4), file=sys.stderr)
        context, refs = build_context(files, max(0, budget - mention_res["total_chars"] - len(checks_block)) if (mention_res["total_chars"] or checks_block) else budget)
        if mention_res["text"]:
            context = f"{context}\n\n{mention_res['text']}" if context else mention_res["text"]
            for m in mention_res["items"]:
                if m["chars"]:
                    refs.append({"mention": m["raw"], "path": m.get("path"), "chars": m["chars"]})
        if checks_block:
            context = f"{context}\n\n{checks_block}" if context else checks_block
            refs.append({"checks": True, "chars": len(checks_block)})
        if selection and selection["omitted"]:
            context += "\n\nOmitted due to budget (ask if needed): " + \
                       ", ".join(o["spec"] for o in selection["omitted"])
    else:
        context, refs = "", []
    files_chars = len(context)
    handoff_clean = (getattr(a, "handoff", None) or "").strip()
    task_for_prompt = f"Previous step summary:\n{handoff_clean}\n\nTask:\n{a.prompt}" if handoff_clean else a.prompt
    prompt = task_for_prompt + (CONTEXT_RULE + f"\n\nAttached context (verifiable references):\n{context}"
                                if context else "") + (prompt_note(imgs) if imgs else "")
    hist = None
    inst_chars = mem_chars = kn_chars = hist_chars = 0
    if a.session:                     # bounded session summary, not the full history
        from .sessions import memoria_partes, memoria_proyecto, valid
        if not (valid(a.session) and valid(a.project)):
            raise PolicyError(msg_text("cli_err_invalid_project_or_session", cfg))
        mparts = memoria_partes(home, a.project, store, a.prompt)
        inst_chars = len(mparts["instructions"])
        mem_chars = len("\n\n".join(x for x in (mparts["brief"], mparts["memory"]) if x))
        prefix_parts = []
        if "history" not in excluded:          # layered memory; full history stays local
            from .layers import ratio
            from .sessions import paquete_sesion
            pk = paquete_sesion(store, cfg, home, a.project, a.session, a.prompt, a.presupuesto,
                                 exclude=excluded, en_seco=a.estimate_only)
            if pk.get("compaction_data"):
                from .chat_compaction import check_destination
                for destination in destinations:
                    check_destination(cfg, destination, pk["compaction_data"])
            hist_chars = sum(v for k, v in pk["capas"].items() if k != "memoria")
            hist = {"tasks": pk["literal_ids"] + pk["recuperados_ids"], "chars": pk["chars"], "capas": pk["capas"],
                    "presupuesto": pk["presupuesto"], "resumen": pk["resumen"], "completo_chars": pk["completo_chars"],
                    "resumen_error": pk.get("resumen_error"), "compaction": pk.get("compaction")}
            if pk["text"]:
                prefix_parts.append(pk["text"])
                r = ratio(pk)
                ratio_str = msg_text("cli_session_ratio", cfg, pct=f"{r:.0%}") if r is not None else ""
                note(msg_text("cli_session_summary", cfg, project=a.project, session=a.session,
                                   chars=pk["chars"], tokens=pk["chars"] // 4, ratio=ratio_str))
                if pk.get("resumen_error"):
                    _note_err(msg_text("cli_warn_local_summary", cfg, error=pk["resumen_error"]), color="warn")
        else:
            mem_only = memoria_proyecto(home, a.project, store, a.prompt, exclude=excluded)
            if mem_only:
                prefix_parts.append(mem_only)
        if "knowledge" not in excluded:
            from .projects import seleccionar_conocimiento        # snippets selected for the question
            import re as _re
            active_paths: list[str] = []
            for fpath in files:
                fp_str = _re.sub(r":\d+(?:-\d+)?$", "", str(fpath))
                try:
                    rel = Path(fp_str).resolve().relative_to(repo_root).as_posix()
                    active_paths.append(rel)
                except (OSError, ValueError):
                    active_paths.append(Path(fp_str).name)
            for m in mention_res["items"]:
                if m.get("path"):
                    active_paths.append(str(m["path"]))
            kn = seleccionar_conocimiento(
                home, a.project, a.prompt, cfg.get("knowledge_char_budget", 4000),
                active_paths=active_paths or None,
            )
            kn_chars = kn["chars"]
            if kn["text"]:
                prefix_parts.append(kn["text"])
                if hist is not None:
                    hist["conocimiento"] = kn["fragmentos"]
                note(msg_text("cli_project_knowledge_attached", cfg, count=len(kn["fragmentos"]), chars=kn["chars"]))
        if prefix_parts:
            prompt = "\n\n".join(prefix_parts) + "\n\n## Current question\n" + prompt
    memo = None
    if a.memory:
        from .memory import brief, MEMORY_RULE
        if "memory" not in excluded:
            memo = brief(store, a.memory, a.prompt, cfg.get("memory_char_budget", 3000), cfg=cfg)
            mem_chars += len(memo["text"])
            prompt += f"\n\n{memo['text']}{MEMORY_RULE}"
            note(msg_text("cli_memory_attached", cfg, included=len(memo["included"]), total=memo["notes_total"],
                               tokens=memo["tokens_est"]))
    elif a.session:              # in a chat, memory is already in the package; only ask to propose new items
        from .memory import MEMORY_RULE
        prompt += MEMORY_RULE
    if context and a.effort is None and any(x.commercial for x in adapters):
        a.effort = cfg.get("context_effort", "low")   # bounded question with attached context
        note(msg_text("cli_effort_context_rule", cfg, effort=a.effort))
    if a.model and len(adapters) > 1:
        raise PolicyError(msg_text("cli_err_model_single_provider", cfg))
    kind = "council" if len(adapters) > 1 else "ask"
    a.models = [pick_model(cfg, x, kind, a.model, a.effort) for x in adapters]
    for x, (m, src) in zip(adapters, a.models):
        if x.commercial:
            note(msg_text("cli_model_chosen", cfg, provider=x.name,
                               model=m or msg_text("cli_model_client_choice", cfg), source=src))
    audit_model = pick_model(cfg, auditor, "critique", a.auditor_model, a.effort)[0] if auditor else None
    if auditor and auditor.name == adapters[0].name:
        if not (a.models[0][0] and audit_model and a.models[0][0] != audit_model):
            raise PolicyError(msg_text("cli_err_audit_different_model", cfg))
    if auditor and a.estimate_only:
        note(msg_text("cli_audit_estimate_note", cfg))
    breakdown = [
        {"key": "instructions", "chars": 0 if "instructions" in excluded else inst_chars,
         "tokens": 0 if "instructions" in excluded else inst_chars // 4,
         "excluded": "instructions" in excluded},
        {"key": "memory", "chars": 0 if "memory" in excluded else mem_chars,
         "tokens": 0 if "memory" in excluded else mem_chars // 4,
         "excluded": "memory" in excluded},
        {"key": "knowledge", "chars": 0 if "knowledge" in excluded else kn_chars,
         "tokens": 0 if "knowledge" in excluded else kn_chars // 4,
         "excluded": "knowledge" in excluded},
        {"key": "history", "chars": 0 if "history" in excluded else hist_chars,
         "tokens": 0 if "history" in excluded else hist_chars // 4,
         "excluded": "history" in excluded},
        {"key": "files", "chars": files_chars, "tokens": files_chars // 4,
         "excluded": "files" in excluded},
        {"key": "prompt", "chars": len(a.prompt), "tokens": len(a.prompt) // 4,
         "excluded": False},
    ]
    from .usage import preview
    if preview(a, store, adapters, prompt, cfg, breakdown=breakdown):     # estimated cost; --estimate sends nothing
        return 0
    served = start_local(adapters, cfg)      # Strata on demand; shut down on exit (finally)
    try:
        return _ask_run(a, store, cfg, home, adapters, prompt, resume, route_reasons, selection, refs, memo, hist,
                        imgs, auditor, audit_model, stream_runner=stream_runner)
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
    """Parse optional CHORASTRA_PROGRESS_STEP='n/total' passed by `chorastra plan run`."""
    raw = os.environ.get("CHORASTRA_PROGRESS_STEP", "").strip()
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
             imgs=None, auditor=None, audit_model=None, *, stream_runner=None):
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
              **({"handoff": (getattr(a, "handoff", None) or "").strip()} if (getattr(a, "handoff", None) or "").strip() else {}),
              **({"audit": {"provider": auditor.name, "model": audit_model, "status": "pending"}} if auditor else {})})
    err_th = term.current(sys.stderr)
    from .runner import run_task
    from . import cli as _cli
    use_stream = stream_runner is not None and len(adapters) == 1 and not auditor and not a.json
    if not getattr(a, "quiet", False):
        for line in err_th.wrap(msg_plural("cli_task_created", len(adapters), cfg, task=tid), indent=2, color="muted"):
            print(line, file=sys.stderr)
    if use_stream:
        task, attempts = stream_runner(
            store, tid, aids[0], adapters[0], a.models[0][0], prompt, home, cfg, a,
            opts={"resume": resume, "effort": a.effort, "images": imgs},
        )
    else:
        task, attempts = _cli._run_with_progress(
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
    props = record_proposals(store, attempts, a.memory or (a.project if a.session else None) or "chorastra")
    if auditor:
        rc = _audit_after_ask(a, store, cfg, home, task, attempts, auditor, audit_model, imgs)
    elif use_stream:
        rc = 0 if task["status"] == "completed" else 3
    else:
        show(task, attempts, a.json, cfg=cfg, compact=getattr(a, "quiet", False))
        rc = 0 if task["status"] == "completed" else 3
    if props and not getattr(a, "quiet", False):
        for line in err_th.wrap(msg_text("cli_pending_proposals_hint", cfg, count=len(props)), indent=2, color="warn"):
            print(line, file=sys.stderr)
    return rc


def _audit_after_ask(a, store, cfg, home, task, attempts, auditor, model, imgs):
    from .stages import answers, review_prompt

    quiet = getattr(a, "quiet", False)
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
                imgs=imgs, session={"project": a.project, "session": a.session} if a.session else {}, quiet=quiet,
            )
            status = audit_task["status"]
        except (OSError, PolicyError, ValueError) as exc:
            error = str(exc)
    else:
        error = msg_text("cli_err_audit_no_answer", cfg)

    verdict = None
    if audit_attempts:
        from .stages import parse_audit_verdict
        last_out = audit_attempts[-1].get("output") or ""
        verdict = parse_audit_verdict(last_out)
    audit = {"provider": auditor.name, "model": model, "status": status,
             "task": audit_task["id"] if audit_task else None, "error": error,
             **({"verdict": verdict} if verdict else {})}
    store.set_meta(task["id"], "audit.result", audit=audit)
    task, _ = store.task(task["id"])
    if a.json:
        print(json.dumps({"task": task, "attempts": attempts, "audit": audit,
                          "audit_attempts": audit_attempts}, ensure_ascii=False, indent=2))
    else:
        show(task, attempts, cfg=cfg, compact=quiet)
        if audit_task:
            show(audit_task, audit_attempts, cfg=cfg, compact=quiet)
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
                *, imgs=None, session=None, automatic_audit=None, quiet=False):
    from .runner import run_task
    served = start_local([adapter], cfg)
    if automatic_audit is None:
        automatic_audit = session is not None
    try:
        title = msg_text("cli_review_title_audit" if automatic_audit else f"cli_review_title_{op}", cfg, task=source["id"])
        tid, aids = store.create_task(op, title, [{
            "provider": adapter.name, "model": model, "simulated": adapter.simulated,
            "prompt_sha": prompt_sha(prompt), "prompt_chars": len(prompt)}],
            meta={"data": data, "prompt": prompt, "source_task": source["id"], "effort": effort,
                  "automatic_audit": automatic_audit, **(session or {})}, parent_id=source["id"])
        if not quiet:
            _note_err(msg_text("cli_review_task_created", cfg, task=tid, op=op, source=source["id"], provider=adapter.name))
        from . import cli as _cli
        return _cli._run_with_progress(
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
