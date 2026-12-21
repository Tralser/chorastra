"""Agent mode: the official client works with file tools only inside a working copy while its
events stream live. Applying changes to the real folder is always an explicit command (`aplicar --si` or the UI).
Nesting guards still apply: the agent runs with CHORASTRA_DEPTH inside the attempt's Job, so it cannot
spawn `chorastra`."""
from __future__ import annotations

import json
import sys
from dataclasses import replace
from pathlib import Path, PureWindowsPath

from . import messages, permisos, term, workcopy
from .adapters import Antigravity, Claude, Codex, Spec, clean_env, native_exe, validate_agy_argv
from .guard import check_nesting, check_self_call, running_inside
from .policy import PolicyError, admit, prompt_sha
from .runner import run_attempt
from .task_metadata import canonical_agent_mode, legacy_agent_mode

_TASK_NOTE = ("You are working in a temporary copy. Edit files only within this folder. "
              "Do not run terminal commands. Chorastra runs the tests afterwards, and the client "
              "rejects terminal commands and ends the turn. Do not commit.")


def _clip(text: str, limit: int = 160) -> str:
    clean = " ".join(text.split())
    return clean if len(clean) <= limit else clean[: limit - 1] + "…"


class ClaudeAgent(Claude):
    """Claude Code agent restricted to reading/editing files in a working copy."""

    def spec(self, prompt: str, model: str | None, cwd: str, effort: str | None = None, modo: str = "edicion",
             herramientas=None) -> Spec:
        from .adapters import validate_cli_token, validate_effort
        validate_cli_token(model, "model")
        validate_effort(effort)
        argv = [
            native_exe("claude"),
            "-p",
            "--output-format", "stream-json",
            "--verbose",
            *permisos.flags("claude", modo, herramientas),       # project mode decides permissions and tools
            "--strict-mcp-config",
        ]
        if model:
            argv += ["--model", model]
        if effort:
            argv += ["--effort", {"none": "low"}.get(effort, effort)]
        env = {k: v for k, v in clean_env().items() if k.upper() not in self.NESTED}
        return Spec(argv, prompt, env, cwd=cwd, live=True)


class AgyAgent(Antigravity):
    """Antigravity agent in sandbox with accept-edits mode and stream-json."""

    def spec(self, prompt: str, model: str | None, cwd: str, effort: str | None = None, modo: str = "edicion",
             herramientas=None) -> Spec:
        from .adapters import validate_cli_token, validate_effort
        validate_cli_token(model, "model")
        validate_effort(effort)
        if "\x00" in prompt:
            raise ValueError(messages.text("cli_agent_null_prompt"))
        safe = ("Request:\n" + prompt) if prompt.lstrip()[:1] in ("/", "-") else prompt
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
        validate_agy_argv(argv)
        return Spec(argv, None, clean_env(), cwd=cwd, live=True)

    def parse(self, out: str, err: str, rc: int):
        """agy stream-json: {"event": "init"|"step_update"|"result", ...} events; final output is in `result`."""
        for line in reversed((out or "").splitlines()):
            try:
                obj = json.loads(line)
            except json.JSONDecodeError:
                continue
            if isinstance(obj, dict) and obj.get("event") == "result" and isinstance(obj.get("result"), dict):
                return Antigravity.parse(self, json.dumps(obj["result"]), err, rc)
        return Antigravity.parse(self, out, err, rc)


class CodexAgent(Codex):
    """Codex in the working copy, without elevating client permissions."""

    def spec(self, prompt: str, model: str | None, cwd: str, effort: str | None = None, modo: str = "edicion",
             herramientas=None) -> Spec:
        permissions = (["--ask-for-approval", "never"], permisos.flags("codex", modo, herramientas))
        spec = super().spec(prompt, model, effort=effort, permissions=permissions)
        return replace(spec, cwd=cwd, live=True)


AGENTS = {"claude": ClaudeAgent, "agy": AgyAgent, "codex": CodexAgent}


def summarize(ev: dict) -> str | None:
    """Summarize a JSON stream event into a short line (<= 160 chars)."""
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
        label = (PureWindowsPath(target).name if "\\" in target else Path(target).name) if p.get("CommandLine") is None else target
        return _clip(f"{mark} {st.get('tool_name') or '?'} {label}".strip())
    if ev.get("event") == "result":                           # agy
        r = ev.get("result") if isinstance(ev.get("result"), dict) else {}
        denied = ", ".join(d.get("display_name") or d.get("action") or "?" for d in r.get("denied_actions") or [])
        ok = r.get("status") == "SUCCESS" and r.get("response")
        return "✔ fin" if ok else _clip("✖ error" + (f" (denegado: {denied})" if denied else ""))
    return None


def stream_events(run_dir: Path, offset: int) -> tuple[list[str], int]:
    """Read complete JSON lines from `offset` in stream.jsonl and return summaries."""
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


