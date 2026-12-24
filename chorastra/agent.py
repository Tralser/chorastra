"""Agent mode: the official client works with file tools only inside a working copy while its
events stream live. Applying changes to the real folder is always an explicit command (`aplicar --si` or the UI).
Nesting guards still apply: the agent runs with CHORASTRA_DEPTH inside the attempt's Job, so it cannot
spawn `chorastra`."""
from __future__ import annotations

import json
import sys
import threading
from dataclasses import replace
from pathlib import Path, PureWindowsPath

from . import messages, permissions, term, workcopy
from .adapters import Antigravity, Claude, Codex, Spec, clean_env, native_exe, validate_agy_argv
from .guard import check_nesting, check_self_call, running_inside
from .policy import PolicyError, admit, prompt_sha
from .runner import run_attempt
from .task_metadata import canonical_agent_mode, legacy_agent_mode

_TASK_NOTE = ("You are working in a temporary copy. Edit files only within this folder. "
              "Do not run terminal commands. Chorastra runs the tests afterwards, and the client "
              "rejects terminal commands and ends the turn. Do not commit.")


# Agents of the same duel share the repository and may share what the tests use: these steps go one at a time.
_GIT_LOCK, _TEST_LOCK = threading.Lock(), threading.Lock()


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
            *permissions.flags("claude", modo, herramientas),       # project mode decides permissions and tools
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
            *permissions.flags("agy", modo),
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
        mode_flags = (["--ask-for-approval", "never"], permissions.flags("codex", modo, herramientas))
        spec = super().spec(prompt, model, effort=effort, permissions=mode_flags)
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
    from . import project_tests
    try:
        out = project_tests.task_tests(store, home_p, tid, "copia")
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
    cfgp = permissions.get(home, proyecto)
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


def _mark_no_changes(store, tid: str, aid: str, reason: str) -> None:
    """Turn an answer that did not do the task into a failure with its reason."""
    with store.tx() as c:
        c.execute("UPDATE attempts SET status='failed', error_class='no_changes', error=? WHERE id=?", (reason, aid))
        store.event(c, "attempt.failed", tid, aid, error_class="no_changes")
        store._roll_up(c, tid)


def _direct_failed_before(store, task: str, tid: str) -> bool:
    """The previous run of this same task was a direct edit that could not be completed: now the full agent does it."""
    last = store.query("SELECT t.meta, a.error_class FROM tasks t JOIN attempts a ON a.task_id=t.id "
                       "WHERE t.kind='agent' AND t.objective=? AND t.id!=? ORDER BY t.created_at DESC, t.rowid DESC LIMIT 1",
                       (task, tid))
    return bool(last) and last[0]["error_class"] in ("no_changes", "provider_error", "parse_error") \
        and "direct_edit" in json.loads(last[0]["meta"] or "{}")


