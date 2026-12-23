"""Declarative GET and POST route dispatch tables for the local web interface."""
from __future__ import annotations

import json
import re
import secrets
import subprocess
import sys
from pathlib import Path
from urllib.parse import parse_qs, urlparse

from . import adapters as ad
from . import (backup, brief, chat_compaction, duel, later, messages, model_preferences, projects, sessions, templates, today,
               ui_agent, ui_cmds)
from .policy import PolicyError, load_config
from .ui_actions import ask_argv, save_attachment, save_image, settings_get, settings_post
from .ui_state import (
    apply_project_init,
    ask_stream,
    estimate_context_providers,
    metrics_payload,
    project_init_payload,
    state,
)


def _safe_filename(raw: str, fallback: str) -> str:
    return re.sub(r"[^A-Za-z0-9._-]", "_", raw).strip("._-") or fallback


def serve_public(h, path: str, *, page_path: Path, classic_path: Path, assets: dict[str, tuple[Path, str]]) -> bool:
    """Serve unauthenticated HTML pages, localized message script, and static assets."""
    if path in ("/", "/clasica", "/messages.js"):
        from .messages import browser_script, installation_language, page
        code = installation_language(h.server.home)
        if path == "/messages.js":
            h._send(200, browser_script(code).encode("utf-8"), "text/javascript; charset=utf-8")
            return True
        template = classic_path if path == "/clasica" else page_path
        html_out = page(template.read_text(encoding="utf-8"), code)
        nonce = None
        if path == "/clasica":
            nonce = secrets.token_urlsafe(16)
            html_out = html_out.replace("<script>", f'<script nonce="{nonce}">', 1)
        h._send(200, html_out.encode("utf-8"), "text/html; charset=utf-8", csp_nonce=nonce)
        return True
    asset = assets.get(path)
    if asset:
        file_path, ctype = asset
        h._send(200, file_path.read_bytes(), ctype)
        return True
    return False


# --- GET route handlers ---

def _get_changes(h, st, qs, root):
    tid = qs.get("task", [""])[0]
    try:
        data = ui_agent.get_changes(st, tid)
        data["reiniciar"] = bool(getattr(h.server, "supervised", False)
                                 and ui_agent.own_python_changes(data, root))
        return h._send(200, data)
    except LookupError as e:
        return h._send(404, {"error": str(e)})
    except ValueError as e:
        return h._send(400, {"error": str(e)})


def _get_undo(h, st, qs, _root):
    tid = qs.get("task", [""])[0]
    try:
        return h._send(200, ui_agent.get_undo_preview(st, h.server.home, tid))
    except LookupError as e:
        return h._send(404, {"error": str(e)})
    except PolicyError as e:
        return h._send(400, {"error": str(e)})


def _get_agent_stream(h, st, qs, _root):
    tid = qs.get("task", [""])[0]
    try:
        offset = int(qs.get("offset", ["0"])[0] or 0)
        return h._send(200, ui_agent.get_stream(st, h.server.home, tid, offset))
    except LookupError as e:
        return h._send(404, {"error": str(e)})
    except ValueError as e:
        return h._send(400, {"error": str(e)})


def _get_ask_stream(h, st, qs, _root):
    try:
        return h._send(200, ask_stream(st, h.server.home, load_config(h.server.home),
                                       qs.get("task", [""])[0]))
    except LookupError as e:
        return h._send(404, {"error": str(e)})
    except ValueError as e:
        return h._send(400, {"error": str(e)})


def _get_commands(h, _st, _qs, _root):
    cfg = load_config(h.server.home)
    return h._send(200, ui_cmds.catalog(sorted(ad.registry(cfg)), lang=messages.language(cfg)))


def _get_dirs(h, _st, qs, _root):
    try:
        lang = messages.language(load_config(h.server.home))
        return h._send(200, ui_cmds.list_dirs(qs.get("path", [""])[0] or None, lang=lang))
    except ValueError as e:
        return h._send(400, {"error": str(e)})


def _get_state(h, st, _qs, _root):
    lector = getattr(h.server, "cuotas", None)
    body = state(st, load_config(h.server.home), getattr(h.server, "local_readiness", None))
    if lector:
        body["cuotas_auto"] = lector.estado()
    return h._send(200, body)


def _get_events(h, st, qs, _root):
    try:
        since = int(qs.get("since", ["0"])[0] or 0)
    except ValueError:
        return h._send(400, {"error": messages.text("err_offset")})
    rows = st.query("SELECT seq, ts, task_id, attempt_id, type FROM events WHERE seq>? ORDER BY seq "
                    "LIMIT 300", (since,))
    return h._send(200, rows)


def _get_sessions(h, st, _qs, _root):
    from .sessions import listing
    rows = listing(st)
    metas = projects.meta_sesiones(st)
    for r in rows:
        m = metas.get((r["project"], r["session"])) or {}
        r["title"] = m.get("title") or (r["title"] if r["title"] != r["session"] else None)
        r["pinned"] = bool(m.get("pinned", False))
        r["estado"] = m.get("estado")
    rows.sort(key=lambda r: not r["pinned"])
    return h._send(200, rows)