def _auto_verify(store, home_p: Path, tid: str, cfgp: dict) -> dict | None:
    """Run the project's approved test command on the working copy at 0 tokens."""
    if not cfgp.get("pruebas"):
        return None
    import time
    from . import pruebas
    try:
        out = pruebas.task_tests(store, home_p, tid, "copia")
        return out.get("resultado")
    except (PolicyError, ValueError, OSError, RuntimeError) as exc:
        result = {"argv": list(cfgp["pruebas"]), "rc": -1, "duracion": 0.0, "salida": str(exc)}
        with store.tx() as c:
            row = c.execute("SELECT meta FROM tasks WHERE id=?", (tid,)).fetchone()
            current = json.loads(row["meta"] or "{}")
            current.setdefault("pruebas", {})["copia"] = result
            c.execute("UPDATE tasks SET meta=?, updated_at=? WHERE id=?",
                      (json.dumps(current, ensure_ascii=False), time.time(), tid))
            store.event(c, "agent.pruebas", tid, alcance="copia", rc=-1)
        return result


def _render_verify_lines(verify: dict | None, cfg, th: term.Theme,
                         *, show_none: bool = False, show_output: bool = False) -> list[str]:
    from .messages import text as msg_text
    if verify is None:
        return [th.item(th.icon("off"), msg_text("cli_verify_none", cfg), name_width=1, name_color="muted")] if show_none else []
    cmd = " ".join(str(x) for x in (verify.get("argv") or []))
    duration = verify.get("duracion", 0)
    rc = verify.get("rc")
    if rc == 0:
        return th.wrap_item(
            th.icon("local", color="ok"), "", msg_text("cli_verify_passed", cfg, duration=duration, command=cmd),
            name_width=0, detail_color="ok",
        )
    lines = th.wrap_item(
        th.icon("error"), "", msg_text("cli_verify_failed", cfg, rc=rc, duration=duration, command=cmd),
        name_width=0, detail_color="error",
    )
    if show_output and verify.get("salida"):
        tail = [ln for ln in str(verify["salida"]).splitlines() if ln.strip()][-10:]
        for ln in tail:
            lines.extend(th.wrap(ln, indent=4, color="muted"))
    return lines


def _latest_applied_task(store, cfg=None) -> tuple[str, str]:
    from .messages import text as msg_text
    rows = store.query("SELECT id, meta FROM tasks WHERE kind = 'agent' ORDER BY updated_at DESC")
    for row in rows:
        meta = json.loads(row.get("meta") or "{}")
        applied = meta.get("applied") if isinstance(meta.get("applied"), dict) else {}
        cp_rel = applied.get("checkpoint")
        undone = meta.get("undone") if isinstance(meta.get("undone"), dict) else {}
        if cp_rel and not undone.get("undone"):
            return row["id"], str(cp_rel)
    raise PolicyError(msg_text("cli_undo_none", cfg))


def _undo_target(store, home: Path, tid: str | None, cfg=None) -> tuple[str, dict, str]:
    from .messages import text as msg_text
    if not tid:
        tid, cp_rel = _latest_applied_task(store, cfg)
        info = info_of(store, tid, cfg, home=home)
        return tid, info, cp_rel
    info = info_of(store, tid, cfg, home=home)
    task, _ = store.task(tid)
    meta = json.loads((task or {}).get("meta") or "{}")
    applied = meta.get("applied") if isinstance(meta.get("applied"), dict) else {}
    cp_rel = applied.get("checkpoint")
    if not cp_rel:
        raise PolicyError(msg_text("cli_undo_no_checkpoint", cfg, task=tid))
    return tid, info, str(cp_rel)


def _effective_scope(home: Path, proyecto: str, task_meta: dict | None = None,
                     cli_allow=None, cli_deny=None) -> dict[str, list[str]]:
    cfgp = permisos.get(home, proyecto)
    saved = (task_meta or {}).get("scope") if isinstance((task_meta or {}).get("scope"), dict) else {}
    allow_raw = cli_allow if cli_allow else (saved.get("allow") if saved.get("allow") else cfgp.get("allow_paths"))
    deny_raw = [
        *(cfgp.get("deny_paths") or []),
        *(saved.get("deny") or []),
        *(cli_deny or []),
    ]
    return {
        "allow": workcopy.normalize_patterns(allow_raw),
        "deny": workcopy.normalize_patterns(deny_raw),
    }


def _scope_violation_text(violation: dict, cfg) -> str:
    from .messages import text as msg_text
    if violation.get("reason") == "denied_pattern":
        return msg_text("scope_blocked_denied", cfg, path=violation["path"], pattern=violation["pattern"])
    return msg_text("scope_blocked_outside", cfg, path=violation["path"], pattern=violation["pattern"])


