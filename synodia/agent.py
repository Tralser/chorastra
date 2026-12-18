"""Modo agente (V1): el cliente oficial trabaja con herramientas de archivo solo sobre una copia de trabajo y sus
eventos se ven en vivo. Aplicar a la carpeta real es siempre una orden explícita (`aplicar --si` o la interfaz).
Siguen las guardas D13: el agente corre con SYNODIA_DEPTH y dentro del Job del intento, así que no puede
lanzar `synodia`."""
from __future__ import annotations

import json
import sys
from dataclasses import replace
from pathlib import Path

from . import permisos, workcopy
from .adapters import AGY_ARG_LIMIT, Antigravity, Claude, Codex, Spec, clean_env, native_exe
from .guard import check_nesting, check_self_call, running_inside
from .policy import PolicyError, admit, prompt_sha
from .runner import run_attempt

_TASK_NOTE = ("Trabajas en una copia de trabajo: edita solo archivos de esta carpeta. No ejecutes comandos de terminal "
              "(Synodia corre las pruebas después y el modo sin interfaz los deniega y corta el turno). No hagas commit.")


def _clip(text: str, limit: int = 160) -> str:
    clean = " ".join(text.split())
    return clean if len(clean) <= limit else clean[: limit - 1] + "…"


class ClaudeAgent(Claude):
    """Agente Claude Code limitado a lectura/edición de archivos en copia de trabajo."""

    def spec(self, prompt: str, model: str | None, cwd: str, effort: str | None = None, modo: str = "edicion",
             herramientas=None) -> Spec:
        argv = [
            native_exe("claude"),
            "-p",
            "--output-format", "stream-json",
            "--verbose",
            *permisos.flags("claude", modo, herramientas),       # V2: el modo del proyecto decide permisos y herramientas
            "--strict-mcp-config",
        ]
        if model:
            argv += ["--model", model]
        if effort:
            argv += ["--effort", {"none": "low"}.get(effort, effort)]
        env = {k: v for k, v in clean_env().items() if k.upper() not in self.NESTED}
        return Spec(argv, prompt, env, cwd=cwd, live=True)


class AgyAgent(Antigravity):
    """Agente Antigravity en sandbox con modo accept-edits y stream-json."""

    def spec(self, prompt: str, model: str | None, cwd: str, effort: str | None = None, modo: str = "edicion",
             herramientas=None) -> Spec:
        if "\x00" in prompt:
            raise ValueError("El prompt contiene un byte nulo.")
        safe = ("Solicitud:\n" + prompt) if prompt.lstrip()[:1] in ("/", "-") else prompt
        if len(safe) > AGY_ARG_LIMIT:
            raise ValueError(f"El prompt supera el límite de agy ({AGY_ARG_LIMIT} caracteres).")
        argv = [
            native_exe("agy"),
            "-p", safe,
            "--output-format", "stream-json",
            *permisos.flags("agy", modo),
            "--sandbox",
            "--settings", json.dumps({"useG1Credits": False}),
            "--model", self.resolve_model(model, effort),
        ]
        if effort:
            argv += ["--effort", effort]
        return Spec(argv, None, clean_env(), cwd=cwd, live=True)

    def parse(self, out: str, err: str, rc: int):
        """stream-json de agy: eventos {"event": "init"|"step_update"|"result", ...}; el final va en `result`."""
        for line in reversed((out or "").splitlines()):
            try:
                obj = json.loads(line)
            except json.JSONDecodeError:
                continue
            if isinstance(obj, dict) and obj.get("event") == "result" and isinstance(obj.get("result"), dict):
                return Antigravity.parse(self, json.dumps(obj["result"]), err, rc)
        return Antigravity.parse(self, out, err, rc)


class CodexAgent(Codex):
    """Codex en la copia de trabajo, sin elevar los permisos desde el cliente."""

    def spec(self, prompt: str, model: str | None, cwd: str, effort: str | None = None, modo: str = "edicion",
             herramientas=None) -> Spec:
        permissions = (["--ask-for-approval", "never"], permisos.flags("codex", modo, herramientas))
        spec = super().spec(prompt, model, effort=effort, permissions=permissions)
        return replace(spec, cwd=cwd, live=True)


AGENTS = {"claude": ClaudeAgent, "agy": AgyAgent, "codex": CodexAgent}