def _get_project(h, _st, qs, _root):
    proj = qs.get("project", [""])[0]
    try:
        return h._send(200, {
            "project": proj,
            "instrucciones": projects.leer_instrucciones(h.server.home, proj),
            "conocimiento": projects.listar_conocimiento(h.server.home, proj),
            "ficha": brief.leer(h.server.home, proj),
            "ficha_historial": brief.historial(h.server.home, proj),
        })
    except (PolicyError, ValueError) as e:
        return h._send(400, {"error": str(e)})


def _get_templates(h, st, qs, _root):
    cfg = load_config(h.server.home)
    try:
        entries = templates.list_templates(st, qs.get("project", [""])[0], cfg)
        return h._send(200, [{"fields": templates.fields(item["body"]), **item} for item in entries])
    except PolicyError as exc:
        return h._send(400, {"error": str(exc)})


def _get_ficha(h, _st, qs, _root):
    proj, version = qs.get("project", [""])[0], qs.get("version", [""])[0]
    try:
        return h._send(200, {"texto": brief.leer_version(h.server.home, proj, version)})
    except FileNotFoundError:
        return h._send(404, {"error": messages.text("err_brief_version_missing")})
    except (PolicyError, ValueError) as e:
        return h._send(400, {"error": str(e)})


def _get_provider_setup(h, st, _qs, _root):
    from .provider_setup import inspect
    cfg = load_config(h.server.home)
    return h._send(200, {**inspect(st, cfg), "language": messages.language(cfg)})


def _get_project_init(h, _st, qs, _root):
    folder = qs.get("path", [""])[0]
    try:
        return h._send(200, project_init_payload(folder, load_config(h.server.home)))
    except (PolicyError, ValueError) as e:
        return h._send(400, {"error": str(e)})


def _get_settings(h, st, qs, _root):
    try:
        return h._send(200, settings_get(h.server.home, load_config(h.server.home),
                                         qs.get("project", [""])[0], store=st))
    except (PolicyError, ValueError) as e:
        return h._send(400, {"error": str(e)})


def _get_search(h, st, qs, _root):
    q = qs.get("q", [""])[0]
    proj = qs.get("project", [None])[0] or None
    try:
        return h._send(200, projects.buscar(st, q, project=proj))
    except (PolicyError, ValueError) as e:
        return h._send(400, {"error": str(e)})


def _get_similar(h, st, qs, _root):
    from .asked import similar
    return h._send(200, similar(st, qs.get("q", [""])[0], qs.get("project", [None])[0] or None))


def _get_today(h, st, _qs, _root):
    return h._send(200, today.build(st))


def _get_backups(h, _st, _qs, _root):
    return h._send(200, backup.listing(h.server.home))


def _parse_bundle_exclude(qs) -> set[str]:
    from . import bundle
    raw = qs.get("exclude", [""])[0]
    return {p.strip() for p in raw.split(",") if p.strip() in bundle.EXPORT_OPTIONAL_PARTS}


def _get_bundle_preview(h, st, qs, _root):
    from . import bundle
    proj = qs.get("project", [""])[0]
    try:
        excl = _parse_bundle_exclude(qs)
        return h._send(200, bundle.preview_export(h.server.home, st, proj, cfg=load_config(h.server.home), exclude=excl))
    except (PolicyError, ValueError) as e:
        return h._send(400, {"error": str(e)})


def _get_bundle(h, st, qs, _root):
    from . import bundle
    proj = qs.get("project", [""])[0]
    if qs.get("confirm", [""])[0] != "1":
        return h._send(400, {"error": messages.text("err_bundle_confirm")})
    try:
        excl = _parse_bundle_exclude(qs)
        _, raw_zip = bundle.build_bundle_bytes(h.server.home, st, proj, cfg=load_config(h.server.home), exclude=excl)
    except (PolicyError, ValueError) as e:
        return h._send(400, {"error": str(e)})
    safe = _safe_filename(proj, "project")
    return h._send(
        200,
        raw_zip,
        "application/zip",
        headers={"Content-Disposition": f'attachment; filename="{safe}-chorastra.zip"'},
    )


def _get_export(h, st, qs, _root):
    proj = qs.get("project", [""])[0]
    sess = qs.get("session", [""])[0]
    try:
        md = projects.exportar(st, proj, sess)
    except (PolicyError, ValueError) as e:
        return h._send(400, {"error": str(e)})
    safe = _safe_filename(f"{proj}-{sess}", "chat")
    return h._send(
        200,
        md.encode("utf-8"),
        "text/markdown; charset=utf-8",
        headers={"Content-Disposition": f'attachment; filename="{safe}.md"'},
    )


def _get_duel(h, st, qs, _root):
    data = duel.compare(st, qs.get("id", [""])[0])
    if not data["rows"]:
        return h._send(404, {"error": messages.text("err_not_found")})
    data["record"] = duel.record(st, qs.get("project", [None])[0])
    return h._send(200, data)