def _render_scope_warnings(violations: list[dict], cfg, th: term.Theme) -> list[str]:
    from .messages import text as msg_text
    if not violations:
        return []
    lines = [th.section(msg_text("cli_scope_warning_header", cfg, count=len(violations)))]
    for v in violations:
        lines.extend(th.wrap_item(
            th.icon("error"), "", _scope_violation_text(v, cfg),
            name_width=0, detail_color="error",
        ))
    return lines


def _resolve_agent_adapter(cfg: dict, provider: str, adapter=None):
    """Resolve an official CLI agent adapter or a free local profile for local-agent mode."""
    if adapter is not None:
        import inspect
        try:
            has_cwd = "cwd" in inspect.signature(adapter.spec).parameters
        except (TypeError, ValueError):
            has_cwd = False
        is_local = (
            provider not in AGENTS
            and not isinstance(adapter, tuple(AGENTS.values()))
            and not has_cwd
            and not getattr(adapter, "commercial", True)
        )
        return adapter, is_local
    if provider in AGENTS:
        return AGENTS[provider](), False
    from .adapters import registry
    reg = registry(cfg)
    candidate = reg.get(provider)
    if candidate is not None and not candidate.commercial:
        return candidate, True
    raise PolicyError(messages.text("cli_agent_unknown", cfg, provider=provider))


def run_agent(store, cfg: dict, home: Path, folder: Path, task: str, provider: str, model: str | None = None,
              effort: str | None = None, data: str = "personal", timeout_s: float = 1800, adapter=None,
              proyecto: str = "general", modo: str | None = None, confirmo_gasto: bool = False,
              via: str = "cli", session: str | None = None, progress: bool = True,
              auto_verify: bool = True, allow_paths=None, deny_paths=None,
              continue_from: str | None = None) -> str:
    """Create (or continue) the working copy and run the agent with the project's permissions; return the task ID."""
    check_nesting(store)
    adapter, is_local_agent = _resolve_agent_adapter(cfg, provider, adapter)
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
        "Do not edit files. Return a concrete plan listing files and proposed changes.")
    from .sessions import memoria_proyecto       # agent also knows where the project stands
    ctx = memoria_proyecto(home, proyecto, store, task)
    prompt = f"## Project memory\n{ctx}\n\n## Task\n{task}\n\n{note}" if ctx else f"{task}\n\n{note}"
    from .consumo import estimate
    est = estimate(store, adapter, len(prompt))
    permisos.check_spend(est, cfgp["umbral_tokens"], confirmo_gasto)
    reused_info = None
    if continue_from:
        src_task, _ = store.task(continue_from)
        if not src_task or src_task.get("kind") != "agent":
            raise PolicyError(f"Task {continue_from} is not an agent task.")
        src_meta = json.loads(src_task.get("meta") or "{}")
        if src_meta.get("discarded"):
            raise PolicyError(f"Working copy for {continue_from} was already discarded.")
        if src_meta.get("applied"):
            raise PolicyError(f"Working copy for {continue_from} was already applied.")
        src_info = info_of(store, continue_from, cfg, home=home_p)
        if Path(src_info["folder"]).resolve() != Path(folder).resolve():
            raise PolicyError("Cannot continue a working copy from a different folder.")
        if not Path(src_info["work"]).exists():
            raise PolicyError(f"Working copy for {continue_from} no longer exists.")
        reused_info = {**src_info, "continued_from": continue_from}
    scope = _effective_scope(home_p, proyecto, cli_allow=allow_paths, cli_deny=deny_paths)
    tid, [aid] = store.create_task("agent", task, [{
        "provider": adapter.name, "model": model, "simulated": adapter.simulated,
        "prompt_sha": prompt_sha(task), "prompt_chars": len(task)}],
        meta={"data": data, "project": proyecto, "mode": canonical_agent_mode(modo),
              "proyecto": proyecto, "modo": modo,
              **({"local_agent": True} if is_local_agent else {}),
              **({"continued_from": continue_from} if continue_from else {}),
              **({"scope": scope} if scope["allow"] or scope["deny"] else {}),
              **({"session": session} if session else {})})
    over = est.get("commercial") and cfgp["umbral_tokens"] is not None and (
        est.get("total") is None or est["total"] > cfgp["umbral_tokens"])
    if over:
        permisos.record(store, tid, "gasto", via, total=est.get("total"), umbral=cfgp["umbral_tokens"])
    if reused_info is not None:
        info = reused_info
    else:
        try:
            info = workcopy.prepare(Path(folder), home_p, tid)
        except Exception as e:
            store.attempt_finish(aid, "failed", error_class="admission", error=str(e))
            raise
    store.set_meta(tid, "agent.workcopy", workcopy=info)
    run_dir = home_p / "runs" / aid
    stream_state = {"offset": 0, "last": None}

    if is_local_agent:
        from . import local_agent
        prompt = local_agent.build_local_prompt(
            Path(info["cwd"]), task, writes=permisos.writes(modo), memory_ctx=ctx,
        )

    def _latest_event() -> str | None:
        try:
            events, new_offset = stream_events(run_dir, stream_state["offset"])
        except OSError:
            return stream_state["last"]
        stream_state["offset"] = new_offset
        if events:
            stream_state["last"] = events[-1]
        return stream_state["last"]

    from .cli import _run_with_progress
    attempt_opts = None if is_local_agent else {
        "cwd": info["cwd"], "effort": effort, "modo": modo, "herramientas": cfgp["herramientas"],
    }
    _run_with_progress(
        lambda: run_attempt(store, tid, aid, adapter, prompt, model, run_dir, timeout_s, attempt_opts),
        [adapter.name],
        home_p / "runs",
        [aid],
        cfg,
        enabled=progress and via == "cli",
        status_key="cli_progress_agent_running",
        activity_fn=_latest_event,
    )
    if is_local_agent and permisos.writes(modo):
        rows = store.query("SELECT status, output FROM attempts WHERE id = ?", (aid,))
        if rows and rows[0]["status"] == "succeeded":
            from . import local_agent
            blocks = local_agent.parse_edit_blocks(rows[0].get("output") or "")
            if blocks:
                applied_local = local_agent.apply_edit_blocks(
                    Path(info["cwd"]), blocks, allow=scope["allow"], deny=scope["deny"],
                )
                store.set_meta(tid, "agent.local_edits", local_agent_edits=applied_local)
    if auto_verify and permisos.writes(modo) and cfgp.get("pruebas"):
        rows = store.query("SELECT status FROM attempts WHERE id = ?", (aid,))
        if rows and rows[0]["status"] == "succeeded":
            _auto_verify(store, home_p, tid, cfgp)
    from .ficha_cli import al_terminar
    al_terminar(store, home_p, tid)
    return tid