def summarize(ev: dict) -> str | None:
    """Resume un evento JSON de stream a una línea corta (<= 160 caracteres)."""
    if not isinstance(ev, dict):
        return None
    ev_type = ev.get("type")
    if ev_type in ("system", "user"):
        return None
    if ev_type == "assistant":
        msg = ev.get("message")
        content = msg.get("content") if isinstance(msg, dict) else None
        if not isinstance(content, list):
            return None
        parts: list[str] = []
        for item in content:
            if not isinstance(item, dict):
                continue
            itype = item.get("type")
            if itype == "text" and item.get("text"):
                parts.append(f"💬 {item['text']}")
            elif itype == "tool_use":
                name = item.get("name") or "?"
                inp = item.get("input") if isinstance(item.get("input"), dict) else {}
                target = inp.get("file_path") or inp.get("path") or inp.get("pattern") or ""
                parts.append(f"🔧 {name} {target}".strip())
        return _clip(" | ".join(parts)) if parts else None
    if ev_type == "result":
        is_err = ev.get("is_error") is True or ev.get("subtype") not in (None, "success")
        return "✖ error" if is_err else "✔ fin"

    if ev_type == "item.completed":                          # codex exec --json
        item = ev.get("item")
        if isinstance(item, dict):
            if item.get("type") == "agent_message":
                return _clip(f"💬 {item['text']}") if item.get("text") else None
            if item.get("type") == "file_change":
                return _clip("🔧 " + ", ".join(str(change.get("path", "")) for change in item.get("changes", []) or []
                                              if isinstance(change, dict)))
    if ev_type in ("turn.completed", "turn.failed"):
        return "✔ fin" if ev_type == "turn.completed" else "✖ error"

    if ev.get("event") == "step_update":                      # agy
        st = ev.get("step_update") if isinstance(ev.get("step_update"), dict) else {}
        if st.get("step_type") != "tool" or st.get("state") not in ("ACTIVE", "ERROR"):
            return None
        p = (st.get("tool_info") or {}).get("parameters") or {}
        target = p.get("Path") or p.get("TargetFile") or p.get("AbsolutePath") or p.get("CommandLine") or ""
        mark = "✖" if st.get("state") == "ERROR" else "🔧"
        return _clip(f"{mark} {st.get('tool_name') or '?'} {Path(target).name if p.get('CommandLine') is None else target}".strip())
    if ev.get("event") == "result":                           # agy
        r = ev.get("result") if isinstance(ev.get("result"), dict) else {}
        denied = ", ".join(d.get("display_name") or d.get("action") or "?" for d in r.get("denied_actions") or [])
        ok = r.get("status") == "SUCCESS" and r.get("response")
        return "✔ fin" if ok else _clip("✖ error" + (f" (denegado: {denied})" if denied else ""))
    return None


def stream_events(run_dir: Path, offset: int) -> tuple[list[str], int]:
    """Lee líneas JSON completas desde `offset` en stream.jsonl y devuelve resúmenes."""
    path = Path(run_dir) / "stream.jsonl"
    if not path.is_file():
        return [], offset
    with path.open("rb") as f:
        f.seek(offset)
        chunk = f.read()
    if not chunk:
        return [], offset
    last_nl = chunk.rfind(b"\n")
    if last_nl == -1:
        return [], offset
    complete = chunk[: last_nl + 1]
    new_offset = offset + len(complete)
    events: list[str] = []
    for raw_line in complete.splitlines():
        line = raw_line.decode("utf-8", errors="replace").strip()
        if not line:
            continue
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(ev, dict):
            summary = summarize(ev)
            if summary:
                events.append(summary)
    return events, new_offset