def _get_session(h, st, qs, _root):
    from .sessions import turns
    proj, sess = qs.get("project", [""])[0], qs.get("session", [""])[0]
    out = []
    for t in turns(st, proj, sess):
        meta = json.loads(t.pop("meta") or "{}")
        t["orq"] = {k: meta.get(k) for k in ("data", "effort", "route", "context_refs", "verdict", "attempt_verdicts",
                                             "verdict_by", "session_history", "memory", "selection", "models", "images",
                                             "plan", "orquestador", "step_results", "mode", "modo", "discarded", "applied", "undone",
                                             "audit", "automatic_audit", "pruebas", "commit", "duel")}
        if t["orq"]["plan"]:
            from . import orchestration as _orq
            t["orq"]["plan"] = _orq.normalize_plan_types(t["orq"]["plan"])
        if t["orq"]["selection"]:
            t["orq"]["selection"] = {"terms": t["orq"]["selection"].get("terms"),
                                     "chosen": len(t["orq"]["selection"].get("chosen", [])),
                                     "omitted": len(t["orq"]["selection"].get("omitted", []))}
        t["attempts"] = st.query("SELECT id, provider, model, status, simulated, duration_s, usage, output, "
                                 "error_class, error FROM attempts WHERE task_id=? ORDER BY started_at",
                                 (t["id"],))
        for a in t["attempts"]:
            a["usage"] = json.loads(a["usage"] or "{}")
        t["memoria"] = st.query("SELECT id, kind, text, state FROM notes WHERE ref=? AND source IS NOT NULL "
                                "ORDER BY id", (t["id"],))      # MEMORIA(...) proposals from this turn
        out.append(t)
    return h._send(200, out)


def _get_health(h, st, _qs, _root):
    from .health import checks
    rows = checks(st, load_config(h.server.home))
    pend = st.query("SELECT id, kind, project, source, text FROM notes WHERE state='proposed' ORDER BY id")
    return h._send(200, {"checks": [{"s": s, "what": w, "detail": d} for s, w, d in rows],
                         "pending": pend})


def _get_metrics(h, st, qs, _root):
    raw_days = qs.get("days", ["7"])[0]
    try:
        days = int(raw_days)
        return h._send(200, metrics_payload(st, load_config(h.server.home), days))
    except (PolicyError, ValueError) as e:
        return h._send(400, {"error": str(e)})


def _get_compare(h, st, qs, _root):
    from .stages import compare
    tid = qs.get("task", [""])[0]
    t, att = st.task(tid)
    if not t:
        return h._send(404, {"error": messages.text("err_not_found")})
    return h._send(200, compare(t, att))


def _get_task(h, st, task_id: str):
    t, att = st.task(task_id)
    if not t:
        return h._send(404, {"error": messages.text("err_not_found")})
    meta = json.loads(t["meta"] or "{}")
    t["meta"] = {k: meta.get(k) for k in ("data", "effort", "route", "context_refs", "verdict",
                                          "verdict_note", "selection", "source_task", "images",
                                          "plan", "orquestador", "project", "session", "mode", "modo")}
    if t["meta"]["plan"]:
        from . import orchestration as _orq
        t["meta"]["plan"] = _orq.normalize_plan_types(t["meta"]["plan"])
    for a in att:
        a["usage"] = json.loads(a["usage"] or "{}")
        a["usage"].pop("raw", None)
        a["usage"].pop("raw_cumulative", None)
    return h._send(200, {"task": t, "attempts": att})


def _get_mentions(h, _st, qs, _root):
    from .mentions import list_mention_candidates
    from .policy import is_protected
    cfg = load_config(h.server.home)
    raw_repo = qs.get("repo", [""])[0].strip()
    q = qs.get("q", [""])[0]
    repo_path = None
    if raw_repo:
        cand = Path(raw_repo).expanduser()
        if cand.is_dir() and not is_protected(cand.resolve()):
            repo_path = cand.resolve()
    return h._send(200, {
        "items": list_mention_candidates(repo_path, q, cfg=cfg),
        "has_repo": repo_path is not None,
    })


GET_ROUTES = {
    "/api/changes": _get_changes,
    "/api/undo": _get_undo,
    "/api/agent/stream": _get_agent_stream,
    "/api/ask/stream": _get_ask_stream,
    "/api/commands": _get_commands,
    "/api/dirs": _get_dirs,
    "/api/mentions": _get_mentions,
    "/api/state": _get_state,
    "/api/events": _get_events,
    "/api/sessions": _get_sessions,
    "/api/project": _get_project,
    "/api/templates": _get_templates,
    "/api/ficha": _get_ficha,
    "/api/provider-setup": _get_provider_setup,
    "/api/project-init": _get_project_init,
    "/api/settings": _get_settings,
    "/api/search": _get_search,
    "/api/similar": _get_similar,
    "/api/today": _get_today,
    "/api/backup": _get_backups,
    "/api/project-bundle/preview": _get_bundle_preview,
    "/api/project-bundle": _get_bundle,
    "/api/export": _get_export,
    "/api/session": _get_session,
    "/api/health": _get_health,
    "/api/metrics": _get_metrics,
    "/api/compare": _get_compare,
    "/api/duel": _get_duel,
}