def approve_plan(store, cfg: dict, home: Path, tid: str, via: str = "cli", adapter=None, **kw) -> str:
    """'Ask' mode: approving a non-writing task's plan relaunches it in edit mode with that plan."""
    task, attempts = store.task(tid)
    meta = json.loads((task or {}).get("meta") or "{}")
    if not task or task.get("kind") != "agent" or permisos.writes(legacy_agent_mode(meta)):
        raise PolicyError(f"{tid} no es un plan de agente pendiente de aprobación.")
    att = attempts[-1] if attempts else None
    if not att or att["status"] != "succeeded" or not att.get("output"):
        raise PolicyError(f"El plan de {tid} no terminó bien: no hay nada que aprobar.")
    info = info_of(store, tid, cfg)
    folder = Path(info["folder"]) / info["rel"] if info.get("rel") else Path(info["folder"])
    new = run_agent(store, cfg, home, folder, f"{task['objective']}\n\nApproved plan:\n{att['output']}",
                    att["provider"], data=meta.get("data", "personal"), adapter=adapter,
                    proyecto=meta.get("project") or meta.get("proyecto", "general"), modo="edicion", via=via,
                    session=meta.get("session"), **kw)
    permisos.record(store, tid, "plan", via, nueva=new)
    workcopy.discard(info, home=home)           # plan did not write anything: its copy is unneeded
    store.set_meta(tid, "agent.discarded", discarded=True)
    return new


def info_of(store, tid: str, cfg=None, home: Path | None = None) -> dict:
    """The working copy metadata (`workcopy`) for an agent task."""
    from .messages import text as msg_text
    task, _ = store.task(tid)
    if not task:
        raise PolicyError(msg_text("cli_err_task_not_found", cfg, task=tid))
    wc = json.loads(task.get("meta") or "{}").get("workcopy")
    if task.get("kind") != "agent" or not isinstance(wc, dict) or not wc.get("work"):
        raise PolicyError(msg_text("agent_err_not_workcopy", cfg, task=tid))
    base_home = Path(home if home is not None else store.path.parent).resolve()
    work_root = (base_home / "work").resolve()
    work_res = Path(wc["work"]).resolve()
    if not work_res.is_relative_to(work_root) or work_res == work_root:
        raise PolicyError(msg_text("sec_workcopy_outside_home", cfg, path=wc["work"]))
    return wc


