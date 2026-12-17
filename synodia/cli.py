"""Interfaz de línea de comandos mínima. `python -m synodia --help`."""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import time
from pathlib import Path

from . import adapters as ad
from .handoff import render, usage_by_provider
from .policy import PolicyError, admit, build_context, check_vision, load_config, state_home, prompt_sha
from .runner import pid_alive, run_task
from .store import Store

ROOT = Path(__file__).resolve().parent.parent
CONTEXT_RULE = ("\n\nResponde solo con el contexto adjunto; no uses herramientas ni abras archivos. "
                "Si te falta información, nombra la referencia exacta (ruta:líneas) que necesitas.")


def ctx():
    home = state_home()
    return home, Store(home / "synodia.db"), load_config(home)


def cfg_reserve():
    return load_config(state_home()).get("quota_reserve_pct", 5)


def pick_model(cfg, adapter, kind, user_model, effort):
    """D20: (modelo enviado, origen). -m del usuario > regla por tipo de trabajo > elección del cliente."""
    rule = (cfg.get("model_defaults") or {}).get(adapter.name) or {}
    wanted, src = (user_model, "pedido") if user_model else ((rule.get(kind) or rule.get("*")), "regla")
    try:
        m = adapter.resolve_model(wanted, effort)
    except ValueError as e:
        raise PolicyError(str(e))
    return m, (src if wanted else ("predeterminado" if m else "cliente"))


def resolve_adapters(names, reg):
    out = []
    for n in names:
        if n.startswith("fake"):   # fake[:comportamiento] — solo pruebas, queda marcado como simulado
            _, _, beh = n.partition(":")
            out.append(ad.Fake(n, beh or "ok"))
        elif n in reg:
            out.append(reg[n])
        else:
            raise PolicyError(f"Proveedor desconocido: {n}")
    return out


AGY_MARGIN = 6000      # reglas, nota de omitidos, imágenes y comillas de Windows que se suman al prompt


def context_budget(cfg: dict, adapters, prompt: str) -> int:
    """V8: agy recibe el prompt por argumento (límite de Windows); con --find auto el contexto pasaba ese límite y la
    consulta se rechazaba. Con agy entre los destinos, el presupuesto se acota para que quepa."""
    budget = cfg["context_char_budget"]
    if any(isinstance(x, ad.Antigravity) for x in adapters):
        budget = max(2000, min(budget, ad.AGY_ARG_LIMIT - len(prompt) - AGY_MARGIN))
    return budget