def dispatch_get(h, st, parsed, root: Path):
    """Dispatch an authenticated GET request to its handler."""
    fn = GET_ROUTES.get(parsed.path)
    if fn is not None:
        return fn(h, st, parse_qs(parsed.query), root)
    if parsed.path.startswith("/api/task/"):
        return _get_task(h, st, parsed.path.rsplit("/", 1)[-1])
    return h._send(404, {"error": messages.text("err_route")})


# --- POST body limits and raw upload handlers ---

def post_body_limit(path: str) -> int:
    from .images import MAX_IMAGE_BYTES
    from .attachments import MAX_ADJUNTO_BYTES
    from .bundle import MAX_BUNDLE_BYTES
    if path == "/api/image":
        return MAX_IMAGE_BYTES
    if path == "/api/attach":
        return MAX_ADJUNTO_BYTES
    if path == "/api/project-bundle/import":
        return MAX_BUNDLE_BYTES
    return 100_000


def handle_raw_post(h, path: str, full_path: str, raw: bytes) -> bool:
    """Handle binary/raw POST endpoints; return False for JSON endpoints."""
    if path == "/api/image":
        try:
            h._send(200, save_image(raw, h.server.home))
        except ValueError as e:
            h._send(400, {"error": str(e)})
        return True
    if path == "/api/project-bundle/import":
        from . import bundle
        proj = parse_qs(urlparse(full_path).query).get("project", [None])[0] or None
        try:
            h._send(200, bundle.import_bundle(
                h.server.home, h._store(), raw, target_project=proj, cfg=load_config(h.server.home)
            ))
        except (PolicyError, ValueError) as e:
            h._send(400, {"error": str(e)})
        return True
    if path == "/api/attach":
        proj = parse_qs(urlparse(full_path).query).get("project", [None])[0]
        try:
            h._send(200, save_attachment(raw, h.headers.get("X-Nombre", ""), h.server.home, proj))
        except (PolicyError, ValueError, LookupError) as e:
            h._send(400, {"error": str(e)})
        return True
    return False


# --- JSON POST route handlers ---