def _cli_env(args):
    from .cli import ctx                       # same database and configuration as the rest of the CLI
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
        allow_paths=args.allow_path,
        deny_paths=args.deny_path,
        continue_from=getattr(args, "continue_copy", None),
    )
    th = term.current()
    rows = store.query(
        "SELECT status, usage, error, error_class FROM attempts WHERE task_id = ? ORDER BY rowid DESC LIMIT 1",
        (tid,),
    )
    status = rows[0]["status"] if rows else ""
    out = [th.header(msg_text("cli_agent_title", cfg), tid), ""]
    if rows:
        row = rows[0]
        out.extend(th.wrap_item(th.status_icon(status), args.provider, msg_text("cli_agent_status", cfg, status=status),
                                name_width=10, detail_color=th.status_tone(status)))
        u = json.loads(row["usage"]) if row["usage"] else {}
        if u:
            out.extend(th.wrap(msg_text("cli_agent_tokens", cfg, input=u.get("input_total"),
                                        cached=u.get("input_cached"), output=u.get("output")), indent=4, color="muted"))
        if row["error"]:
            from .cli_tasks import _attempt_error_hint

            err_th = term.current(sys.stderr)
            hint = _attempt_error_hint(tid, args.provider, row["error_class"], row["error"], cfg)
            detail = hint or msg_text("cli_agent_error", cfg, error=row["error"])
            for line in err_th.wrap(detail, indent=2, color="error"):
                print(line, file=sys.stderr)
    info = info_of(store, tid, cfg)
    if info.get("dirty"):
        err_th = term.current(sys.stderr)
        for line in err_th.wrap(msg_text("cli_agent_dirty_warn", cfg, files=", ".join(info["dirty"])), indent=2, color="warn"):
            print(line, file=sys.stderr)
    task_row, _ = store.task(tid)
    task_meta = json.loads((task_row or {}).get("meta") or "{}")
    verify = (task_meta.get("pruebas") or {}).get("copia")
    verify_lines = _render_verify_lines(verify, cfg, th, show_output=True)
    if verify_lines:
        out.append("")
        out.extend(verify_lines)
    files = workcopy.changes(info)
    scope = _effective_scope(home, args.proyecto, task_meta=task_meta)
    violations = workcopy.check_scope([f["path"] for f in files], scope["allow"], scope["deny"])
    if violations:
        out.append("")
        out.extend(_render_scope_warnings(violations, cfg, th))
    out.append("")
    out.append(workcopy.render(files, cfg, theme=th))
    print("\n".join(out))
    return 0 if (rows and rows[0]["status"] == "succeeded") else 1


def _cmd_cambios(args) -> int:
    from .messages import text as msg_text
    store, cfg, home = _cli_env(args)
    info = info_of(store, args.tarea, cfg)
    files = workcopy.changes(info)
    if args.json:
        print(json.dumps(files, ensure_ascii=False, indent=2))
    else:
        task_row, _ = store.task(args.tarea)
        task_meta = json.loads((task_row or {}).get("meta") or "{}")
        project = task_meta.get("project") or task_meta.get("proyecto") or "general"
        scope = _effective_scope(home, project, task_meta=task_meta)
        violations = workcopy.check_scope([f["path"] for f in files], scope["allow"], scope["deny"])
        th = term.current()
        parts = [th.header(msg_text("cli_changes_title", cfg), args.tarea), ""]
        if violations:
            parts.extend(_render_scope_warnings(violations, cfg, th))
            parts.append("")
        parts.append(workcopy.render(files, cfg, theme=th))
        print("\n".join(parts))
    return 0


def _cmd_aplicar(args) -> int:
    from .messages import text as msg_text
    store, cfg, home = _cli_env(args)
    info = info_of(store, args.tarea, cfg, home=home)
    files = workcopy.changes(info)
    selection = _parse_selection(files, args.archivo, args.bloque)
    task_row, _ = store.task(args.tarea)
    task_meta = json.loads((task_row or {}).get("meta") or "{}")
    project = task_meta.get("project") or task_meta.get("proyecto") or "general"
    scope = _effective_scope(home, project, task_meta=task_meta, cli_allow=args.allow_path, cli_deny=args.deny_path)
    violations = workcopy.check_scope(list(selection), scope["allow"], scope["deny"])
    blocked = {v["path"]: v for v in violations}
    th = term.current()
    if not args.si:
        verify = (task_meta.get("pruebas") or {}).get("copia")
        out = [th.header(msg_text("cli_apply_title", cfg), args.tarea), ""]
        out.extend(_render_verify_lines(verify, cfg, th, show_none=True))
        if violations:
            out.append("")
            out.extend(_render_scope_warnings(violations, cfg, th))
        out.append("")
        if not selection:
            out.append(th.item(th.icon("off"), msg_text("cli_apply_no_changes", cfg), name_width=1, name_color="muted"))
        else:
            out.append(th.section(msg_text("cli_apply_preview_header", cfg)))
            for path, sel in selection.items():
                desc = msg_text("cli_apply_full_file", cfg) if sel is None else msg_text("cli_apply_blocks", cfg, blocks=sel)
                if path in blocked:
                    out.extend(th.wrap_item(th.icon("error"), "", f"{path}: {desc}", name_width=0, detail_color="error"))
                else:
                    out.extend(th.wrap_item(th.icon("local"), "", f"{path}: {desc}", name_width=0, detail_color="cream"))
        print("\n".join(out))
        return 3
    allowed_selection = {p: s for p, s in selection.items() if p not in blocked}
    cp_dir = workcopy.new_checkpoint_dir(home, args.tarea)[1] if allowed_selection else None
    res = workcopy.apply(info, allowed_selection, checkpoint_dir=cp_dir) if allowed_selection else {
        "applied": [], "conflicts": [], "plus": 0, "minus": 0,
    }
    for v in violations:
        res["conflicts"].append({"path": v["path"], "reason": _scope_violation_text(v, cfg)})
    if res["applied"]:
        store.set_meta(args.tarea, "agent.applied", applied=res, undone=None)
        permisos.record(store, args.tarea, "aplicar", "cli", archivos=res["applied"])
    out = [
        th.header(msg_text("cli_apply_title", cfg), args.tarea),
        "",
        *th.summary_lines(msg_text("cli_apply_done", cfg, count=len(res["applied"]), plus=res["plus"], minus=res["minus"]), color="cyan"),
    ]
    if res.get("checkpoint"):
        out.extend(th.wrap(msg_text("cli_apply_checkpoint_saved", cfg, task=args.tarea), indent=2, color="muted"))
    print("\n".join(out))
    for c in res["conflicts"]:
        err_th = term.current(sys.stderr)
        for line in err_th.wrap(msg_text("cli_apply_conflict", cfg, path=c["path"], reason=c["reason"]), indent=2, color="error"):
            print(line, file=sys.stderr)
    return 1 if res["conflicts"] else 0