def run_agent(store, cfg: dict, home: Path, folder: Path, task: str, provider: str, model: str | None = None,
              effort: str | None = None, data: str = "personal", timeout_s: float = 1800, adapter=None,
              proyecto: str = "general", modo: str | None = None, confirmo_gasto: bool = False,
              via: str = "cli", session: str | None = None) -> str:
    """Crea la copia de trabajo y ejecuta el agente con los permisos del proyecto (V2); devuelve el id de tarea."""
    check_nesting(store)
    if adapter is None:
        if provider not in AGENTS:
            raise PolicyError(f"Agente desconocido: {provider!r}")
        adapter = AGENTS[provider]()
    admit(cfg, adapter, data)
    if isinstance(adapter, CodexAgent) and not adapter.simulated:
        check_self_call(adapter, False, running_inside())
    home_p = Path(home)
    cfgp = permisos.get(home_p, proyecto)
    modo = modo or cfgp["modo"]
    if modo not in permisos.MODES:
        raise PolicyError(f"Modo inválido: {modo!r}")
    if isinstance(adapter, CodexAgent):
        permisos.flags("codex", modo, cfgp["herramientas"])
    note = _TASK_NOTE if permisos.writes(modo) else (
        f"Modo {modo}: NO edites archivos. Responde con un plan concreto: archivos y cambios propuestos.")
    from .sessions import memoria_proyecto       # D45: el agente también sabe dónde está el proyecto
    ctx = memoria_proyecto(home, proyecto, store, task)
    prompt = f"## Memoria del proyecto\n{ctx}\n\n## Tarea\n{task}\n\n{note}" if ctx else f"{task}\n\n{note}"
    from .consumo import estimate
    est = estimate(store, adapter, len(prompt))
    permisos.check_spend(est, cfgp["umbral_tokens"], confirmo_gasto)
    tid, [aid] = store.create_task("agent", task, [{
        "provider": adapter.name, "model": model, "simulated": adapter.simulated,
        "prompt_sha": prompt_sha(task), "prompt_chars": len(task)}],
        meta={"data": data, "proyecto": proyecto, "modo": modo,
              **({"project": proyecto, "session": session} if session else {})})   # D43: el agente entra en el chat
    over = est.get("commercial") and cfgp["umbral_tokens"] is not None and (
        est.get("total") is None or est["total"] > cfgp["umbral_tokens"])
    if over:
        permisos.record(store, tid, "gasto", via, total=est.get("total"), umbral=cfgp["umbral_tokens"])
    try:
        info = workcopy.prepare(Path(folder), home_p, tid)
    except Exception as e:
        store.attempt_finish(aid, "failed", error_class="admission", error=str(e))
        raise
    store.set_meta(tid, "agent.workcopy", workcopy=info)
    run_attempt(store, tid, aid, adapter, prompt, model, home_p / "runs" / aid, timeout_s,
                {"cwd": info["cwd"], "effort": effort, "modo": modo, "herramientas": cfgp["herramientas"]})
    from .ficha_cli import al_terminar
    al_terminar(store, home_p, tid)
    return tid


def approve_plan(store, cfg: dict, home: Path, tid: str, via: str = "cli", adapter=None, **kw) -> str:
    """«Preguntar»: aprobar el plan de una tarea no escritora la relanza en modo edición con ese plan (V2)."""
    task, attempts = store.task(tid)
    meta = json.loads((task or {}).get("meta") or "{}")
    if not task or task.get("kind") != "agent" or permisos.writes(meta.get("modo", "edicion")):
        raise PolicyError(f"{tid} no es un plan de agente pendiente de aprobación.")
    att = attempts[-1] if attempts else None
    if not att or att["status"] != "succeeded" or not att.get("output"):
        raise PolicyError(f"El plan de {tid} no terminó bien: no hay nada que aprobar.")
    info = info_of(store, tid)
    folder = Path(info["folder"]) / info["rel"] if info.get("rel") else Path(info["folder"])
    new = run_agent(store, cfg, home, folder, f"{task['objective']}\n\nPlan aprobado:\n{att['output']}",
                    att["provider"], data=meta.get("data", "personal"), adapter=adapter,
                    proyecto=meta.get("proyecto", "general"), modo="edicion", via=via,
                    session=meta.get("session"), **kw)
    permisos.record(store, tid, "plan", via, nueva=new)
    workcopy.discard(info)                      # el plan no escribió nada: su copia sobra
    store.set_meta(tid, "agent.discarded", discarded=True)
    return new


def info_of(store, tid: str) -> dict:
    """La copia de trabajo de una tarea de agente (meta `workcopy`)."""
    task, _ = store.task(tid)
    if not task:
        raise PolicyError(f"Tarea no encontrada: {tid}")
    wc = json.loads(task.get("meta") or "{}").get("workcopy")
    if task.get("kind") != "agent" or not isinstance(wc, dict) or not wc.get("work"):
        raise PolicyError(f"La tarea {tid} no corresponde a un agente con copia de trabajo.")
    return wc


def _cli_env(args):
    from .cli import ctx                       # misma base y configuración que el resto de la CLI
    home, store, cfg = ctx()
    return store, cfg, home