def _post_context(h, body, _root):
    proj, sess = body.get("project"), body.get("session")
    prompt, mode, budget = body.get("prompt", ""), body.get("mode"), body.get("budget")
    if not isinstance(proj, str) or not sessions.valid(proj) or (
        sess is not None and (not isinstance(sess, str) or not sessions.valid(sess))
    ) or not isinstance(prompt, str) or mode not in ("chat", "council", "audit", "plan", "agente"):
        raise ValueError(messages.text("err_context_request"))
    if budget is not None and not isinstance(budget, str):
        raise ValueError(messages.text("err_budget"))
    providers = body.get("providers")
    if providers is not None and (not isinstance(providers, list) or len(providers) > 8
                                  or not all(isinstance(x, str) for x in providers)):
        raise ValueError(messages.text("err_providers"))
    images_count = body.get("images", 0)
    if type(images_count) is not int or not 0 <= images_count <= 4:
        raise ValueError(messages.text("err_images_request"))
    from .usage import CONTEXT_PARTS
    raw_exclude = body.get("exclude") or []
    if not isinstance(raw_exclude, list) or not all(isinstance(x, str) and x in CONTEXT_PARTS for x in raw_exclude):
        raise ValueError(messages.text("err_exclude"))
    excluded = set(raw_exclude)
    raw_files = body.get("files") or []
    if not isinstance(raw_files, list) or len(raw_files) > 5 or not all(isinstance(x, str) for x in raw_files):
        raise ValueError(messages.text("err_files"))
    raw_repo = body.get("repo")
    repo_path = None
    if raw_repo is not None and raw_repo != "":
        if not isinstance(raw_repo, str):
            raise ValueError(messages.text("err_repo"))
        cand = Path(raw_repo).expanduser()
        if cand.is_dir():
            repo_path = cand.resolve()
    home, st = h.server.home, h._store()
    cfg = load_config(home)
    mparts = sessions.memoria_partes(home, proj, st, prompt)
    inst_chars = len(mparts["instructions"])
    mem_chars = len("\n\n".join(x for x in (mparts["brief"], mparts["memory"]) if x))
    hist_chars = 0
    layers: dict[str, int] = {}
    pk: dict = {"chars": 0}
    if mode != "agente" and sess:
        if "history" not in excluded:
            pk = sessions.paquete_sesion(st, cfg, home, proj, sess, prompt, budget, en_seco=True, exclude=excluded)
            layers = dict(pk["capas"])
            hist_chars = sum(v for k, v in layers.items() if k != "memoria")
        else:
            mem_only = sessions.memoria_proyecto(home, proj, st, prompt, exclude=excluded)
            pk = {"chars": len(mem_only)}
            layers = {"memoria": len(mem_only)} if mem_only else {}
    else:
        mem_only = sessions.memoria_proyecto(home, proj, st, prompt, exclude=excluded)
        pk = {"chars": len(mem_only)}
        layers = {"memoria": len(mem_only)} if mem_only else {}
    attached_chars = 0
    mention_items = []
    active_paths: list[str] = []
    if "files" not in excluded:
        if raw_files:
            from .attachments import rutas
            for fpath in rutas(home, raw_files):
                active_paths.append(fpath.name)
                try:
                    attached_chars += fpath.stat().st_size
                except OSError:
                    pass
        from .mentions import resolve_mentions
        mres = resolve_mentions(prompt, repo_path, cfg.get("context_char_budget", 60000), cfg, strict=False)
        mention_items = mres["items"]
        for item in mention_items:
            if item.get("path"):
                active_paths.append(str(item["path"]))
        attached_chars += mres["total_chars"]
    elif prompt:
        from .mentions import parse_mentions
        mention_items = [{"raw": m["raw"], "kind": m["kind"], "path": None, "chars": 0, "tokens": 0, "empty": False, "error": None}
                         for m in parse_mentions(prompt)]
    kn_chars = 0
    if mode in ("chat", "council", "audit"):
        kn = projects.seleccionar_conocimiento(
            home, proj, prompt, cfg.get("knowledge_char_budget", 4000),
            active_paths=active_paths or None,
        )
        kn_chars = kn["chars"]
        if "knowledge" not in excluded and kn_chars:
            layers["conocimiento"] = kn_chars
    eff_inst = 0 if "instructions" in excluded else inst_chars
    eff_mem = 0 if "memory" in excluded else mem_chars
    eff_kn = 0 if "knowledge" in excluded else kn_chars
    eff_hist = 0 if "history" in excluded else hist_chars
    eff_files = 0 if "files" in excluded else attached_chars
    ctx_chars = eff_inst + eff_mem + eff_kn + eff_hist + eff_files
    breakdown = [
        {"key": "instructions", "chars": inst_chars, "tokens": inst_chars // 4,
         "excluded": "instructions" in excluded, "removable": True},
        {"key": "memory", "chars": mem_chars, "tokens": mem_chars // 4,
         "excluded": "memory" in excluded, "removable": True},
        {"key": "knowledge", "chars": kn_chars, "tokens": kn_chars // 4,
         "excluded": "knowledge" in excluded, "removable": True},
        {"key": "history", "chars": hist_chars, "tokens": hist_chars // 4,
         "excluded": "history" in excluded, "removable": True},
        {"key": "files", "chars": attached_chars, "tokens": attached_chars // 4,
         "excluded": "files" in excluded, "removable": True},
        {"key": "prompt", "chars": len(prompt), "tokens": len(prompt) // 4,
         "excluded": False, "removable": False},
    ]
    from . import adapters as _ad, router as _router
    data_class = body.get("data") if body.get("data") in ("personal", "public", "synthetic", "work") else "personal"
    prefer_mode = body.get("prefer") if body.get("prefer") in ("auto", "local", "commercial") else "auto"
    route_kind = "council" if mode == "council" else "ask"
    routing = _router.explain_routing(st, cfg, _ad.registry(cfg), data=data_class, prefer=prefer_mode, kind=route_kind, images=images_count,
                                      chars=len(prompt) + ctx_chars)
    estimates = estimate_context_providers(
        st, cfg, home, proj, mode, providers, len(prompt) + ctx_chars, images_count, routing["chosen"]
    )
    has_paid = any(r.get("commercial") for r in estimates)
    hint = _router.savings_hint(
        prompt,
        mode=mode,
        attached_chars=eff_files,
        has_paid_target=has_paid,
    )
    from . import permissions as _permisos
    try:
        mem_budget = _permisos.get(home, proj).get("memory_budget") or 1500
    except Exception:
        mem_budget = 1500
    return h._send(200, {
        "capas": layers, "chars": ctx_chars, "prompt_chars": len(prompt),
        "estimates": estimates,
        "routing": routing,
        "savings_hint": hint,
        "memory_budget": mem_budget,
        "layer_turns": {
            "literal": list(pk.get("literal_ids") or []),
            "retrieved": list(pk.get("recuperados_ids") or []),
        },
        "breakdown": breakdown,
        "mentions": mention_items,
        "excluded": sorted(excluded),
        "turnos_plegados": pk.get("turnos_plegados", 0),
        "plegado_estimado": pk.get("plegado_estimado", False),
        "compaction": pk.get("compaction"),
    })


def _post_compaction(h, body, _root):
    home, store = h.server.home, h._store()
    cfg = load_config(home)
    project, session = body.get("project"), body.get("session")
    if not all(isinstance(name, str) and sessions.NAME_RE.fullmatch(name) for name in (project, session)):
        raise PolicyError(messages.text("cli_err_invalid_project_or_session", cfg))
    action = body.get("action")
    if action == "preview":
        from .layers import PRESUPUESTOS
        budget = body.get("budget") or cfg.get("session_budget", "normal")
        if not isinstance(budget, str) or budget not in PRESUPUESTOS:
            raise PolicyError(messages.text("compact_stale", cfg))
        result = h.server.compaction.preview(store, cfg, project, session, budget, h.server.local_readiness)
    elif body.get("confirm") is not True:
        raise PolicyError(messages.text("compact_confirm", cfg))
    elif action == "generate":
        result = h.server.compaction.generate(store, cfg, home, project, session, body.get("ticket"),
                                              h.server.local_readiness)
    elif action == "apply":
        chat_compaction.apply(store, cfg, project, session, body.get("task"))
        result = {"applied": True}
    elif action == "restore":
        chat_compaction.restore(store, project, session)
        result = {"restored": True}
    else:
        raise PolicyError(messages.text("compact_stale", cfg))
    return h._send(200, result)