def _undo_reason_label(reason: str, cfg) -> str:
    from .messages import text as msg_text
    key_map = {
        "modified_by_user": "undo_reason_modified",
        "deleted_by_user": "undo_reason_deleted",
        "recreated_by_user": "undo_reason_recreated",
        "replaced_with_dir": "undo_reason_dir",
        "missing_backup": "undo_reason_missing_backup",
        "already_reverted": "undo_reason_already",
    }
    return msg_text(key_map[reason], cfg) if reason in key_map else reason


def _cmd_deshacer(args) -> int:
    from .messages import text as msg_text
    store, cfg, home = _cli_env(args)
    tid, info, cp_rel = _undo_target(store, home, args.tarea, cfg)
    th = term.current()
    if not args.si:
        preview = workcopy.preview_undo(info, home, cp_rel)
        if args.json:
            print(json.dumps(preview, ensure_ascii=False, indent=2))
            return 3
        out = [th.header(msg_text("cli_undo_title", cfg), tid), ""]
        if not preview["items"]:
            out.append(th.item(th.icon("off"), msg_text("undo_nothing", cfg), name_width=1, name_color="muted"))
        else:
            out.append(th.section(msg_text("cli_undo_preview_header", cfg)))
            action_keys = {
                "restore": ("undo_action_restore", "local", "cyan"),
                "recreate": ("undo_action_recreate", "local", "ok"),
                "delete": ("undo_action_delete", "warn", "warn"),
                "noop": ("undo_action_noop", "off", "muted"),
            }
            for item in preview["items"]:
                if item["action"] == "conflict":
                    reason = _undo_reason_label(item["reason"], cfg)
                    out.extend(th.wrap_item(
                        th.icon("error"), "",
                        msg_text("undo_conflict_item", cfg, path=item["path"], reason=reason),
                        name_width=0, detail_color="error",
                    ))
                else:
                    lbl_key, icon_name, color = action_keys[item["action"]]
                    out.extend(th.wrap_item(
                        th.icon(icon_name, color=color), "", f"{item['path']}: {msg_text(lbl_key, cfg)}",
                        name_width=0, detail_color=color,
                    ))
            if not preview["revertible"]:
                out.append("")
                key = "undo_only_conflicts" if preview["conflicts"] else "undo_nothing"
                out.extend(th.wrap(msg_text(key, cfg), indent=2, color="warn" if preview["conflicts"] else "muted"))
        print("\n".join(out))
        return 3
    res = workcopy.undo_apply(info, home, cp_rel)
    store.set_meta(tid, "agent.undone", undone=res)
    permisos.record(store, tid, "deshacer", "cli", archivos=res["reverted"])
    if args.json:
        print(json.dumps(res, ensure_ascii=False, indent=2))
        return 1 if res["conflicts"] else 0
    out = [
        th.header(msg_text("cli_undo_title", cfg), tid),
        "",
        *th.summary_lines(msg_text("cli_undo_done", cfg, count=len(res["reverted"])), color="cyan"),
    ]
    print("\n".join(out))
    for c in res["conflicts"]:
        err_th = term.current(sys.stderr)
        reason = _undo_reason_label(c["reason"], cfg)
        for line in err_th.wrap(msg_text("undo_conflict_item", cfg, path=c["path"], reason=reason), indent=2, color="error"):
            print(line, file=sys.stderr)
    return 1 if res["conflicts"] else 0