def cmd_ask(a):
    home, store, cfg = ctx()
    from .guard import check_nesting
    check_nesting(store)
    if getattr(a, "more", None):          # D25: varias preguntas, una llamada, un solo coste fijo
        from .consumo import group_questions
        a.prompt = group_questions([a.prompt] + a.more)
        print(f"{len(a.more) + 1} preguntas agrupadas en una sola llamada (un coste fijo)", file=sys.stderr)
    resume = None
    if a.continue_from:   # reanudar la sesión nativa de un intento previo: aprovecha la caché del proveedor
        prev = store.query("SELECT provider, native_id, status FROM attempts WHERE id=?", (a.continue_from,))
        if not prev or not prev[0]["native_id"]:
            raise PolicyError(f"{a.continue_from} no tiene sesión nativa reanudable.")
        if a.provider and a.provider != [prev[0]["provider"]]:
            raise PolicyError("Una sesión solo se reanuda con su mismo proveedor.")
        if prev[0]["provider"] in ("agy", "agy-claude"):   # D8/D27: en agy reanudar costó más que empezar
            print("aviso: en agy reanudar costó 17,5K frente a 13,9K de una consulta nueva con contexto (D8)",
                  file=sys.stderr)
        a.provider, resume = [prev[0]["provider"]], prev[0]["native_id"]
    if not a.provider:
        raise PolicyError("Elige proveedor con -p (auto, codex, agy, claude, ollama, qwen-4b, gpt-oss, qwen-iq4).")
    if len(set(a.provider)) != len(a.provider):
        raise PolicyError("Proveedor repetido en la misma consulta.")
    imgs = ask_images(a, cfg)      # se validan antes de elegir: sin visión no hay proveedor posible
    auditor = None
    if a.auditor_model and not a.auditor:
        raise PolicyError("--auditor-model requiere --auditor.")
    if a.auditor:
        if len(a.provider) != 1 or a.provider[0] == "auto" or resume:
            raise PolicyError("Auditoría requiere un ejecutor explícito y una consulta nueva.")
        (auditor,) = resolve_adapters([a.auditor], ad.registry(cfg))
        check_vision(auditor, len(imgs))
        if not auditor.simulated:
            admit(cfg, auditor, a.data, len(imgs))
            pre_send_checks(store, cfg, auditor, a.use_reserve, allow_self=a.allow_self)
    route_reasons = None
    if a.provider[0] == "auto":
        from .router import route
        n = int(a.provider[1]) if len(a.provider) > 1 and a.provider[1].isdigit() else 1
        if cfg.get("account_check", True) and ad.Antigravity().available():
            refresh_agy_safe(store, cfg.get("account_check_ttl_s", 60))   # si falla, agy queda sin cuota
        # observada y pre_send_checks vuelve a exigir la observación antes de enviarle nada
        adapters, route_reasons = route(store, cfg, ad.registry(cfg), a.data, n=n, prefer=a.prefer,
                                       kind="council" if n > 1 else "ask", images=len(imgs))
        print("enrutado: " + "; ".join(route_reasons), file=sys.stderr)
    else:
        adapters = resolve_adapters(a.provider, ad.registry(cfg))
    from .images import TOKENS_PER_IMAGE_MAX, prompt_note
    if a.herramienta:                    # V7: se encienden solo en esta llamada, avisando antes de su coste fijo
        from .herramientas import aviso, flags
        for x in adapters:
            flags(x.name, a.herramienta)        # quien no las admite falla aquí, antes de crear la tarea
            x.herramientas = list(a.herramienta)
            print(aviso(x.name, a.herramienta), file=sys.stderr)
    for x in adapters:
        check_vision(x, len(imgs))
        if not x.simulated:
            admit(cfg, x, a.data, len(imgs))
            pre_send_checks(store, cfg, x, a.use_reserve, allow_self=a.allow_self,
                            planned=sum(1 for y in adapters if y.commercial),   # cota superior: prompt + contexto
                            est_tokens=(len(a.prompt) + 60000) // 4 + TOKENS_PER_IMAGE_MAX * len(imgs))
    files, selection = list(a.file or []), None
    destinations = [*adapters, auditor] if auditor else adapters
    budget = context_budget(cfg, destinations, a.prompt)
    if budget < cfg["context_char_budget"]:
        print(f"contexto acotado a {budget} caracteres: agy recibe el prompt por la línea de comandos", file=sys.stderr)
    if a.find and a.find.strip().lower() == "auto":
        from .context import QUOTED, CODEISH
        if not (QUOTED.findall(a.prompt) + CODEISH.findall(a.prompt)):
            chosen = _choose_symbols(a.prompt, Path(a.repo or ".").resolve())
            if chosen:
                a.find = ",".join(chosen)
            else:
                print("pregunta sin identificadores ni símbolos claros: adjunto el mapa del repo en lugar de "
                      "--find (medido en F3)", file=sys.stderr)
                a.find, a.map = None, True
    if a.find:
        from .context import select
        repo = Path(a.repo or ".").resolve()
        selection = select(repo, find_terms(a.find, a.prompt, repo), min(a.budget or budget, budget))
        files += [str(repo / c["spec"]) for c in selection["chosen"]]
        if selection["omitted"]:
            print(f"omitido por presupuesto ({len(selection['omitted'])}): "
                  + ", ".join(o["spec"] for o in selection["omitted"]), file=sys.stderr)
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
    if a.session:                     # D19: resumen acotado de la sesión, no el historial completo
        from .sessions import valid
        if not (valid(a.session) and valid(a.project)):
            raise PolicyError("Nombre de proyecto o sesión inválido (letras, números, espacio, . : -; máx. 60).")
        if not a.no_history:          # V3: memoria por capas; el historial completo sigue en local
            from .capas import ratio
            from .sessions import paquete_sesion
            pk = paquete_sesion(store, cfg, home, a.project, a.session, a.prompt, a.presupuesto)
            hist = {"tasks": pk["literal_ids"] + pk["recuperados_ids"], "chars": pk["chars"], "capas": pk["capas"],
                    "presupuesto": pk["presupuesto"], "resumen": pk["resumen"], "completo_chars": pk["completo_chars"],
                    "resumen_error": pk.get("resumen_error")}
            from .proyectos import seleccionar_conocimiento        # V5a: fragmentos según la pregunta
            kn = seleccionar_conocimiento(home, a.project, a.prompt, cfg.get("knowledge_char_budget", 4000))
            if kn["text"]:
                pk["text"] = (pk["text"] + "\n\n" if pk["text"] else "") + kn["text"]
                hist["conocimiento"] = kn["fragmentos"]
                print(f"conocimiento del proyecto: {len(kn['fragmentos'])} fragmento(s), {kn['chars']} caracteres",
                      file=sys.stderr)
            if pk["text"]:
                prompt = pk["text"] + "\n\n## Pregunta actual\n" + prompt
                r = ratio(pk)
                print(f"sesión {a.project}/{a.session} ({pk['presupuesto']}): {pk['chars']} caracteres "
                      f"(~{pk['chars'] // 4} tokens)" + (f", {r:.0%} del historial completo" if r is not None else "")
                      + f"; capas {pk['capas']}", file=sys.stderr)
                if pk.get("resumen_error"):
                    print(f"aviso: resumen local no disponible ({pk['resumen_error']}); se usó el extractivo",
                          file=sys.stderr)
    memo = None
    if a.memory:
        from .memory import brief, MEMORY_RULE
        memo = brief(store, a.memory, a.prompt, cfg.get("memory_char_budget", 3000))
        prompt += f"\n\n{memo['text']}{MEMORY_RULE}"
        print(f"memoria adjunta: {len(memo['included'])} de {memo['notes_total']} notas, ~{memo['tokens_est']} "
              f"tokens", file=sys.stderr)
    elif a.session:              # D45: en un chat la memoria ya va en el paquete; solo se pide proponer lo nuevo
        from .memory import MEMORY_RULE
        prompt += MEMORY_RULE
    if context and a.effort is None and any(x.commercial for x in adapters):
        a.effort = cfg.get("context_effort", "low")   # D9: pregunta acotada con contexto adjunto
        print(f"esfuerzo '{a.effort}' por regla D9 (contexto adjunto); usa --effort para cambiarlo", file=sys.stderr)
    if a.model and len(adapters) > 1:
        raise PolicyError("-m vale para un solo proveedor; en consilio cada IA usa su regla (model_defaults).")
    kind = "council" if len(adapters) > 1 else "ask"
    a.models = [pick_model(cfg, x, kind, a.model, a.effort) for x in adapters]
    for x, (m, src) in zip(adapters, a.models):
        if x.commercial:
            print(f"modelo {x.name}: {m or 'el que elija el cliente'} ({src})", file=sys.stderr)
    audit_model = pick_model(cfg, auditor, "critique", a.auditor_model, a.effort)[0] if auditor else None
    if auditor and auditor.name == adapters[0].name:
        if not (a.models[0][0] and audit_model and a.models[0][0] != audit_model):
            raise PolicyError("El auditor debe usar otro proveedor o un modelo distinto del mismo proveedor.")
    if auditor and a.estimate_only:
        print("auditoría: una llamada adicional tras la solución; su entrada incluye la respuesta aún desconocida.",
              file=sys.stderr)
    from .consumo import preview
    if preview(a, store, adapters, prompt):     # D25: coste previsto; --estimar no envía nada
        return 0
    served = start_local(adapters, cfg)      # Strata bajo demanda; se apaga al terminar (finally)
    try:
        return _ask_run(a, store, cfg, home, adapters, prompt, resume, route_reasons, selection, refs, memo, hist,
                        imgs, auditor, audit_model)
    finally:
        for s in served:
            s.close()


def ask_images(a, cfg) -> list[dict]:
    """Imágenes de --imagen validadas (tipo por contenido, tamaño, número) y descritas por hash."""
    if not getattr(a, "image", None):
        return []
    from .images import MAX_IMAGE_BYTES, MAX_IMAGES, load_images
    imgs = load_images(a.image, cfg.get("image_max_count", MAX_IMAGES), cfg.get("image_max_bytes", MAX_IMAGE_BYTES))
    print("imágenes: " + ", ".join(f"{r['name']} {r['mime']} {r['bytes']} B sha256:{r['sha256_16']}" for r in imgs),
          file=sys.stderr)
    return imgs


def start_local(adapters, cfg):
    from .localserve import configured_launcher, ensure_up
    strata = [x.name for x in adapters if configured_launcher(cfg, x.name)]
    if len(strata) > 1:
        raise PolicyError(f"{' y '.join(strata)} no caben a la vez: Strata sirve un perfil por vez (GPU y lanzador). "
                          f"Elige uno para el consilio.")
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
    print(f"tarea {tid}: {len(adapters)} intento(s) independiente(s), sin llamadas de coordinación", file=sys.stderr)
    task, attempts = run_task(store, tid, list(zip(aids, adapters, [m for m, _ in a.models])), prompt,
                              home / "runs", timeout_s=a.timeout or cfg["timeout_s"],
                              opts={"resume": resume, "effort": a.effort, "images": imgs})
    if resume and adapters[0].name == "agy":
        turn_usage_from_cumulative(store, attempts[0], a.continue_from)
        task, attempts = store.task(tid)
    from .memory import record_proposals
    props = record_proposals(store, attempts, a.memory or (a.project if a.session else None) or "synodia")   # D45
    if auditor:
        rc = _audit_after_ask(a, store, cfg, home, task, attempts, auditor, audit_model, imgs)
    else:
        show(task, attempts, a.json)
        rc = 0 if task["status"] == "completed" else 3
    if props:
        print(f"{len(props)} propuesta(s) de memoria pendientes: python -m synodia memory pending", file=sys.stderr)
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
        error = "La solución no produjo una respuesta que se pueda auditar."

    audit = {"provider": auditor.name, "model": model, "status": status,
             "task": audit_task["id"] if audit_task else None, "error": error}
    store.set_meta(task["id"], "audit.result", audit=audit)
    task, _ = store.task(task["id"])
    if a.json:
        print(json.dumps({"task": task, "attempts": attempts, "audit": audit,
                          "audit_attempts": audit_attempts}, ensure_ascii=False, indent=2))
    else:
        show(task, attempts)
        if audit_task:
            show(audit_task, audit_attempts)
        if error:
            print(f"auditoría: {error}", file=sys.stderr)
    return 0 if status == "completed" else 3


def turn_usage_from_cumulative(store, att, prev_id):
    """agy -p informa el uso acumulado de la conversación al reanudar: se guarda solo el del turno."""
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


def show(task, attempts, as_json=False):
    if as_json:
        print(json.dumps({"task": task, "attempts": attempts}, ensure_ascii=False, indent=2, default=str))
        return
    print(f"== {task['id']} [{task['status']}] {task['objective'][:80]}")
    for x in attempts:
        u = json.loads(x["usage"] or "{}")
        sim = " SIMULADO" if x["simulated"] else ""
        print(f"\n--- {x['provider']}{sim} · {x['status']} · {x['duration_s']}s · id nativo {x['native_id'] or '-'}")
        if u:
            print("    uso: " + ", ".join(f"{k}={u.get(k)}" for k in
                                         ("input_total", "input_cached", "input_uncached", "output", "reasoning",
                                          "models_used")
                                         if k in u))
        print(x["output"] or f"[{x['error_class']}] {(x['error'] or '')[:400]}")


def _choose_symbols(question: str, repo: Path) -> list[str]:
    """[32] Elige símbolos desde la pregunta (sin modelo) y muestra sus puntuaciones en stderr."""
    from .context import pick_symbols, symbol_terms
    hits = symbol_terms(question, repo)
    chosen = pick_symbols(hits)
    if chosen:
        scores = dict(hits)
        scored = ", ".join(f"{name}={scores[name]}" for name in chosen)
        print(f"símbolos elegidos por la pregunta (sin modelo): {scored}", file=sys.stderr)
    return chosen


def find_terms(spec, question, repo):
    """'auto' deriva los términos de la pregunta (determinista); si no, lista separada por comas."""
    if spec.strip().lower() == "auto":
        from .context import QUOTED, CODEISH, derive_terms
        strong = QUOTED.findall(question) + CODEISH.findall(question)
        terms = [] if strong else _choose_symbols(question, repo)
        if not terms:
            terms = derive_terms(question, repo)
            print(f"términos derivados: {', '.join(terms) or '(ninguno)'}", file=sys.stderr)
        if not terms:
            raise PolicyError("No encontré en el repo ningún término de la pregunta; usa --find t1,t2.")
        return terms
    return [t.strip() for t in spec.split(",") if t.strip()]


def cmd_context(a):
    """Vista previa del paquete de contexto. Herramienta pura: no llama a ningún modelo."""
    from .context import select
    _, _, cfg = ctx()
    repo = Path(a.repo or ".").resolve()
    sel = select(repo, find_terms(a.find, a.question or "", repo), a.budget or cfg["context_char_budget"])
    if a.json:
        print(json.dumps(sel, ensure_ascii=False, indent=2))
        return
    print(f"{sel['chars']}/{sel['budget']} caracteres · términos {sel['terms']}")
    for c in sel["chosen"]:
        print(f"  + {c['spec']:<40} {c['label']:<28} {','.join(c['terms'])}")
    for c in sel["omitted"]:
        print(f"  - {c['spec']:<40} {c['label']:<28} (omitido por presupuesto)")


def cmd_show(a):
    _, store, _ = ctx()
    t, att = store.task(a.task)
    if not t:
        raise PolicyError(f"No existe {a.task}")
    show(t, att, a.json)


def cmd_sessions(a):
    from .sessions import listing
    _, store, _ = ctx()
    for r in listing(store):
        print(f"{r['project']:<14} {r['session']:<24} {r['n']:>3} turno(s)  {r['title'][:60]}")


def cmd_list(a):
    _, store, _ = ctx()
    cond, args = [], []
    if a.pending:
        cond.append("t.status IN ('completed','partial') AND json_extract(t.meta,'$.verdict') IS NULL "
                    "AND json_extract(t.meta,'$.attempt_verdicts') IS NULL")    # consilio juzgado por respuesta
    if a.since:
        cond.append("t.created_at >= ?"); args.append(_date_ts(a.since))
    where = ("WHERE " + " AND ".join(cond) + " ") if cond else ""
    if a.pending:
        print("tareas terminadas sin veredicto (synodia verdict <id> aceptada|rechazada):")
    for t in store.query("SELECT t.id, t.status, t.objective, group_concat(a.provider||':'||a.status, ' ') s "
                         f"FROM tasks t JOIN attempts a ON a.task_id=t.id {where}GROUP BY t.id "
                         "ORDER BY t.created_at DESC LIMIT ?", (*args, a.n)):
        print(f"{t['id']}  {t['status']:<13} {t['s']:<40} {t['objective'][:50]}")


def cmd_cancel(a):
    _, store, _ = ctx()
    print("cancelación solicitada" if store.request_cancel(a.task) else "tarea inexistente")


def cmd_reconcile(a):
    _, store, _ = ctx()
    fixed = store.reconcile(pid_alive)
    print(f"{len(fixed)} intento(s) marcados 'interrupted': {', '.join(fixed) or '-'}")


def reserve_guard(store, cfg, adapter, use_reserve):
    """Determinista: si la última observación vigente (de la cuenta actual) deja al proveedor bajo la reserva,
    no se gasta sin orden explícita (--use-reserve). Sin observación vigente no se bloquea ni se presume cuota."""
    if not adapter.commercial or use_reserve:
        return
    from .router import reserve_state
    rem, win = reserve_state(store, cfg, adapter)
    if rem is not None and rem <= cfg.get("quota_reserve_pct", 5):
        raise PolicyError(f"{adapter.name} está en reserva: {rem:g}% restante en '{win or 'cuota'}'. Usa otro "
                          f"proveedor o --use-reserve si la tarea lo justifica.")


def refresh_agy_safe(store, ttl_s=0, required=False):
    """Observa `agy usage` (~3 s, sin tokens). Con ttl_s reutiliza una observación más reciente que eso y que el
    último cambio de cuenta. Con required, un fallo bloquea (fallo cerrado, REV-03 #4)."""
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
            raise PolicyError(f"No se pudo comprobar cuenta y cuota de agy ({e}). Reintenta, o desactiva la "
                              f"comprobación con config.account_check=false bajo tu responsabilidad.")
        print(f"aviso: no se pudo observar agy usage ({e.__class__.__name__}); cuota desconocida", file=sys.stderr)


_INSIDE = None


def inside_clients():
    global _INSIDE
    if _INSIDE is None:
        from .guard import running_inside
        _INSIDE = running_inside()
    return _INSIDE


def wait_free_limit(store, adapter, now=None):
    """Un límite gratuito informa cuánto esperar; reintentar antes puede alargarlo (visto: 66 → 69 min)."""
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
            raise PolicyError(f"{adapter.name} está en su límite gratuito: faltan ~{round(left / 60)} min. "
                              f"Reintentar antes puede alargar la espera.")


def pre_send_checks(store, cfg, adapter, use_reserve, refreshed=False, allow_self=False, planned=1, est_tokens=0):
    """Antes de gastar cuota comercial: cuenta confirmada y fuera de reserva. En agy se observa la cuota y la
    huella de cuenta en el momento (agy usage, sin tokens), así un cambio de cuenta manual no pasa inadvertido."""
    if getattr(adapter, "cloud_free", False):
        wait_free_limit(store, adapter)
    if not adapter.commercial or adapter.simulated:
        return
    from .guard import check_self_call, check_spend
    check_self_call(adapter, allow_self, inside_clients())
    commercial = tuple(n for n, x in ad.registry(cfg).items() if x.commercial)
    check_spend(store, cfg, adapter, planned=planned, est_tokens=est_tokens, commercial=commercial)
    if adapter.name == "codex" and not refreshed:           # D22: cuota real antes de gastar (sin tokens)
        from .router import refresh_codex, ObservationError
        try:
            refresh_codex(store)
        except (ObservationError, OSError, subprocess.SubprocessError) as e:
            print(f"aviso: no se pudo leer la cuota de codex ({e}); vale la última observación", file=sys.stderr)
    if adapter.account_key == "agy" and cfg.get("account_check", True) and not refreshed:
        refresh_agy_safe(store, cfg.get("account_check_ttl_s", 60), required=True)
    from .router import account_guard
    account_guard(store, adapter)
    reserve_guard(store, cfg, adapter, use_reserve)


def cmd_quota(a):
    """Observa cuota por mecanismos oficiales del cliente. Lo que no se expone queda 'unknown'."""
    _, store, _ = ctx()
    if a.action == "set":
        if a.provider is None or a.remaining is None:
            raise PolicyError("Uso: quota set <proveedor> --remaining <porcentaje> [--window W] [--resets ISO]")
        if not 0 <= a.remaining <= 100:
            raise PolicyError("--remaining es un porcentaje entre 0 y 100")
        store.observe_quota(a.provider, "limited" if a.remaining <= cfg_reserve() else "available",
                            a.source, window=a.window, unit="%", remaining=a.remaining, resets_at=a.resets)
    if a.refresh:
        refresh_agy_safe(store)
        from .router import refresh_codex, ObservationError
        try:
            refresh_codex(store)
        except (ObservationError, OSError, subprocess.SubprocessError) as e:
            print(f"aviso: no se pudo leer la cuota de codex: {e}", file=sys.stderr)
    for q in store.query("SELECT provider, window, remaining, unit, resets_at, state, max(observed_at) o "
                         "FROM quota_obs GROUP BY provider, window ORDER BY provider"):
        rem = f"{q['remaining']}{q['unit']}" if q["remaining"] is not None else "desconocido"
        print(f"{q['provider']:<8} {q['window'] or '-':<45} {q['state']:<10} {rem:<12} {q['resets_at'] or ''}")


def cmd_models(a):
    """D20: cuánto queda de cada modelo de pago y qué modelo usa cada regla. Sin tokens."""
    from .models import overview, render, agy_models
    _, store, cfg = ctx()
    if a.refresh and ad.Antigravity().available():
        refresh_agy_safe(store)
    if a.refresh and ad.Codex().available():
        from .router import refresh_codex, ObservationError
        try:
            refresh_codex(store)
        except (ObservationError, OSError, subprocess.SubprocessError) as e:
            print(f"aviso: no se pudo leer la cuota de codex: {e}", file=sys.stderr)
    print(render(overview(store, cfg)))
    if a.list and ad.Antigravity().available():
        for fam, ms in agy_models().items():
            print(f"\n{fam}:\n  " + ", ".join(ms))


def cmd_local_models(a):
    from .local_models import discover_ollama, profiles
    _, _, cfg = ctx()
    print(json.dumps(discover_ollama(a.discover) if a.discover else profiles(cfg), indent=2, ensure_ascii=False))


def cmd_note(a):
    from .memory import KINDS
    _, store, _ = ctx()
    if a.action == "add":
        if a.kind not in KINDS or not a.text:
            raise PolicyError(f"Uso: note add <{'|'.join(KINDS)}> \"texto\" [--ref R] [--project P]")
        print(store.add_note(a.kind, a.text, a.ref, project=a.project))
    elif a.action == "close":
        print(store.close_note(int(a.kind)))
    elif a.action == "show":
        for n in store.query("SELECT * FROM notes WHERE id=?", (int(a.kind),)):
            print(f"[{n['id']}] {n['kind']} · {n['project']} · {n['state']}"
                  f"{' · cerrada' if n['closed_at'] else ''}\n{n['text']}" + (f"\nref: {n['ref']}" if n["ref"] else ""))
    else:
        for n in store.query("SELECT * FROM notes WHERE closed_at IS NULL AND state='active' AND project IN (?, 'global') "
                             "ORDER BY kind, id", (a.project,)):
            print(f"[{n['id']}] {n['kind']}: {n['text']}")


def cmd_local(a):
    """Mantiene un modelo de Strata levantado hasta Ctrl+C (sesiones largas: evita recargar en cada orden)."""
    from .localserve import ensure_up
    _, _, cfg = ctx()
    x = ad.registry(cfg).get(a.name)
    if x is None:
        raise PolicyError(f"No existe el proveedor {a.name}")
    s = ensure_up(x, cfg)
    if not s:
        print(f"{a.name} ya responde (o no necesita servidor): no hay nada que levantar")
        return 0
    print(f"{a.name} activo en {s.address}. Ctrl+C para apagarlo y liberar la GPU.")
    try:
        s.proc.wait()
    except KeyboardInterrupt:
        pass
    finally:
        s.close()
    return 0


def cmd_check(a):
    from .health import checks, render, FAIL
    from .provider_setup import inspect
    _, store, cfg = ctx()
    rows = checks(store, cfg, frozenset(inside_clients()))
    print(render(rows))
    setup = inspect(store, cfg)
    for row in setup["clients"]:
        description = {"missing": row["install"], "signed_out": row["login"],
                       "ready": "ready" if row["enabled"] else "signed in; paid providers disabled",
                       "unknown": "sign-in status unavailable"}[row["status"]]
        print(f"{row['name']}: {description}")
    if setup["detected"]:
        print("Detected Ollama models: " + ", ".join(setup["detected"]))
    return 1 if any(s == FAIL for s, _, _ in rows) else 0


def cmd_memory(a):
    from .memory import brief
    _, store, _ = ctx()
    if a.action == "brief":
        b = brief(store, a.project, a.task, a.budget)
        print(b["text"])
        print(f"\n({b['chars']} caracteres, ~{b['tokens_est']} tokens estimados; {len(b['included'])} de "
              f"{b['notes_total']} notas)", file=sys.stderr)
    elif a.action == "pending":
        rows = store.query("SELECT * FROM notes WHERE state='proposed' ORDER BY id")
        for n in rows:
            print(f"[{n['id']}] {n['kind']} ({n['project']}, de {n['source']}): {n['text']}")
        if not rows:
            print("sin propuestas pendientes")
    elif a.action in ("accept", "reject"):
        if not a.task:
            raise PolicyError(f"Uso: memory {a.action} <id>")
        new = "active" if a.action == "accept" else "rejected"
        with store.tx() as c:
            n = c.execute("UPDATE notes SET state=? WHERE id=? AND state='proposed'", (new, int(a.task))).rowcount
        print(f"{n} nota(s) → {new}")


def cmd_reassign(a):
    """Releva un intento fallido o limitado por cuota a otro proveedor autorizado, con el mismo prompt."""
    home, store, cfg = ctx()
    from .guard import check_nesting
    check_nesting(store)
    t, att = store.task(a.task)
    if not t:
        raise PolicyError(f"No existe {a.task}")
    meta = json.loads(t["meta"])
    if "prompt" not in meta:
        raise PolicyError("La tarea no conserva su prompt; no se puede relevar sin reconstruirlo.")
    (adapter,) = resolve_adapters([a.to], ad.registry(cfg))
    imgs = meta.get("images") or []      # se reenvían desde su ruta; el adaptador comprueba el hash
    check_vision(adapter, len(imgs))
    if not adapter.simulated:
        admit(cfg, adapter, meta.get("data", "personal"), len(imgs))
        pre_send_checks(store, cfg, adapter, a.use_reserve, allow_self=getattr(a, "allow_self", False))
    pending = [x for x in att if x["id"] == a.attempt] if a.attempt else \
              [x for x in att if x["status"] not in ("succeeded",) and not x["superseded_by"]]
    if len(pending) != 1:
        raise PolicyError(f"Indica --attempt: hay {len(pending)} intentos relevables.")
    try:
        a.model, _ = pick_model(cfg, adapter, t["kind"], a.model, meta.get("effort"))
        _, new = store.supersede(pending[0]["id"], adapter.name, a.model, adapter.simulated)
    except (LookupError, ValueError) as e:
        raise PolicyError(str(e))
    print(f"relevo {pending[0]['id']} ({pending[0]['provider']}, {pending[0]['status']}) -> {new} ({adapter.name}); "
          f"intentos exitosos conservados: {sum(x['status'] == 'succeeded' for x in att)}", file=sys.stderr)
    from .runner import run_attempt
    run_attempt(store, t["id"], new, adapter, meta["prompt"], a.model, home / "runs" / new,
                a.timeout or cfg["timeout_s"], opts={"images": imgs})
    t, att = store.task(t["id"])
    show(t, att, a.json)
    return 0 if t["status"] == "completed" else 3


def cmd_delegate(a):
    from .delegate import delegate
    home, store, cfg = ctx()
    from .guard import check_nesting
    check_nesting(store)
    if a.provider == "auto":         # D18: local primero, ordenado por calidad medida en delegación
        from .router import route
        (adapter,), why = route(store, cfg, ad.registry(cfg), a.data, n=1, prefer="local", kind="delegate")
        print("enrutado: " + "; ".join(why), file=sys.stderr)
    else:
        (adapter,) = resolve_adapters([a.provider], ad.registry(cfg))
    if not adapter.simulated:
        admit(cfg, adapter, a.data)
        pre_send_checks(store, cfg, adapter, a.use_reserve, allow_self=getattr(a, "allow_self", False))
    hint = ""
    if a.test_hint:   # relativo al repo destino (como --file); si no existe allí, relativo a la carpeta actual
        hp = Path(a.repo) / a.test_hint
        hint = (hp if hp.exists() else Path(a.test_hint)).read_text(encoding="utf-8")
    served = start_local([adapter], cfg)
    try:
        eff = a.effort or (cfg.get("context_effort", "low") if adapter.commercial else None)
        model, src = pick_model(cfg, adapter, "delegate", a.model, eff)
        if adapter.commercial:
            print(f"modelo {adapter.name}: {model or 'el que elija el cliente'} ({src})", file=sys.stderr)
        tid = delegate(store, adapter, Path(a.repo), a.file, a.function, a.instruction, a.tests, home / "runs",
                       base=a.base, test_hint=hint, max_attempts=a.max_attempts, model=model, effort=eff)
    except (RuntimeError, LookupError) as e:
        raise PolicyError(str(e))
    finally:
        for s in served:
            s.close()
    t, att = store.task(tid)
    meta = json.loads(t["meta"])
    print(f"== {tid} [{t['status']}] intentos={len(att)} worktree={meta.get('worktree')}")
    for x in att:
        u = json.loads(x["usage"] or "{}")
        print(f"  {x['provider']} {x['status']} {x['duration_s']}s in={u.get('input_total')} out={u.get('output')}")
    if meta.get("diff"):
        print(meta["diff"])
    elif meta.get("last_error"):
        print(meta["last_error"][-800:])
    return 0 if t["status"] == "completed" else 3


def cmd_account(a):
    """Etiqueta de cuenta por proveedor, declarada por el usuario. Sin credenciales ni sistema de usuarios."""
    _, store, cfg = ctx()
    if a.action == "set":
        if not (a.provider and a.label):
            raise PolicyError("Uso: synodia account set <proveedor> <etiqueta>")
        fp, cur = None, store.account(a.provider)
        if a.provider == "agy":
            acc = refresh_agy_safe(store) or {}
            fp = acc.get("fingerprint")
            cur = store.account("agy")
        if cur and cur["confirmed"] and cur["label"] == a.label and (fp is None or cur["fingerprint"] == fp):
            print(f"{a.provider}: ya declarada como {a.label}; sin cambios")
        else:   # un cambio de cuenta reinicia la cuota observada: la anterior era de otra cuenta
            store.record_account(a.provider, a.label, fp, True, "declarada por el usuario")
    for prov in ("agy", "codex"):
        acc = store.account(prov)
        if acc:
            st = "confirmada" if acc["confirmed"] else "SIN CONFIRMAR"
            print(f"{prov:<6} {acc['label'] or '-':<12} {st:<14} {acc['source']}")
        else:
            print(f"{prov:<6} {'-':<12} {'sin declarar':<14} (se envía; declara con synodia account set {prov} <etiqueta>)")


def cmd_follow(a):
    """Etapa opcional explícita sobre una tarea existente: compare (local, 0 tokens), critique, synthesize."""
    from .stages import compare, review_prompt
    home, store, cfg = ctx()
    if a.op != "compare":
        from .guard import check_nesting
        check_nesting(store)
    t, att = store.task(a.task)
    if not t:
        raise PolicyError(f"No existe {a.task}")
    if a.op == "compare":
        print(json.dumps(compare(t, att), ensure_ascii=False, indent=2))
        return 0
    if not a.by:
        raise PolicyError(f"{a.op} necesita --by <proveedor>: es una llamada a modelo y no se elige sola.")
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
    task, attempts = _run_review(store, home, cfg, a.op, t, adapter, model, prompt, data, a.effort, a.timeout)
    show(task, attempts, a.json)
    return 0 if task["status"] == "completed" else 3


def _run_review(store, home, cfg, op, source, adapter, model, prompt, data, effort, timeout,
                *, imgs=None, session=None):
    served = start_local([adapter], cfg)
    automatic_audit = session is not None
    try:
        tid, aids = store.create_task(op, f"{'Auditoría' if automatic_audit else op} de {source['id']}", [{
            "provider": adapter.name, "model": model, "simulated": adapter.simulated,
            "prompt_sha": prompt_sha(prompt), "prompt_chars": len(prompt)}],
            meta={"data": data, "prompt": prompt, "source_task": source["id"], "effort": effort,
                  "automatic_audit": automatic_audit, **(session or {})}, parent_id=source["id"])
        print(f"tarea {tid}: {op} de {source['id']} por {adapter.name}", file=sys.stderr)
        return run_task(store, tid, [(aids[0], adapter, model)], prompt, home / "runs",
                        timeout_s=timeout or cfg["timeout_s"], opts={"effort": effort, "images": imgs})
    finally:
        for service in served:
            service.close()


def cmd_map(a):
    """Mapa determinista del repositorio (sin inferencia)."""
    from .structure import build_map
    text = build_map(Path(a.repo or "."))
    if a.write:
        out = Path(a.write)
        out.write_text(text, encoding="utf-8")
        print(f"escrito {out} ({len(text)} caracteres)", file=sys.stderr)
    else:
        print(text)


def _date_ts(text):
    import datetime as dt
    try:
        return dt.datetime.strptime(text, "%Y-%m-%d").timestamp()
    except ValueError:
        raise PolicyError("fecha inválida: usa AAAA-MM-DD, por ejemplo 2026-12-16")


def cmd_report(a):
    from .report import build, render as render_report
    _, store, _ = ctx()
    days = a.days
    if a.since:      # F4: contar desde el día en que empieza el uso real, sin las pruebas de construcción
        days = (time.time() - _date_ts(a.since)) / 86400
    rep = build(store, days)
    print(json.dumps(rep, ensure_ascii=False, indent=2) if a.json else render_report(rep))


def cmd_verdict(a):
    """Veredicto sobre una tarea, humano o de Claude (D17). Se guardan por separado; el efectivo es el humano si
    existe. El de Claude exige nota: es un juicio de quien construyó Synodia y debe poder auditarse."""
    home, store, _ = ctx()
    t, _ = store.task(a.task)
    if not t:
        raise PolicyError(f"No existe {a.task}")
    if a.by == "claude" and not (a.note or "").strip():
        raise PolicyError("El veredicto de Claude requiere --note con el motivo verificable.")
    meta = json.loads(t["meta"] or "{}")
    if a.attempt:                    # veredicto de una respuesta concreta dentro de un consilio (D19)
        if not any(x["id"] == a.attempt for x in store.task(a.task)[1]):
            raise PolicyError(f"{a.attempt} no es un intento de {a.task}")
        av = meta.get("attempt_verdicts") or {}
        prev = av.get(a.attempt) or {}
        if a.by == "claude" and prev.get("by") == "humano":
            print(f"{a.attempt}: sigue valiendo el humano: {prev['value']}"); return
        av[a.attempt] = {"value": a.value, "by": a.by, "note": a.note}
        store.set_meta(a.task, "attempt.verdict", attempt_verdicts=av)
        print(f"{a.task}/{a.attempt}: {a.value} ({a.by})"); return
    human = a.value if a.by == "humano" else meta.get("verdict_humano")
    effective, by = (human, "humano") if human else (a.value, "claude")
    store.set_meta(a.task, "task.verdict", **{f"verdict_{a.by}": a.value, f"verdict_{a.by}_note": a.note,
                                              "verdict": effective, "verdict_by": by})
    if effective == "aceptada":
        from .ficha_cli import al_terminar
        al_terminar(store, home, a.task)
    print(f"{a.task}: {a.value} ({a.by})" + ("" if by == a.by else f"; sigue valiendo el humano: {effective}"))


def cmd_dismiss(a):
    """Marca un fallo como ya resuelto por otra vía: deja de figurar como relevable. No es un veredicto de calidad."""
    _, store, _ = ctx()
    t, _ = store.task(a.task)
    if not t:
        raise PolicyError(f"No existe {a.task}")
    if t["status"] not in ("failed", "partial", "waiting_quota"):
        raise PolicyError("Solo se descartan tareas fallidas, parciales o en espera de cuota.")
    store.set_meta(a.task, "task.dismissed", dismissed=a.reason)
    print(f"{a.task}: descartada como relevable ({a.reason})")


def cmd_ui(a):
    from .ui import serve
    serve(a.port, open_browser=a.open)


def cmd_app(a):
    from . import app
    try:
        if a.shortcut is not None:
            folder = Path(a.shortcut) if a.shortcut else app.desktop()
            print(f"acceso directo creado: {app.create_shortcut(folder, state_home())}")
            return 0
        return app.run_app(a.port)
    except (SystemExit, OSError) as e:
        app.alert(str(e))
        return 1


def cmd_handoff(a):
    _, store, _ = ctx()
    text = render(store, ROOT)
    if a.write:
        private = ROOT / "privado"
        path = (private if private.is_dir() else ROOT) / "RELEVO.md"
        path.write_text(text, encoding="utf-8")
        print(f"Wrote {path}")
    else:
        print(text)


def main(argv=None):
    p = argparse.ArgumentParser(prog="synodia", description="Local AI orchestration.")
    s = p.add_subparsers(dest="cmd", required=True)
    q = s.add_parser("ask", help="consulta individual o paralela independiente")
    q.add_argument("prompt")
    q.add_argument("-p", "--provider", action="append",
                   help="repetible: codex, agy, claude, ollama, qwen-4b, gpt-oss, qwen-iq4; o auto")
    q.add_argument("--map", action="store_true", help="adjunta el mapa del repo (--repo) para orientar")
    q.add_argument("--memory", nargs="?", const="synodia", metavar="PROYECTO",
                   help="adjunta el paquete de memoria del proyecto elegido según la pregunta (por defecto synodia)")
    q.add_argument("--prefer", choices=["auto", "local", "commercial"], default="auto", help="con -p auto")
    q.add_argument("-m", "--model")
    q.add_argument("--auditor", help="proveedor explícito que revisa la solución después de una consulta exitosa")
    q.add_argument("--auditor-model", help="modelo concreto del auditor")
    q.add_argument("-f", "--file", action="append", help="adjunta ruta[:ini-fin] con hash")
    q.add_argument("--herramienta", action="append", metavar="NOMBRE",
                   help="V7: enciende una herramienta solo en esta llamada (web, mcp:RUTA.json); avisa su coste fijo")
    q.add_argument("--imagen", dest="image", action="append", metavar="RUTA",
                   help="adjunta una imagen png/jpg/webp (repetible); solo a proveedores con visión")
    q.add_argument("--data", default="personal", help="public|synthetic|personal|work")
    q.add_argument("--timeout", type=float)
    q.add_argument("--json", action="store_true")
    q.add_argument("--use-reserve", action="store_true", help="permite gastar un proveedor en reserva de cuota")
    q.add_argument("--allow-self", action="store_true",
                   help="permite enviar al mismo proveedor dentro de cuya sesión corre synodia (medición deliberada)")
    q.add_argument("--find", help="'auto' o t1,t2: adjunta "
                                  "símbolos/rangos (git+rg+ast)")
    q.add_argument("--effort", choices=["none", "low", "medium", "high", "xhigh", "max"],
                   help="esfuerzo de razonamiento (agy --effort; codex model_reasoning_effort)")
    q.add_argument("--repo", help="repositorio para --find (por defecto, la carpeta actual)")
    q.add_argument("--budget", type=int, help="presupuesto de caracteres para --find")
    q.add_argument("--project", default="general", help="proyecto de la sesión (agrupa solicitudes)")
    q.add_argument("--session", help="sesión: agrupa la conversación y adjunta un resumen acotado de turnos previos")
    q.add_argument("--presupuesto", choices=["economico", "normal", "profundo"],
                   help="en una sesión: cuánto historial va al modelo (por defecto config.session_budget o normal)")
    q.add_argument("--sin-historial", dest="no_history", action="store_true",
                   help="en una sesión, no adjuntar el resumen de turnos previos")
    q.add_argument("--continue", dest="continue_from", metavar="INTENTO",
                   help="reanuda la sesión nativa de ese intento (mismo proveedor, aprovecha caché)")
    x = s.add_parser("context", help="vista previa del contexto que --find adjuntaría (sin inferencia)")
    x.add_argument("find", help="t1,t2 o 'auto' con --question"); x.add_argument("--question")
    x.add_argument("--repo"); x.add_argument("--budget", type=int)
    x.add_argument("--json", action="store_true"); x.set_defaults(fn=cmd_context)
    q.set_defaults(fn=cmd_ask)
    q.add_argument("--y", dest="more", action="append", metavar="PREGUNTA",
                   help="otra pregunta en la MISMA llamada (repetible): un solo coste fijo (D25)")
    q.add_argument("--estimar", dest="estimate_only", action="store_true",
                   help="muestra los tokens previstos por proveedor y no envía nada (0 tokens)")
    x = s.add_parser("show"); x.add_argument("task"); x.add_argument("--json", action="store_true"); x.set_defaults(fn=cmd_show)
    x = s.add_parser("sessions", help="proyectos y sesiones (conversaciones agrupadas)")
    x.set_defaults(fn=cmd_sessions)
    x = s.add_parser("list"); x.add_argument("-n", type=int, default=15)
    x.add_argument("--pendientes", dest="pending", action="store_true", help="solo terminadas sin veredicto")
    x.add_argument("--desde", dest="since", help="AAAA-MM-DD: solo tareas desde esa fecha")
    x.set_defaults(fn=cmd_list)
    x = s.add_parser("cancel"); x.add_argument("task"); x.set_defaults(fn=cmd_cancel)
    x = s.add_parser("reconcile"); x.set_defaults(fn=cmd_reconcile)
    x = s.add_parser("quota", help="ver/observar cuota; 'quota set codex --remaining 1' registra un dato manual")
    x.add_argument("action", nargs="?", choices=["show", "set"], default="show"); x.add_argument("provider", nargs="?")
    x.add_argument("--remaining", type=float); x.add_argument("--window"); x.add_argument("--resets")
    x.add_argument("--source", default="observación manual del usuario")
    x.add_argument("--refresh", action="store_true"); x.set_defaults(fn=cmd_quota)
    x = s.add_parser("models", help="cuota restante por modelo de pago y modelo por regla (sin tokens)")
    x.add_argument("--refresh", action="store_true", help="observa agy usage ahora")
    x.add_argument("--list", action="store_true", help="lista los modelos de Antigravity por familia")
    x.set_defaults(fn=cmd_models)
    x = s.add_parser("note", help="memoria del proyecto: add/close/list/show")
    x.add_argument("action", choices=["add", "close", "list", "show"])
    x.add_argument("kind", nargs="?"); x.add_argument("text", nargs="?"); x.add_argument("--ref")
    x.add_argument("--project", default="synodia", help="proyecto de la nota; 'global' la comparten todos")
    x.set_defaults(fn=cmd_note)
    x = s.add_parser("dismiss", help="un fallo ya resuelto por otra vía deja de ser relevable (no es veredicto)")
    x.add_argument("task"); x.add_argument("--reason", required=True); x.set_defaults(fn=cmd_dismiss)
    x = s.add_parser("local", help="levanta un modelo de Strata hasta Ctrl+C: synodia local qwen-iq4")
    x.add_argument("name", choices=["qwen-iq4"]); x.set_defaults(fn=cmd_local)
    x = s.add_parser("check", help="chequeo de salud sin tokens: proveedores, cuota, freno, relevo, memoria, calidad")
    x.set_defaults(fn=cmd_check)
    x = s.add_parser("memory", help="paquete de memoria selectivo (brief) y propuestas de agentes (pending/accept/reject)")
    x.add_argument("action", choices=["brief", "pending", "accept", "reject"])
    x.add_argument("task", nargs="?", help="brief: tarea para elegir lo relevante; accept/reject: id")
    x.add_argument("--project", default="synodia"); x.add_argument("--budget", type=int, default=3000)
    x.set_defaults(fn=cmd_memory)
    x = s.add_parser("reassign", help="relevar un intento fallido/limitado a otro proveedor sin repetir éxitos")
    x.add_argument("task"); x.add_argument("--to", required=True); x.add_argument("--attempt")
    x.add_argument("-m", "--model"); x.add_argument("--timeout", type=float); x.add_argument("--json", action="store_true")
    x.add_argument("--use-reserve", action="store_true"); x.add_argument("--allow-self", action="store_true")
    x.set_defaults(fn=cmd_reassign)
    x = s.add_parser("delegate", help="edición acotada de una función, aislada en worktree y validada con tests")
    x.add_argument("--repo", required=True); x.add_argument("--file", required=True)
    x.add_argument("--function", required=True); x.add_argument("--instruction", required=True)
    x.add_argument("--tests", required=True, help="comando de pruebas, se ejecuta en el worktree")
    x.add_argument("--test-hint", help="archivo de pruebas a mostrar al modelo")
    x.add_argument("-p", "--provider", default="auto", help="auto (local por calidad medida) o un proveedor")
    x.add_argument("-m", "--model")
    x.add_argument("--base"); x.add_argument("--max-attempts", type=int, default=2)
    x.add_argument("--data", default="personal"); x.add_argument("--use-reserve", action="store_true")
    x.add_argument("--allow-self", action="store_true")
    x.add_argument("--effort", help="esfuerzo del modelo; por defecto 'low' en comerciales (D9: tarea acotada)")
    x.set_defaults(fn=cmd_delegate)
    x = s.add_parser("account", help="etiqueta de cuenta por proveedor (sin credenciales)")
    x.add_argument("action", nargs="?", choices=["show", "set"], default="show")
    x.add_argument("provider", nargs="?"); x.add_argument("label", nargs="?"); x.set_defaults(fn=cmd_account)
    x = s.add_parser("follow", help="etapa opcional: compare (0 tokens) | critique | synthesize")
    x.add_argument("task"); x.add_argument("--op", required=True, choices=["compare", "critique", "synthesize"])
    x.add_argument("--by"); x.add_argument("-m", "--model"); x.add_argument("--effort")
    x.add_argument("--no-context", action="store_true", help="no reenviar el contexto original (más barato)")
    x.add_argument("--timeout", type=float); x.add_argument("--json", action="store_true")
    x.add_argument("--use-reserve", action="store_true"); x.add_argument("--allow-self", action="store_true")
    x.set_defaults(fn=cmd_follow)
    x = s.add_parser("map", help="mapa determinista del repo: archivos, propósito y símbolos con rango")
    x.add_argument("--repo"); x.add_argument("--write", metavar="ARCHIVO"); x.set_defaults(fn=cmd_map)
    x = s.add_parser("consumo", help="tokens reales por modelo disponible y por modo, desde la base (sin tokens)")
    x.add_argument("--dias", dest="days", type=float); x.add_argument("--json", action="store_true")
    x.add_argument("--por", dest="by", choices=["modo", "modelo"], help="solo una tabla (sin esto, las dos)")
    from .consumo import cmd as cmd_consumo
    x.set_defaults(fn=cmd_consumo)
    x = s.add_parser("report", help="informe del periodo: aceptadas, consumo, fallos")
    x.add_argument("--days", type=float, default=7); x.add_argument("--json", action="store_true")
    x.add_argument("--desde", dest="since", help="AAAA-MM-DD: solo tareas desde esa fecha (semana F4)")
    x.set_defaults(fn=cmd_report)
    x = s.add_parser("verdict", help="marca una tarea como aceptada o rechazada (juicio humano)")
    x.add_argument("task"); x.add_argument("value", choices=["aceptada", "rechazada"]); x.add_argument("--note")
    x.add_argument("--intento", dest="attempt", help="A-…: juzga solo esa respuesta de un consilio")
    x.add_argument("--por", dest="by", choices=["humano", "claude"], default="humano",
                   help="quién juzga; el de Claude exige --note y el humano prevalece")
    x.set_defaults(fn=cmd_verdict)
    x = s.add_parser("ui", help="interfaz web local (solo loopback) con grafo de operaciones reales")
    x.add_argument("--port", type=int, default=18800); x.add_argument("--open", action="store_true")
    x.set_defaults(fn=cmd_ui)
    x = s.add_parser("app", help="la interfaz en una ventana propia de Edge, sin barra del navegador (D28)")
    x.add_argument("--port", type=int, default=18800)
    x.add_argument("--acceso-directo", dest="shortcut", nargs="?", const="", metavar="CARPETA",
                   help="crea Synodia.lnk (por defecto en el Escritorio) en vez de abrir la app; no sobrescribe")
    x.set_defaults(fn=cmd_app)
    from . import agent                     # V1: agente, cambios, aplicar, descartar
    local = s.add_parser("local-models", help="list configured local profiles or discover Ollama models")
    local.add_argument("--discover", nargs="?", const="http://127.0.0.1:11434", metavar="URL")
    local.set_defaults(fn=cmd_local_models)
    agent.register(s)
    from . import commit_tarea
    commit_tarea.register(s)
    from . import orquestar
    orquestar.register(s)
    from . import proyectos_cli          # V5a: proyecto, chat, buscar
    proyectos_cli.register(s)
    from . import ficha_cli
    ficha_cli.register(s)
    from . import eval_recuerda
    eval_recuerda.register(s)
    from . import asistente; asistente.register(s)
    from . import herramientas_cli; herramientas_cli.register(s)     # V7: herramientas (tabla y auditoría) y gh
    x = s.add_parser("handoff");x.add_argument("--write", action="store_true"); x.set_defaults(fn=cmd_handoff)
    a = p.parse_args(argv)
    try:
        return a.fn(a) or 0
    except PolicyError as e:
        print(f"rechazado: {e}", file=sys.stderr)
        return 2