def _parse_selection(files: list[dict], archivos: list[str], bloques: list[str]) -> dict[str, list[int] | None]:
    if not archivos and not bloques:
        return {f["path"]: None for f in files}
    selection: dict[str, list[int] | None] = {}
    for path in archivos:
        selection[path] = None
    for spec in bloques:
        if ":" not in spec:
            raise PolicyError(f"Formato de bloque inválido (esperado RUTA:ID): {spec!r}")
        ruta, id_str = spec.rsplit(":", 1)
        try:
            hunk_id = int(id_str)
        except ValueError as e:
            raise PolicyError(f"ID de bloque inválido en {spec!r}") from e
        if ruta not in selection:
            selection[ruta] = [hunk_id]
        elif selection[ruta] is not None:
            selection[ruta].append(hunk_id)
    return selection


def _cmd_agente(args) -> int:
    from .messages import text as msg_text
    store, cfg, home = _cli_env(args)
    if args.session:
        from .sessions import valid
        if not (valid(args.session) and valid(args.proyecto)):
            raise PolicyError(msg_text("cli_err_invalid_project_or_session", cfg))
    tid = run_agent(
        store,
        cfg,
        home,
        Path(args.carpeta),
        args.tarea,
        args.provider,
        model=args.model,
        effort=args.effort,
        data=args.data,
        timeout_s=args.timeout,
        proyecto=args.proyecto,
        modo=args.modo,
        confirmo_gasto=args.confirmo_gasto,
        session=args.session,
    )
    print(tid)
    rows = store.query(
        "SELECT status, usage, error FROM attempts WHERE task_id = ? ORDER BY rowid DESC LIMIT 1",
        (tid,),
    )
    if rows:
        row = rows[0]
        print(msg_text("cli_agent_status", cfg, status=row["status"]))
        u = json.loads(row["usage"]) if row["usage"] else {}
        if u:
            print(msg_text("cli_agent_tokens", cfg, input=u.get("input_total"),
                           cached=u.get("input_cached"), output=u.get("output")))
        if row["error"]:
            print(msg_text("cli_agent_error", cfg, error=row["error"]), file=sys.stderr)
    info = info_of(store, tid)
    if info.get("dirty"):
        print(msg_text("cli_agent_dirty_warn", cfg, files=", ".join(info["dirty"])), file=sys.stderr)
    print(workcopy.render(workcopy.changes(info), cfg))
    return 0 if (rows and rows[0]["status"] == "succeeded") else 1


def _cmd_cambios(args) -> int:
    store, cfg, _ = _cli_env(args)
    info = info_of(store, args.tarea)
    files = workcopy.changes(info)
    if args.json:
        print(json.dumps(files, ensure_ascii=False, indent=2))
    else:
        print(workcopy.render(files, cfg))
    return 0


def _cmd_aplicar(args) -> int:
    from .messages import text as msg_text
    store, cfg, _ = _cli_env(args)
    info = info_of(store, args.tarea)
    files = workcopy.changes(info)
    selection = _parse_selection(files, args.archivo, args.bloque)
    if not args.si:
        if not selection:
            print(msg_text("cli_apply_no_changes", cfg))
        else:
            print(msg_text("cli_apply_preview_header", cfg))
            for path, sel in selection.items():
                desc = msg_text("cli_apply_full_file", cfg) if sel is None else msg_text("cli_apply_blocks", cfg, blocks=sel)
                print(f"  {path}: {desc}")
        return 3
    res = workcopy.apply(info, selection)
    store.set_meta(args.tarea, "agent.applied", applied=res)
    permisos.record(store, args.tarea, "aplicar", "cli", archivos=res["applied"])
    print(msg_text("cli_apply_done", cfg, count=len(res["applied"]), plus=res["plus"], minus=res["minus"]))
    for c in res["conflicts"]:
        print(msg_text("cli_apply_conflict", cfg, path=c["path"], reason=c["reason"]), file=sys.stderr)
    return 1 if res["conflicts"] else 0


def _cmd_descartar(args) -> int:
    from .messages import text as msg_text
    store, cfg, _ = _cli_env(args)
    info = info_of(store, args.tarea)
    if not args.si:                              # borrar la copia es irreversible: siempre se pregunta (V2)
        print(msg_text("cli_discard_preview", cfg, work=info["work"]))
        return 3
    workcopy.discard(info)
    store.set_meta(args.tarea, "agent.discarded", discarded=True)
    permisos.record(store, args.tarea, "descartar", "cli")
    print(msg_text("cli_discard_done", cfg, task=args.tarea))
    return 0