def _cmd_descartar(args) -> int:
    from .messages import text as msg_text
    store, cfg, home = _cli_env(args)
    info = info_of(store, args.tarea, cfg, home=home)
    th = term.current()
    if not args.si:                              # deleting the copy is irreversible: always prompt
        out = [
            th.header(msg_text("cli_discard_title", cfg), args.tarea),
            "",
            *th.wrap_item(th.icon("warn"), "", msg_text("cli_discard_preview", cfg, work=info["work"]), name_width=0, detail_color="warn"),
        ]
        print("\n".join(out))
        return 3
    workcopy.discard(info, home=home)
    store.set_meta(args.tarea, "agent.discarded", discarded=True)
    permisos.record(store, args.tarea, "descartar", "cli")
    out = [
        th.header(msg_text("cli_discard_title", cfg), args.tarea),
        "",
        *th.summary_lines(msg_text("cli_discard_done", cfg, task=args.tarea), color="cyan"),
    ]
    print("\n".join(out))
    return 0


def _cmd_aprobar_plan(args) -> int:
    from .messages import text as msg_text
    store, cfg, home = _cli_env(args)
    new = approve_plan(store, cfg, home, args.tarea, confirmo_gasto=args.confirmo_gasto)
    th = term.current()
    print("\n".join([
        th.header(msg_text("cli_approve_plan_title", cfg), args.tarea),
        "",
        *th.summary_lines(msg_text("cli_plan_approved_run", cfg, task=new), color="cyan"),
    ]))
    return 0


def render_permisos(proyecto: str, cfgp: dict, cfg=None, *, theme: term.Theme | None = None) -> str:
    from .messages import text as msg_text
    th = term.current() if theme is None else theme
    mode_keys = {"preguntar": "cli_perm_mode_ask", "lectura": "cli_perm_mode_read",
                 "edicion": "cli_perm_mode_edit", "plan": "cli_perm_mode_plan"}
    mode_label = msg_text(mode_keys[cfgp["modo"]], cfg) if cfgp["modo"] in mode_keys else cfgp["modo"]
    tools = ",".join(cfgp["herramientas"]) if cfgp["herramientas"] else msg_text("cli_perm_all_tools", cfg)
    threshold = str(cfgp["umbral_tokens"]) if cfgp["umbral_tokens"] is not None else msg_text("no_threshold", cfg)
    lines = [
        th.header(msg_text("cli_perm_title", cfg), proyecto),
        "",
        *th.kv(msg_text("cli_perm_label_mode", cfg), mode_label, label_width=13, value_color="cyan"),
        *th.kv(msg_text("cli_perm_label_tools", cfg), tools, label_width=13, value_color="cream"),
        *th.kv(msg_text("cli_perm_label_threshold", cfg), threshold, label_width=13, value_color="cream"),
        "",
        th.section(msg_text("cli_perm_section_flags", cfg)),
    ]
    for prov in AGENTS:
        flags_str = " ".join(permisos.flags(prov, cfgp["modo"], cfgp["herramientas"] if prov == "claude" else None))
        lines.extend(th.wrap_item(th.icon("paid"), "", f"{prov}: {flags_str}", name_width=0, detail_color="muted"))
    return "\n".join(lines)


def _cmd_permisos(args) -> int:
    _, cfg, home = _cli_env(args)
    cambios = {}
    if args.modo:
        cambios["modo"] = args.modo
    if args.herramientas:
        cambios["herramientas"] = None if args.herramientas in ("all", "todas") else args.herramientas.split(",")
    if args.umbral:
        cambios["umbral_tokens"] = None if args.umbral in ("none", "sin") else int(args.umbral)
    cfgp = permisos.set_(home, args.proyecto, **cambios) if cambios else permisos.get(home, args.proyecto)
    print(render_permisos(args.proyecto, cfgp, cfg, theme=term.current()))
    return 0


def _cmd_aprobaciones(args) -> int:
    from .messages import text as msg_text
    store, cfg, _ = _cli_env(args)
    th = term.current()
    body = permisos.render(permisos.listar(store, args.dias), cfg, theme=th)
    print("\n".join([th.header(msg_text("cli_approvals_title", cfg), msg_text("cli_zero_tokens", cfg)), "", body]))
    return 0