def _post_ficha(h, body, _root):
    proj, texto = body.get("project"), body.get("texto")
    if not isinstance(proj, str) or not isinstance(texto, str) or len(texto) > brief.MAX_CHARS:
        raise ValueError(messages.text("err_brief_size", limit=brief.MAX_CHARS))
    from .brief_cli import guardar_manual
    anterior = body.get("anterior")
    if not isinstance(anterior, str):
        raise ValueError(messages.text("err_brief_previous"))
    saved = guardar_manual(h.server.home, h._store(), proj, texto, anterior)
    if saved is None:
        return h._send(409, {"error": messages.text("err_brief_changed")})
    return h._send(200, saved)


def _post_project(h, body, _root):
    proj = body.get("project")
    inst = body.get("instrucciones")
    if not isinstance(proj, str) or not isinstance(inst, str):
        raise ValueError(messages.text("err_instructions_request"))
    projects.guardar_instrucciones(h.server.home, proj, inst)
    return h._send(200, {"ok": True, "chars": len(inst)})


def _post_chat(h, body, _root):
    proj = body.get("project")
    sess = body.get("session")
    if not isinstance(proj, str) or not isinstance(sess, str):
        raise ValueError(messages.text("err_chat_request"))
    if not {"title", "pinned", "estado"} & set(body):
        raise ValueError(messages.text("err_chat_fields"))
    st = h._store()
    if "title" in body and body["title"] is not None:
        projects.renombrar(st, proj, sess, body["title"])
    if "pinned" in body and body["pinned"] is not None:
        if not isinstance(body["pinned"], bool):
            raise ValueError(messages.text("err_pinned"))
        projects.fijar(st, proj, sess, body["pinned"])
    if "estado" in body:         # archive, move to trash, or restore; never deletes tasks
        projects.archivar(st, proj, sess, body["estado"])
    meta = projects.meta_sesiones(st).get((proj, sess)) or {}
    return h._send(200, {
        "project": proj,
        "session": sess,
        "title": meta.get("title"),
        "pinned": bool(meta.get("pinned", False)),
        "estado": meta.get("estado"),
    })


def _post_templates(h, body, _root):
    store, cfg = h._store(), load_config(h.server.home)
    action, project, name = body.get("action"), body.get("project"), body.get("name")
    try:
        if action == "save":
            result = templates.save(store, project, name, body.get("body"), original=body.get("original"), cfg=cfg)
        elif action == "remove":
            templates.remove(store, project, name, cfg)
            result = {"removed": True}
        elif action == "expand":
            result = {"prompt": templates.expand(store, project, name, body.get("values", {}), cfg)}
        else:
            raise PolicyError(messages.text("template_invalid_action", cfg))
        return h._send(200, result)
    except PolicyError as exc:
        return h._send(400, {"error": str(exc)})


def _post_settings(h, body, _root):
    return h._send(200, settings_post(h.server.home, load_config(h.server.home), body, store=h._store()))


def _post_model_preference(h, body, _root):
    cfg = load_config(h.server.home)
    if "selection" not in body:
        raise PolicyError(messages.text("model_pref_invalid", cfg))
    model_preferences.update(h._store(), cfg, body.get("project"), body.get("mode"), body["selection"])
    return h._send(200, {"saved": True})


def _post_project_init(h, body, _root):
    cfg = load_config(h.server.home)
    return h._send(200, apply_project_init(
        body.get("path"), body.get("approved"), body.get("confirm"), cfg
    ))


def _post_provider_setup(h, body, _root):
    from . import provider_setup
    home = h.server.home
    action = body.get("action")
    if action == "local":
        return h._send(200, {"provider": provider_setup.select_local(home, body.get("model"))})
    if action == "orchestrator":
        status = provider_setup.inspect(h._store(), load_config(home))
        return h._send(200, provider_setup.select_orchestrator(home, status, body.get("project"), body.get("name")))
    if action == "paid":
        provider_setup.configure_paid(home, body.get("enabled"))
        return h._send(200, {"ok": True})
    if action == "language":
        provider_setup.configure_language(home, body.get("language"))
        if getattr(h.server, "cuotas", None):
            h.server.cuotas.reintentar_fallos()
        return h._send(200, {"ok": True})
    raise ValueError(messages.text("err_setup_action"))


def _post_fork(h, body, _root):
    from .branches import bifurcar
    proj, sess, tid = body.get("project"), body.get("session"), body.get("task")
    if not all(isinstance(x, str) for x in (proj, sess, tid)) or not isinstance(body.get("include"), bool):
        raise ValueError(messages.text("err_fork_request"))
    return h._send(200, bifurcar(h._store(), proj, sess, tid, body["include"]))


def _post_ask(h, body, _root):
    return h._launch(ask_argv(body, h.server.home), recorded_failure=bool(body.get("auditor")))