def _cmd_aprobar_plan(args) -> int:
    from .messages import text as msg_text
    store, cfg, home = _cli_env(args)
    new = approve_plan(store, cfg, home, args.tarea, confirmo_gasto=args.confirmo_gasto)
    print(msg_text("cli_plan_approved_run", cfg, task=new))
    return 0


def _cmd_permisos(args) -> int:
    from .messages import text as msg_text
    _, cfg, home = _cli_env(args)
    cambios = {}
    if args.modo:
        cambios["modo"] = args.modo
    if args.herramientas:
        cambios["herramientas"] = None if args.herramientas == "todas" else args.herramientas.split(",")
    if args.umbral:
        cambios["umbral_tokens"] = None if args.umbral == "sin" else int(args.umbral)
    cfgp = permisos.set_(home, args.proyecto, **cambios) if cambios else permisos.get(home, args.proyecto)
    tools = ",".join(cfgp["herramientas"]) if cfgp["herramientas"] else msg_text("cli_perm_all_tools", cfg)
    threshold = cfgp["umbral_tokens"] if cfgp["umbral_tokens"] is not None else msg_text("no_threshold", cfg)
    print(msg_text("cli_perm_summary", cfg, project=args.proyecto, mode=cfgp["modo"], tools=tools, threshold=threshold))
    for prov in AGENTS:
        print(f"  {prov}: {' '.join(permisos.flags(prov, cfgp['modo'], cfgp['herramientas'] if prov == 'claude' else None))}")
    return 0


def _cmd_aprobaciones(args) -> int:
    store, cfg, _ = _cli_env(args)
    print(permisos.render(permisos.listar(store, args.dias), cfg))
    return 0


def register(sub) -> None:
    """Registra los subcomandos de agente en el parser principal de la CLI."""
    from .messages import catalog, installation_language
    labels = catalog(installation_language())
    p_ag = sub.add_parser("agente", help=labels["cli_help_agent"])
    p_ag.add_argument("carpeta")
    p_ag.add_argument("tarea")
    p_ag.add_argument("-p", "--provider", choices=sorted(AGENTS), default="claude")
    p_ag.add_argument("-m", "--model", default=None)
    p_ag.add_argument("--effort", choices=["none", "low", "medium", "high", "xhigh", "max"])
    p_ag.add_argument("--data", default="personal")
    p_ag.add_argument("--timeout", type=float, default=1800)
    p_ag.add_argument("--proyecto", default="general")
    p_ag.add_argument("--session", help=labels["cli_help_agent_session"])
    p_ag.add_argument("--modo", choices=permisos.MODES, help=labels["cli_help_agent_mode"])
    p_ag.add_argument("--confirmo-gasto", action="store_true", help=labels["cli_help_agent_confirm_spend"])
    p_ag.set_defaults(fn=_cmd_agente)

    p_ch = sub.add_parser("cambios", help=labels["cli_help_changes"])
    p_ch.add_argument("tarea")
    p_ch.add_argument("--json", action="store_true")
    p_ch.set_defaults(fn=_cmd_cambios)

    p_ap = sub.add_parser("aplicar", help=labels["cli_help_apply"])
    p_ap.add_argument("tarea")
    p_ap.add_argument("--archivo", action="append", default=[])
    p_ap.add_argument("--bloque", action="append", default=[])
    p_ap.add_argument("--si", action="store_true")
    p_ap.set_defaults(fn=_cmd_aplicar)

    p_ds = sub.add_parser("descartar", help=labels["cli_help_discard"])
    p_ds.add_argument("tarea")
    p_ds.add_argument("--si", action="store_true")
    p_ds.set_defaults(fn=_cmd_descartar)

    x = sub.add_parser("aprobar-plan", help=labels["cli_help_approve_plan"])
    x.add_argument("tarea")
    x.add_argument("--confirmo-gasto", action="store_true")
    x.set_defaults(fn=_cmd_aprobar_plan)
    x = sub.add_parser("permisos", help=labels["cli_help_permissions"])
    x.add_argument("proyecto", nargs="?", default="general")
    x.add_argument("--modo", choices=permisos.MODES)
    x.add_argument("--herramientas", help=labels["cli_help_permissions_tools"])
    x.add_argument("--umbral", help=labels["cli_help_permissions_threshold"])
    x.set_defaults(fn=_cmd_permisos)
    x = sub.add_parser("aprobaciones", help=labels["cli_help_approvals"])
    x.add_argument("--dias", type=float, default=7)
    x.set_defaults(fn=_cmd_aprobaciones)