def register(sub) -> None:
    """Register agent subcommands on the main CLI parser."""
    import argparse
    from .cli import choice_map
    from .messages import catalog, installation_language

    labels = catalog(installation_language())
    mode_type = choice_map(
        {"ask": "preguntar", "read": "lectura", "edit": "edicion", "plan": "plan",
         "preguntar": "preguntar", "lectura": "lectura", "edicion": "edicion"},
        "ask, read, edit, plan",
    )

    p_ag = sub.add_parser("agent", help=labels["cli_help_agent"])
    p_ag.add_argument("carpeta", metavar="FOLDER")
    p_ag.add_argument("tarea", metavar="TASK")
    p_ag.add_argument("-p", "--provider", default="claude")
    p_ag.add_argument("-m", "--model", default=None)
    p_ag.add_argument("--effort", choices=["none", "low", "medium", "high", "xhigh", "max"])
    p_ag.add_argument("--data", default="personal")
    p_ag.add_argument("--timeout", type=float, default=1800)
    p_ag.add_argument("--project", dest="proyecto", default="general")
    p_ag.add_argument("--proyecto", dest="proyecto", help=argparse.SUPPRESS)
    p_ag.add_argument("--session", help=labels["cli_help_agent_session"])
    p_ag.add_argument("--mode", dest="modo", type=mode_type, metavar="{ask,read,edit,plan}", help=labels["cli_help_agent_mode"])
    p_ag.add_argument("--modo", dest="modo", type=mode_type, help=argparse.SUPPRESS)
    p_ag.add_argument("--confirm-spend", dest="confirmo_gasto", action="store_true", help=labels["cli_help_agent_confirm_spend"])
    p_ag.add_argument("--confirmo-gasto", dest="confirmo_gasto", action="store_true", help=argparse.SUPPRESS)
    p_ag.add_argument("--allow-path", action="append", default=[], metavar="GLOB", help=labels["cli_help_allow_path"])
    p_ag.add_argument("--deny-path", action="append", default=[], metavar="GLOB", help=labels["cli_help_deny_path"])
    p_ag.add_argument("--continue-copy", dest="continue_copy", default=None, metavar="TASK", help=labels["cli_help_continue_copy"])
    p_ag.set_defaults(fn=_cmd_agente)

    p_ch = sub.add_parser("changes", help=labels["cli_help_changes"])
    p_ch.add_argument("tarea", metavar="TASK")
    p_ch.add_argument("--json", action="store_true")
    p_ch.set_defaults(fn=_cmd_cambios)

    p_ap = sub.add_parser("apply", help=labels["cli_help_apply"])
    p_ap.add_argument("tarea", metavar="TASK")
    p_ap.add_argument("--file", dest="archivo", action="append", default=[])
    p_ap.add_argument("--archivo", dest="archivo", action="append", help=argparse.SUPPRESS)
    p_ap.add_argument("--hunk", dest="bloque", action="append", default=[])
    p_ap.add_argument("--bloque", dest="bloque", action="append", help=argparse.SUPPRESS)
    p_ap.add_argument("--yes", dest="si", action="store_true")
    p_ap.add_argument("--si", dest="si", action="store_true", help=argparse.SUPPRESS)
    p_ap.add_argument("--allow-path", action="append", default=[], metavar="GLOB", help=labels["cli_help_allow_path"])
    p_ap.add_argument("--deny-path", action="append", default=[], metavar="GLOB", help=labels["cli_help_deny_path"])
    p_ap.set_defaults(fn=_cmd_aplicar)

    p_un = sub.add_parser("undo", help=labels["cli_help_undo"])
    p_un.add_argument("tarea", nargs="?", metavar="TASK")
    p_un.add_argument("--yes", dest="si", action="store_true")
    p_un.add_argument("--si", dest="si", action="store_true", help=argparse.SUPPRESS)
    p_un.add_argument("--json", action="store_true")
    p_un.set_defaults(fn=_cmd_deshacer)

    p_ds = sub.add_parser("discard", help=labels["cli_help_discard"])
    p_ds.add_argument("tarea", metavar="TASK")
    p_ds.add_argument("--yes", dest="si", action="store_true")
    p_ds.add_argument("--si", dest="si", action="store_true", help=argparse.SUPPRESS)
    p_ds.set_defaults(fn=_cmd_descartar)

    x = sub.add_parser("approve-plan", help=labels["cli_help_approve_plan"])
    x.add_argument("tarea", metavar="TASK")
    x.add_argument("--confirm-spend", dest="confirmo_gasto", action="store_true")
    x.add_argument("--confirmo-gasto", dest="confirmo_gasto", action="store_true", help=argparse.SUPPRESS)
    x.set_defaults(fn=_cmd_aprobar_plan)

    x = sub.add_parser("permissions", help=labels["cli_help_permissions"])
    x.add_argument("proyecto", nargs="?", default="general", metavar="PROJECT")
    x.add_argument("--mode", dest="modo", type=mode_type, metavar="{ask,read,edit,plan}")
    x.add_argument("--modo", dest="modo", type=mode_type, help=argparse.SUPPRESS)
    x.add_argument("--tools", dest="herramientas", help=labels["cli_help_permissions_tools"])
    x.add_argument("--herramientas", dest="herramientas", help=argparse.SUPPRESS)
    x.add_argument("--threshold", dest="umbral", help=labels["cli_help_permissions_threshold"])
    x.add_argument("--umbral", dest="umbral", help=argparse.SUPPRESS)
    x.set_defaults(fn=_cmd_permisos)

    x = sub.add_parser("approvals", help=labels["cli_help_approvals"])
    x.add_argument("--days", dest="dias", type=float, default=7)
    x.add_argument("--dias", dest="dias", type=float, help=argparse.SUPPRESS)
    x.set_defaults(fn=_cmd_aprobaciones)