def _post_later(h, body, _root):
    store, home, action = h._store(), h.server.home, body.get("action")
    if action == "add":
        result = later.add(store, load_config(home), home, body.get("project"), body.get("session"), body.get("kind"),
                           body.get("body"), body.get("when"))
        return h._send(200, result)
    if action not in ("cancel", "now") or type(body.get("id")) is not int:
        raise ValueError(messages.text("later_err_action"))
    if not (later.cancel if action == "cancel" else later.send_now)(store, body["id"]):
        raise LookupError(messages.text("later_err_gone"))
    if action == "now":
        later.tick(store, home, h._start)
    return h._send(200, {"ok": True})


def _post_today(h, body, _root):
    return h._send(200, {"dismissed": today.dismiss(h._store(), body.get("dismiss"))})


def _post_backup(h, body, _root):
    action, home = body.get("action"), h.server.home
    if action == "now":
        copy = backup.make(home)
        backup.prune(home)
        return h._send(200, copy)
    if action == "restore":
        if body.get("confirm") is not True:
            raise ValueError(messages.text("backup_err_confirm"))
        return h._send(200, backup.restore(h._store(), home, body.get("name"), load_config(home)))
    raise ValueError(messages.text("cmd_err_unknown_action"))


def _post_agent(h, body, _root):
    return h._launch(ui_agent.agent_argv(body, h.server.home))


def _post_run(h, body, _root):
    return h._run(body)


def _post_approve_plan(h, body, _root):
    return h._launch(ui_agent.approve_plan_argv(body))


def _post_apply(h, body, _root):
    tid = str(body.get("task") or "")
    return h._send(200, ui_agent.post_apply(h._store(), tid, body.get("selection")))


def _post_undo(h, body, _root):
    if body.get("confirm") is not True:
        raise PolicyError(messages.text("err_undo_confirm"))
    tid = str(body.get("task") or "")
    try:
        return h._send(200, ui_agent.post_undo(h._store(), h.server.home, tid))
    except LookupError as e:
        return h._send(404, {"error": str(e)})


def _post_pruebas(h, body, _root):
    from .project_tests import task_tests
    return h._send(200, task_tests(h._store(), h.server.home, body.get("task"), body.get("scope")))


def _post_checks(h, body, root):
    from .project_tests import project_failures
    from .sessions import valid
    project = str(body.get("project") or "general").strip() or "general"
    if not valid(project):
        raise ValueError(messages.text("err_project_invalid"))
    raw_repo = str(body.get("repo") or "").strip()
    folder = Path(raw_repo).expanduser() if raw_repo else Path(root)
    return h._send(200, project_failures(h.server.home, project, folder))


def _post_app_restart(h, body, root):
    if not getattr(h.server, "supervised", False) or body.get("confirm") is not True:
        raise PolicyError(messages.text("err_restart_confirm"))
    h._reap()
    if h.server.children:
        raise PolicyError(messages.text("err_restart_commands"))
    return h._send(200, ui_agent.restart_check(h._store(), h.server.home, root,
                                               body.get("task"), body.get("force") is True))


def _post_discard(h, body, _root):
    tid = str(body.get("task") or "")
    return h._send(200, ui_agent.post_discard(h._store(), tid))


def _post_memory(h, body, root):
    action = body.get("action")
    if action == "budget":
        from . import permissions as _permisos
        project = str(body.get("project") or "general").strip()
        mb = body.get("memory_budget")
        if mb is not None and (isinstance(mb, bool) or not isinstance(mb, int) or not 300 <= mb <= 12000):
            raise ValueError(messages.text("err_memory_budget_range"))
        saved = _permisos.set_(h.server.home, project, memory_budget=mb)
        return h._send(200, {"ok": True, "project": project, "memory_budget": saved.get("memory_budget") or 1500})
    if action == "close":
        nid = body.get("id")
        if type(nid) is not int or nid < 1:
            raise ValueError(messages.text("err_note_id"))
        argv = [sys.executable, "-B", "-m", "chorastra", "note", "close", str(nid)]
    elif action == "add":
        from .memory import KINDS
        kind = str(body.get("kind") or "decision").strip()
        text = str(body.get("text") or "").strip()
        project = str(body.get("project") or "general").strip()
        if kind not in KINDS:
            raise ValueError(messages.text("err_note_kind"))
        if not text or len(text) > 2000:
            raise ValueError(messages.text("err_note_size"))
        if not sessions.NAME_RE.fullmatch(project):
            raise ValueError(messages.text("err_project_invalid"))
        argv = [sys.executable, "-B", "-m", "chorastra", "note", "add", "--project", project, kind, "--", text]
    else:
        nid = body.get("id")
        if not isinstance(nid, int) or action not in ("accept", "reject"):
            raise ValueError(messages.text("err_proposal"))
        argv = [sys.executable, "-B", "-m", "chorastra", "memory", action, str(nid)]
    r = subprocess.run(argv, cwd=root, capture_output=True, text=True, encoding="utf-8",
                       errors="replace", stdin=subprocess.DEVNULL, timeout=30, env=h._child_env())
    return h._send(200 if r.returncode == 0 else 400, {"out": (r.stdout + r.stderr).strip()})