def run_agent(store, cfg: dict, home: Path, folder: Path, task: str, provider: str, model: str | None = None,
              effort: str | None = None, data: str = "personal", timeout_s: float = 1800, adapter=None,
              proyecto: str = "general", modo: str | None = None, confirmo_gasto: bool = False,
              via: str = "cli", session: str | None = None, progress: bool = True,
              auto_verify: bool = True, allow_paths=None, deny_paths=None,
              continue_from: str | None = None, handoff: str | None = None, full_agent: bool = False,
              duel: str | None = None) -> str:
    """Create (or continue) the working copy and run the agent with the project's permissions; return the task ID.

    When the files the task needs fit in one message, the work is direct: a single call, far cheaper than the
    client's own tool loop. `full_agent` skips that and lets the client work through the folder."""
    check_nesting(store)
    given_adapter = adapter is not None
    adapter, is_local_agent = _resolve_agent_adapter(cfg, provider, adapter)
    admit(cfg, adapter, data)
    if isinstance(adapter, CodexAgent) and not adapter.simulated:
        check_self_call(adapter, False, running_inside())
    home_p = Path(home)
    cfgp = permissions.get(home_p, proyecto)
    modo = modo or cfgp["modo"]
    if modo not in permissions.MODES:
        raise PolicyError(messages.text("err_mode", mode=modo))
    if isinstance(adapter, CodexAgent):
        permissions.flags("codex", modo, cfgp["herramientas"])
    note = _TASK_NOTE if permissions.writes(modo) else (
        "Do not edit files. Return a concrete plan listing files and proposed changes.")
    from .sessions import memoria_proyecto       # agent also knows where the project stands
    ctx = memoria_proyecto(home, proyecto, store, task)
    handoff_clean = (handoff or "").strip()
    task_for_prompt = f"Previous step summary:\n{handoff_clean}\n\nTask:\n{task}" if handoff_clean else task
    prompt = f"## Project memory\n{ctx}\n\n## Task\n{task_for_prompt}\n\n{note}" if ctx else f"{task_for_prompt}\n\n{note}"
    from .usage import estimate
    est = estimate(store, adapter, len(prompt))
    permissions.check_spend(est, cfgp["umbral_tokens"], confirmo_gasto)
    reused_info = None
    if continue_from:
        src_task, _ = store.task(continue_from)
        if not src_task or src_task.get("kind") != "agent":
            raise PolicyError(messages.text("err_not_agent_task", task=continue_from))
        src_meta = json.loads(src_task.get("meta") or "{}")
        if src_meta.get("discarded"):
            raise PolicyError(messages.text("err_copy_gone_discarded", task=continue_from))
        if src_meta.get("applied"):
            raise PolicyError(messages.text("err_copy_gone_applied", task=continue_from))
        src_info = info_of(store, continue_from, cfg, home=home_p)
        if Path(src_info["folder"]).resolve() != Path(folder).resolve():
            raise PolicyError(messages.text("err_copy_other_folder"))
        if not Path(src_info["work"]).exists():
            raise PolicyError(messages.text("err_copy_gone", task=continue_from))
        reused_info = {**src_info, "continued_from": continue_from}
    scope = _effective_scope(home_p, proyecto, cli_allow=allow_paths, cli_deny=deny_paths)
    tid, [aid] = store.create_task("agent", task, [{
        "provider": adapter.name, "model": model, "simulated": adapter.simulated,
        "prompt_sha": prompt_sha(task), "prompt_chars": len(task)}],
        meta={"data": data, "project": proyecto, "mode": canonical_agent_mode(modo),
              "proyecto": proyecto, "modo": modo,
              **({"local_agent": True} if is_local_agent else {}),
              **({"continued_from": continue_from} if continue_from else {}),
              **({"handoff": handoff_clean} if handoff_clean else {}),
              **({"scope": scope} if scope["allow"] or scope["deny"] else {}),
              **({"duel": duel} if duel else {}),
              **({"session": session} if session else {})})
    over = est.get("commercial") and cfgp["umbral_tokens"] is not None and (
        est.get("total") is None or est["total"] > cfgp["umbral_tokens"])
    if over:
        permissions.record(store, tid, "gasto", via, total=est.get("total"), umbral=cfgp["umbral_tokens"])
    if reused_info is not None:
        info = reused_info
    else:
        try:
            with _GIT_LOCK:
                info = workcopy.prepare(Path(folder), home_p, tid)
        except Exception as e:
            store.attempt_finish(aid, "failed", error_class="admission", error=str(e))
            raise
    store.set_meta(tid, "agent.workcopy", workcopy=info)
    run_dir = home_p / "runs" / aid
    stream_state = {"offset": 0, "last": None}

    full_files: list[str] | None = None
    direct = None
    if not (is_local_agent or given_adapter or full_agent) \
            and cfgp["herramientas"] is None and cfg.get("agent_direct", True) is not False \
            and not _direct_failed_before(store, task, tid):
        from . import local_agent
        from .adapters import registry
        text_client = registry(cfg).get(provider)
        direct = text_client and local_agent.build_direct_prompt(
            Path(info["cwd"]), task_for_prompt, writes=permissions.writes(modo), memory_ctx=ctx,
            max_chars=text_client.max_chars)
        if direct:
            try:
                text_client.spec(direct[0], model, effort=effort)
            except ValueError:           # quotes take more room on a command line: the agent reads the files instead
                direct = None
        if direct:
            adapter, (prompt, full_files) = text_client, direct
            store.set_meta(tid, "agent.direct", direct_edit=True)
    if is_local_agent:
        from . import local_agent
        prompt, full_files = local_agent.build_local_prompt_info(
            Path(info["cwd"]), task_for_prompt, writes=permissions.writes(modo), memory_ctx=ctx,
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
    attempt_opts = None if is_local_agent else {"effort": effort} if direct else {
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
    if (is_local_agent or direct) and permissions.writes(modo):
        rows = store.query("SELECT status, output FROM attempts WHERE id = ?", (aid,))
        if rows and rows[0]["status"] == "succeeded":
            from . import local_agent
            blocks = local_agent.parse_edit_blocks(rows[0].get("output") or "")
            applied_local = (
                local_agent.apply_edit_blocks(
                    Path(info["cwd"]), blocks, allow=scope["allow"], deny=scope["deny"], full_files=full_files,
                )
                if blocks
                else {"written": [], "deleted": [], "blocked": []}
            )
            store.set_meta(tid, "agent.local_edits", local_agent_edits=applied_local)
            changed = applied_local["written"] or applied_local["deleted"]
            if not changed or (direct and applied_local["blocked"]):
                details = "; ".join(f"{b['path']}: {b['reason']}" for b in applied_local["blocked"][:5])
                if direct:
                    reason = messages.text("direct_edit_failed", cfg, provider=provider,
                                           details=details or _clip(rows[0].get("output") or ""))
                elif applied_local["blocked"]:
                    reason = messages.text("local_agent_all_blocked", cfg, details=details)
                elif applied_local.get("unchanged"):
                    reason = messages.text("local_agent_identical_files", cfg, files=", ".join(applied_local["unchanged"][:5]))
                else:
                    reason = messages.text("local_agent_no_blocks", cfg)
                _mark_no_changes(store, tid, aid, reason)
    elif direct:
        rows = store.query("SELECT status, output FROM attempts WHERE id = ?", (aid,))
        answer = ((rows[0]["output"] if rows else "") or "").strip()
        if rows and rows[0]["status"] == "succeeded" and answer.startswith("NEED:"):
            _mark_no_changes(store, tid, aid, messages.text("direct_edit_failed", cfg, provider=provider,
                                                            details=_clip(answer)))
    if auto_verify and permissions.writes(modo) and cfgp.get("pruebas"):
        rows = store.query("SELECT status FROM attempts WHERE id = ?", (aid,))
        if rows and rows[0]["status"] == "succeeded":
            with _TEST_LOCK:
                _auto_verify(store, home_p, tid, cfgp)
    from .brief_cli import al_terminar
    al_terminar(store, home_p, tid)
    return tid


def approve_plan(store, cfg: dict, home: Path, tid: str, via: str = "cli", adapter=None, **kw) -> str:
    """'Ask' mode: approving a non-writing task's plan relaunches it in edit mode with that plan."""
    task, attempts = store.task(tid)
    meta = json.loads((task or {}).get("meta") or "{}")
    if not task or task.get("kind") != "agent" or permissions.writes(legacy_agent_mode(meta)):
        raise PolicyError(messages.text("err_agent_plan_not_pending", task=tid))
    att = attempts[-1] if attempts else None
    if not att or att["status"] != "succeeded" or not att.get("output"):
        raise PolicyError(messages.text("err_agent_plan_failed", task=tid))
    info = info_of(store, tid, cfg)
    folder = Path(info["folder"]) / info["rel"] if info.get("rel") else Path(info["folder"])
    new = run_agent(store, cfg, home, folder, f"{task['objective']}\n\nApproved plan:\n{att['output']}",
                    att["provider"], data=meta.get("data", "personal"), adapter=adapter,
                    proyecto=meta.get("project") or meta.get("proyecto", "general"), modo="edicion", via=via,
                    session=meta.get("session"), **kw)
    permissions.record(store, tid, "plan", via, nueva=new)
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


from .agent_cli import (  # noqa: E402, F401
    _cli_env,
    _cmd_agente,
    _cmd_aprobaciones,
    _cmd_aprobar_plan,
    _cmd_aplicar,
    _cmd_cambios,
    _cmd_descartar,
    _cmd_deshacer,
    _cmd_permisos,
    _parse_selection,
    _undo_reason_label,
    register,
    render_permisos,
)