def _post_cancel(h, body, root):
    tid = str(body.get("task") or "")
    if not tid.startswith("T-") or len(tid) > 40:
        raise ValueError(messages.text("err_task"))
    argv = [sys.executable, "-B", "-m", "chorastra", "cancel", tid]
    r = subprocess.run(argv, cwd=root, capture_output=True, text=True, encoding="utf-8",
                       errors="replace", stdin=subprocess.DEVNULL, timeout=30, env=h._child_env())
    return h._send(200 if r.returncode == 0 else 400, {"out": (r.stdout + r.stderr).strip()})


def _post_plan_edit(h, body, _root):
    tid = str(body.get("task") or "").strip()
    step_n = body.get("step")
    has_text = "text" in body and body.get("text") is not None
    raw_type = body.get("type") if "type" in body else body.get("tipo")
    has_type = raw_type is not None
    if not tid.startswith("T-") or len(tid) > 40:
        raise ValueError(messages.text("err_task"))
    if type(step_n) is not int or step_n < 1:
        raise ValueError(messages.text("err_step"))
    if not has_text and not has_type:
        raise ValueError(messages.text("err_step_nothing"))
    new_text = body.get("text")
    if has_text and (not isinstance(new_text, str) or not new_text.strip() or len(new_text) > 1000):
        raise ValueError(messages.text("err_step_size"))
    new_type = None
    if has_type:
        if not isinstance(raw_type, str) or raw_type.strip().casefold() not in ("edit", "text"):
            raise ValueError(messages.text("err_step_type"))
        new_type = raw_type.strip().casefold()
    st = h._store()
    task, _ = st.task(tid)
    if not task or task.get("kind") != "plan":
        return h._send(404, {"error": messages.text("err_plan_missing")})
    meta = json.loads(task.get("meta") or "{}")
    if meta.get("ejecutado") or meta.get("step_results"):
        return h._send(409, {"error": messages.text("err_plan_started")})
    plan = meta.get("plan") or {}
    pasos = plan.get("pasos") or []
    target = next((p for p in pasos if p.get("n") == step_n and p.get("valido")), None)
    if target is None:
        return h._send(404, {"error": messages.text("err_step_missing")})
    if has_text:
        target["tarea"] = " ".join(new_text.strip().splitlines())
    if new_type is not None:
        target["tipo"] = new_type
    if isinstance(plan.get("steps"), list):
        for s_item in plan["steps"]:
            if isinstance(s_item, dict) and s_item.get("number") == step_n:
                if has_text:
                    s_item["task"] = target["tarea"]
                if new_type is not None:
                    s_item["type"] = new_type
    st.set_meta(tid, "plan.edit", plan=plan)
    return h._send(200, {"ok": True, "task": tid, "step": step_n, "text": target["tarea"], "type": target.get("tipo")})


def _post_verdict(h, body, root):
    tid = str(body.get("task") or "")
    if not tid.startswith("T-") or len(tid) > 40:
        raise ValueError(messages.text("err_task"))
    argv = [sys.executable, "-B", "-m", "chorastra", "verdict", tid]
    if body.get("value") not in ("aceptada", "rechazada", "accepted", "rejected"):
        raise ValueError(messages.text("err_verdict"))
    argv.append(body["value"])
    att = body.get("attempt")
    if att:
        if not (isinstance(att, str) and att.startswith("A-") and len(att) <= 40):
            raise ValueError(messages.text("err_attempt"))
        argv += ["--attempt", att]
    r = subprocess.run(argv, cwd=root, capture_output=True, text=True, encoding="utf-8",
                       errors="replace", stdin=subprocess.DEVNULL, timeout=30, env=h._child_env())
    return h._send(200 if r.returncode == 0 else 400, {"out": (r.stdout + r.stderr).strip()})


POST_ROUTES = {
    "/api/context": _post_context,
    "/api/ficha": _post_ficha,
    "/api/compaction": _post_compaction,
    "/api/project": _post_project,
    "/api/templates": _post_templates,
    "/api/chat": _post_chat,
    "/api/settings": _post_settings,
    "/api/model-preference": _post_model_preference,
    "/api/project-init": _post_project_init,
    "/api/provider-setup": _post_provider_setup,
    "/api/fork": _post_fork,
    "/api/ask": _post_ask,
    "/api/later": _post_later,
    "/api/today": _post_today,
    "/api/backup": _post_backup,
    "/api/agent": _post_agent,
    "/api/run": _post_run,
    "/api/approve-plan": _post_approve_plan,
    "/api/plan/edit": _post_plan_edit,
    "/api/apply": _post_apply,
    "/api/undo": _post_undo,
    "/api/pruebas": _post_pruebas,
    "/api/checks": _post_checks,
    "/api/app-restart": _post_app_restart,
    "/api/discard": _post_discard,
    "/api/memory": _post_memory,
    "/api/cancel": _post_cancel,
    "/api/verdict": _post_verdict,
}


def dispatch_post(h, path: str, body: dict, root: Path):
    """Dispatch an authenticated JSON POST request to its handler."""
    fn = POST_ROUTES.get(path)
    if fn is None:
        return h._send(404, {"error": messages.text("err_route")})
    return fn(h, body, root)
