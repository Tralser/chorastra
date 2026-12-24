"""Chorastra requests a plan from the user's chain orchestrator and executes it itself.

The orchestrator responds in text mode, without tools, and never launches Chorastra. If it fails due to quota,
timeout, or provider error, the role passes to the next one in the chain **that the user set**, with the same prompt
(same layered package, same hash). No provider outside the chain enters this path. If no commercial provider
remains, the last local link (e.g. ollama) keeps planning, and the deterministic core (routing, memory, quotas)
does not depend on any model.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

from . import adapters as ad
from . import access, messages, orchestration, term
from .policy import PolicyError, admit

def is_code_step(paso: dict) -> bool:
    """Return True when a plan step's server-resolved type is `edit`."""
    return orchestration.resolve_step_type(paso) == "edit"


def _resolve_folder(folder: str | Path | None) -> Path | None:
    if not folder:
        return None
    path = Path(folder).expanduser().resolve()
    if not path.is_dir():
        raise PolicyError(messages.text("err_folder", path=folder))
    return path


def estado_de(store, cfg, reg: dict, nombres: list[str], data: str) -> tuple[dict, dict]:
    """(state for orquesta.disponibles, adapters) for each name in the chain. 0 tokens."""
    from .router import reserve_state
    from .cli import resolve_adapters
    estado, adapters = {}, {}
    for n in nombres:
        try:
            (x,) = resolve_adapters([n], reg)
        except PolicyError:
            continue                                   # no state: disponibles() skips it with reason
        adapters[n] = x
        e = {"instalado": x.simulated or x.available(), "habilitado": True, "admite_datos": True,
             "reserva": False, "limitado_hasta": None}
        if not x.simulated:
            rule = cfg.get("providers", {}).get(n) or {}
            e["habilitado"] = rule.get("enabled") is True and (not x.commercial or cfg.get("allow_commercial") is True)
            try:
                admit(cfg, x, data)
            except PolicyError:
                e["admite_datos"] = False
            if x.commercial:
                e["acceso"] = access.blocked(store, x) if e["habilitado"] and e["admite_datos"] else None
                rem, _ = reserve_state(store, cfg, x)
                e["reserva"] = rem is not None and rem <= cfg.get("quota_reserve_pct", 5)
        estado[n] = e
    return estado, adapters


def _con_acceso(store, cfg, reg: dict, ejecutores: list[str], say) -> list[str]:
    """The executors the plan may use: those of the project minus the ones without a session or a plan today."""
    out, fuera = [], []
    for n in ejecutores:
        motivo = access.blocked(store, reg[n]) if n in reg and cfg.get("allow_commercial") is True else None
        if motivo:
            fuera.append(f"{n}: {messages.text(f'access_{motivo}', cfg)}")
            say(messages.text("cli_orq_executor_skipped", cfg, provider=n, reason=messages.text(f"access_{motivo}", cfg)))
        else:
            out.append(n)
    if ejecutores and not out:
        raise PolicyError(messages.text("cli_orq_no_executors", cfg, details="; ".join(fuera)))
    return out


def pedir_plan(store, cfg, home, objetivo: str, project: str, session: str | None, data: str,
               cadena: list[str], ejecutores: list[str], presupuesto: str | None = None,
               timeout_s: float | None = None, use_reserve: bool = False, say=print,
               progress: bool = True, folder: str | Path | None = None) -> tuple[str, dict]:
    """Creates the `plan` task, walks the chain with handoff, and returns (task_id, parsed plan)."""
    from .cli import pick_model
    from .sessions import memoria_proyecto, paquete_sesion
    reg = ad.registry(cfg)
    if cfg.get("allow_commercial") is True:
        access.check(reg[n].account_key for n in [*cadena, *ejecutores]
                     if n in reg and reg[n].commercial and reg[n].available())
    estado, adapters = estado_de(store, cfg, reg, cadena, data)
    usables, saltados = orchestration.disponibles(cadena, estado, time.time(), cfg=cfg)
    for n, motivo in saltados:
        say(messages.text("cli_orq_skipped", cfg, provider=n, reason=motivo))
    if not usables:
        raise PolicyError(messages.text("cli_orq_none_available", cfg,
                                        details="; ".join(f"{n}: {m}" for n, m in saltados)))
    ejecutores = _con_acceso(store, cfg, reg, ejecutores, say)
    hist = None
    if session:
        pk = paquete_sesion(store, cfg, home, project, session, objetivo, presupuesto)
        if pk.get("compaction_data"):
            from .chat_compaction import check_destination
            for name in usables:
                check_destination(cfg, adapters[name], pk["compaction_data"])
        texto = pk["text"]
        hist = {"tasks": pk["literal_ids"] + pk["recuperados_ids"], "chars": pk["chars"], "capas": pk["capas"],
                "presupuesto": pk["presupuesto"], "resumen": pk["resumen"], "completo_chars": pk["completo_chars"]}
    else:
        texto = memoria_proyecto(home, project, store, objetivo)
        texto = f"## Project memory\n{texto}" if texto else ""
    prompt = orchestration.prompt_plan(texto, objetivo, ejecutores)
    import hashlib
    sha = hashlib.sha256(prompt.encode("utf-8")).hexdigest()[:16]
    primero = adapters[usables[0]]
    model, _ = pick_model(cfg, primero, "plan", None, None)
    resolved_folder = _resolve_folder(folder)
    tid, (aid,) = store.create_task(
        "plan", objetivo, [{"provider": primero.name, "model": model, "simulated": primero.simulated,
                            "prompt_sha": sha, "prompt_chars": len(prompt)}],
        meta={"data": data, "prompt": prompt, "project": project, "session": session, "session_history": hist,
              **({"folder": str(resolved_folder)} if resolved_folder else {}),
              "orquestacion": {"cadena": cadena, "ejecutores": ejecutores, "saltados": saltados, "relevos": []}})
    return tid, walk_chain(store, cfg, home, tid, aid, [adapters[n] for n in usables], timeout_s, use_reserve, say, progress)


def walk_chain(store, cfg, home, tid: str, aid: str, chain: list, timeout_s: float | None, use_reserve: bool, say,
               progress: bool = True) -> dict:
    """Ask each orchestrator of `chain` for the plan of a recorded task until one answers, starting with attempt `aid`."""
    from .cli import _run_with_progress, pick_model, pre_send_checks
    from .runner import run_attempt
    meta = json.loads(store.task(tid)[0]["meta"])
    prompt, roles = meta["prompt"], meta["orquestacion"]
    relevos, ejecutores = roles["relevos"], roles["ejecutores"]
    first = next(a for a in store.task(tid)[1] if a["id"] == aid)
    model, sha, i = first["model"], first["prompt_sha"], 0
    while True:
        x = chain[i]
        try:
            if x.commercial and not x.simulated:
                pre_send_checks(store, cfg, x, use_reserve)
            _run_with_progress(
                lambda: run_attempt(store, tid, aid, x, prompt, model, home / "runs" / aid, timeout_s or cfg["timeout_s"]),
                [x.name],
                home / "runs",
                [aid],
                cfg,
                enabled=progress,
                status_key="cli_progress_planning",
                non_streaming=not ad.supports_streaming(x),
            )
        except PolicyError as e:     # e.g. unconfirmed account or spend cap: treated as unavailable
            store.attempt_finish(aid, "failed", error_class="policy", error=str(e))
            say(messages.text("cli_orq_not_sent", cfg, provider=x.name, error=e))
        _, atts = store.task(tid)
        att = next(r for r in atts if r["id"] == aid)
        if att["status"] == "succeeded":
            break
        if att["error_class"] == "policy_refusal":
            store.set_meta(tid, "orquesta.sin_relevo", orquestacion=roles)
            notice = messages.text("cli_orq_policy_refusal", cfg, provider=x.name, task=tid)
            say(notice)
            raise PolicyError(notice)
        siguiente = i + 1
        relevable = orchestration.relevable(att["status"], att["error_class"]) or att["error_class"] == "policy"
        if not relevable or siguiente >= len(chain):
            store.set_meta(tid, "orquesta.sin_relevo", orquestacion=roles)
            raise PolicyError(messages.text("cli_orq_no_fallback", cfg, provider=x.name, status=att["status"],
                                            error_class=att["error_class"], task=tid))
        nuevo = chain[siguiente]
        model, _ = pick_model(cfg, nuevo, "plan", None, None)
        _, aid = store.supersede(aid, nuevo.name, model, nuevo.simulated)
        relevos.append({"de": x.name, "a": nuevo.name, "motivo": f"{att['status']}/{att['error_class']}",
                        "prompt_sha": sha})
        store.set_meta(tid, "orquesta.relevo", orquestacion=roles)
        say(messages.text("cli_orq_handoff", cfg, from_provider=x.name, status=att["status"],
                          to_provider=nuevo.name, sha=sha))
        i = siguiente
    plan = orchestration.parse_plan(att["output"] or "", ejecutores)
    from .task_metadata import canonical_plan
    store.set_meta(tid, "orquesta.plan", plan=canonical_plan(plan), orquestador=att["provider"])
    return plan


def _step_spend_error(
    store,
    cfg: dict | None,
    home: Path | None,
    project: str,
    paso: dict,
    prev_handoff: str | None = None,
    attached_files: list[Path | str] | None = None,
) -> str | None:
    """Return a PolicyError message if running `paso` exceeds the project's spend threshold."""
    if home is None:
        return None
    from . import usage, permissions
    cfgp = permissions.get(home, project)
    umbral = cfgp.get("umbral_tokens")
    if umbral is None:
        return None
    name = str(paso.get("ejecutor") or "")
    if name.startswith("fake"):
        return None
    adapter = ad.registry(cfg or {}).get(name)
    if adapter is None or not adapter.commercial:
        return None
    prompt_chars = len(str(paso.get("tarea") or "")) + len(prev_handoff or "")
    for fp in attached_files or ():
        try:
            prompt_chars += Path(fp).stat().st_size
        except OSError:
            continue
    est = usage.estimate(store, adapter, prompt_chars)
    try:
        permissions.check_spend(est, umbral, False)
    except PolicyError as exc:
        return str(exc)
    return None


def plan_spend_warnings(
    store,
    cfg: dict | None,
    home: Path | None,
    tid: str,
    pasos_elegidos: list[int] | None = None,
    folder: str | Path | None = None,
) -> list[str]:
    """Return spend-threshold warnings for selected steps of plan `tid`."""
    if home is None:
        return []
    t, _ = store.task(tid)
    if not t or t["kind"] != "plan":
        return []
    meta = json.loads(t["meta"] or "{}")
    validos = [p for p in (meta.get("plan") or {}).get("pasos", []) if p.get("valido")]
    pasos = [p for p in validos if not pasos_elegidos or p["n"] in pasos_elegidos]
    project = meta.get("project") or "general"
    warnings: list[str] = []
    for p in pasos:
        err = _step_spend_error(store, cfg, Path(home), project, p)
        if err:
            warnings.append(messages.text("cli_orq_spend_warn", cfg, n=p["n"], reason=err))
    return warnings


def ejecutar_argv(paso: dict, project: str, session: str | None, data: str = "personal",
                  *, prev_handoff: str | None = None, isolate: bool = False,
                  folder: str | Path | None = None, continue_copy: str | None = None,
                  attached_files: list[Path | str] | None = None,
                  confirm_spend: bool = False) -> list[str]:
    task_text = paso["tarea"]
    if folder and is_code_step(paso):
        argv = [
            sys.executable, "-B", "-m", "chorastra", "agent",
            "-p", paso["ejecutor"], "--data", data, "--project", project,
            "--mode", "edit",
        ]
        if confirm_spend:
            argv.append("--confirm-spend")
        if session:
            argv += ["--session", session]
        if continue_copy:
            argv += ["--continue-copy", continue_copy]
        if prev_handoff:
            argv.append(f"--handoff={prev_handoff}")
        return argv + ["--", str(folder), task_text]
    argv = [sys.executable, "-B", "-m", "chorastra", "ask", "-p", paso["ejecutor"], "--data", data,
            "--project", project]
    if session:
        argv += ["--session", session]
    if isolate:
        argv += ["--no-history"]
    if prev_handoff:
        argv.append(f"--handoff={prev_handoff}")
    for fp in attached_files or ():
        argv += ["-f", str(fp)]
    return argv + ["--", task_text]


def _latest_step_result(store, before_ids: set[str], executor: str) -> tuple[str | None, str, str]:
    rows = store.query("SELECT id, status FROM tasks ORDER BY created_at DESC LIMIT 20")
    for row in rows:
        tid = row["id"]
        if tid in before_ids:
            continue
        atts = store.query(
            "SELECT provider, status, output FROM attempts WHERE task_id = ? ORDER BY started_at DESC LIMIT 1",
            (tid,),
        )
        if atts and atts[0].get("provider") == executor:
            return tid, str(atts[0].get("status") or row["status"]), str(atts[0].get("output") or "")
    return None, "completed", ""


def plan_invalid_steps(store, tid: str, pasos_elegidos: list[int] | None = None) -> list[dict]:
    """Return invalid steps in plan `tid` that would be omitted when executing."""
    t, _ = store.task(tid)
    if not t or t["kind"] != "plan":
        return []
    meta = json.loads(t["meta"] or "{}")
    pasos = (meta.get("plan") or {}).get("pasos") or []
    return [
        p for p in pasos
        if isinstance(p, dict) and not p.get("valido") and (not pasos_elegidos or p.get("n") in pasos_elegidos)
    ]


def ejecutar(store, tid: str, pasos_elegidos: list[int] | None, si: bool, say=print,
             run=subprocess.run, home=None, folder: str | Path | None = None,
             confirm_spend: bool = False, skip_invalid: bool = False) -> int:
    """Chorastra launches plan steps: code steps via `agent` in one shared copy when a folder is linked, else `ask`."""
    from .policy import load_config
    t, _ = store.task(tid)
    if not t or t["kind"] != "plan":
        raise PolicyError(messages.text("cli_orq_err_not_plan", home=home, task=tid))
    cfg = load_config(Path(home)) if home is not None and (Path(home) / "config.json").exists() else None
    meta = json.loads(t["meta"])
    plan = orchestration.normalize_plan_types(meta.get("plan") or {}) or {}
    all_pasos = plan.get("pasos", [])
    validos = [p for p in all_pasos if p["valido"]]
    invalidos = [p for p in all_pasos if not p["valido"] and (not pasos_elegidos or p["n"] in pasos_elegidos)]
    pasos = [p for p in validos if not pasos_elegidos or p["n"] in pasos_elegidos]
    if not pasos:
        raise PolicyError(messages.text("cli_orq_err_no_steps", home=home))
    resolved_folder = _resolve_folder(folder or meta.get("folder") or meta.get("repo"))
    for p in pasos:
        say(messages.text("cli_orq_step_line", home=home, n=p["n"], executor=p["ejecutor"], task=p["tarea"]))
    for inv in invalidos:
        say(messages.text(
            "cli_orq_invalid_step_warn", cfg or home,
            n=inv["n"], reason=inv.get("motivo") or "?", task=inv.get("tarea") or "",
        ))
    if not resolved_folder and any(is_code_step(p) for p in pasos):
        say(messages.text("cli_orq_no_folder_warn", home=home))
    if not si:
        if home is not None and not confirm_spend:
            for warn in plan_spend_warnings(store, cfg, Path(home), tid, pasos_elegidos, resolved_folder):
                say(warn)
        say(messages.text("cli_orq_dry_note", home=home))
        return 3
    if invalidos and not skip_invalid:
        details = ", ".join(f"#{inv['n']} ({inv.get('motivo') or '?'})" for inv in invalidos)
        raise PolicyError(messages.text("cli_orq_invalid_steps_confirm", cfg or home, steps=details))
    if resolved_folder and not meta.get("folder"):
        store.set_meta(tid, "plan.folder", folder=str(resolved_folder))
    from .permissions import record
    record(store, tid, "plan", "cli", pasos=[p["n"] for p in pasos])
    total = len(pasos)
    shared_copy_tid: str | None = meta.get("agent_copy_task") or None
    last_agent_tid: str | None = shared_copy_tid
    prev_step = os.environ.get("CHORASTRA_PROGRESS_STEP")
    step_results_by_step: dict[int, dict] = {
        int(r["step"]): dict(r)
        for r in (meta.get("step_results") or [])
        if isinstance(r, dict) and isinstance(r.get("step"), int)
    }
    prev_handoff: str | None = None
    if pasos[0]["n"] > 1:
        prior = sorted(
            (p for p in validos if p["n"] < pasos[0]["n"] and p["n"] in step_results_by_step),
            key=lambda p: p["n"],
        )
        if prior:
            last_p = prior[-1]
            last_rec = step_results_by_step[last_p["n"]]
            last_tid = last_rec.get("task_id")
            if last_tid and last_rec.get("status") == "succeeded":
                _, last_atts = store.task(last_tid)
                done_att = next((a for a in reversed(last_atts) if a.get("status") == "succeeded"), None)
                if done_att:
                    prev_handoff = orchestration.compact_step_handoff(
                        last_p, "succeeded", str(done_att.get("output") or ""), last_tid
                    )
    try:
        for idx, p in enumerate(pasos, 1):
            os.environ["CHORASTRA_PROGRESS_STEP"] = f"{idx}/{total}"
            before_ids = {r["id"] for r in store.query("SELECT id FROM tasks ORDER BY created_at DESC LIMIT 20")}
            isolate = idx > 1 or prev_handoff is not None
            uses_agent = bool(resolved_folder and is_code_step(p))
            attached_files: list[Path] = []
            extra_context_note: str | None = None
            if not uses_agent and resolved_folder:
                read_root = resolved_folder
                if shared_copy_tid:
                    try:
                        from . import agent as agent_mod
                        copy_info = agent_mod.info_of(store, shared_copy_tid, home=home)
                        candidate = Path(copy_info.get("cwd") or "")
                        if candidate.is_dir():
                            read_root = candidate
                    except Exception:
                        read_root = resolved_folder
                from . import local_agent
                listed = local_agent.list_safe_files(read_root)
                named = local_agent._find_named_files(p["tarea"], listed)
                if named:
                    attached_files = [read_root / rel for rel in named]
                elif listed and len(listed) <= local_agent._SMALL_REPO_MAX_FILES:
                    used_chars = 0
                    for rel in listed:
                        fp = read_root / rel
                        if not local_agent._is_safe_regular_file(fp):
                            continue
                        try:
                            raw = fp.read_bytes()
                            size = len(raw.decode("utf-8"))
                        except (OSError, UnicodeDecodeError):      # it could not be attached
                            continue
                        if b"\x00" in raw[:4096]:
                            continue
                        if size > local_agent._MAX_FULL_FILE_CHARS:
                            continue
                        if used_chars + size > local_agent._MAX_CONTEXT_CHARS and attached_files:
                            break
                        attached_files.append(fp)
                        used_chars += size
                    if not attached_files:
                        extra_context_note = "Project files:\n" + "\n".join(listed)
                elif listed:
                    extra_context_note = "Project files:\n" + "\n".join(listed)
            handoff_parts = [x for x in (prev_handoff if isolate else None, extra_context_note) if x]
            step_handoff = "\n\n".join(handoff_parts) if handoff_parts else None
            project_name = meta.get("project") or "general"
            spend_err = _step_spend_error(
                store, cfg, Path(home) if home is not None else None, project_name, p,
                step_handoff, attached_files or None,
            )
            step_confirm_spend = False
            if spend_err:
                if not confirm_spend:
                    raise PolicyError(messages.text("cli_orq_spend_stopped", cfg or home, n=p["n"], reason=spend_err))
                record(store, tid, "gasto", "cli", step=p["n"])
                step_confirm_spend = True
            r = run(
                ejecutar_argv(
                    p,
                    project_name,
                    meta.get("session"),
                    meta.get("data", "personal"),
                    prev_handoff=step_handoff,
                    isolate=isolate,
                    folder=str(resolved_folder) if uses_agent else None,
                    continue_copy=shared_copy_tid if uses_agent else None,
                    attached_files=attached_files or None,
                    confirm_spend=step_confirm_spend,
                ),
                stdin=subprocess.DEVNULL,
            )
            step_tid, step_status, step_output = _latest_step_result(store, before_ids, p["ejecutor"])
            if uses_agent and step_tid:
                last_agent_tid = step_tid
                if not shared_copy_tid:
                    shared_copy_tid = step_tid
                    store.set_meta(tid, "plan.agent_copy", agent_copy_task=shared_copy_tid)
            if r.returncode != 0:
                step_results_by_step[p["n"]] = {
                    "step": p["n"],
                    "executor": p["ejecutor"],
                    "task_id": step_tid,
                    "status": step_status if step_tid else "failed",
                    "summary_chars": 0,
                }
                say(messages.text("cli_orq_step_failed", home=home, n=p["n"], rc=r.returncode))
                return r.returncode
            prev_handoff = orchestration.compact_step_handoff(p, step_status, step_output, step_tid)
            step_results_by_step[p["n"]] = {
                "step": p["n"],
                "executor": p["ejecutor"],
                "task_id": step_tid,
                "status": step_status,
                "summary_chars": len(prev_handoff),
            }
            if idx < total:
                say(messages.text("cli_orq_step_handoff", home=home, n=p["n"], chars=len(prev_handoff)))
    finally:
        if prev_step is None:
            os.environ.pop("CHORASTRA_PROGRESS_STEP", None)
        else:
            os.environ["CHORASTRA_PROGRESS_STEP"] = prev_step
        if step_results_by_step:
            ordered = [step_results_by_step[k] for k in sorted(step_results_by_step)]
            store.set_meta(tid, "plan.step_results", step_results=ordered)
    if last_agent_tid:
        say(messages.text("cli_orq_shared_diff_hint", home=home, task=last_agent_tid))
    if all(
        p["n"] in step_results_by_step and step_results_by_step[p["n"]].get("status") in ("succeeded", "completed")
        for p in validos
    ):
        store.set_meta(tid, "plan.ejecutado", ejecutado=True)
        if home is not None and not any(is_code_step(p) for p in validos):
            from .brief_cli import al_terminar
            al_terminar(store, home, tid)
    return 0


# --- CLI -----------------------------------------------------------------------------------------------------------
def _lista(s: str | None) -> list[str] | None:
    return [x.strip() for x in s.split(",") if x.strip()] if s else None


def render_orquestador(proyecto: str, roles: dict, cfg=None, *, theme: term.Theme | None = None) -> str:
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    arrow = f" {th.sym('arrow')} "
    lines = [
        th.header(t("cli_orq_title"), proyecto),
        "",
        *th.kv(t("cli_orq_label_chain"), arrow.join(roles["cadena"]), label_width=12, value_color="cyan"),
        *th.kv(t("cli_orq_label_executors"), ", ".join(roles["ejecutores"]), label_width=12, value_color="cream"),
    ]
    return "\n".join(lines)


def render_plan(tid: str, quien: str, plan: dict, cfg=None, *, theme: term.Theme | None = None,
                hint: bool = True) -> str:
    from .models import display_name
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    lines = [
        th.header(f"{t('cli_plan_title')} {th.sym('dot')} {tid}", display_name(quien)),
        "",
        th.section(t("cli_plan_steps_section")),
    ]
    if not plan["pasos"]:
        lines.extend(th.wrap(t("cli_orq_plan_empty").strip(), indent=2, color="warn"))
    for p in plan["pasos"]:
        step_kind = orchestration.resolve_step_type(p)
        icon = th.icon("local") if p["valido"] else th.icon("error")
        assigned = f" ({t('plan_executor_assigned')})" if p.get("ejecutor_asignado") else ""
        tag = f"{p['n']}. [{p['ejecutor']}{assigned} {th.sym('dot')} {step_kind}]"
        body = p["tarea"] if p["valido"] else f"{p['tarea']}  {th.sym('error')} {p['motivo']}"
        lines.extend(th.wrap_item(icon, tag, body, name_width=24, name_color="cyan" if p["valido"] else "error",
                                  detail_color="cream" if p["valido"] else "error"))
    if plan.get("riesgos"):
        lines.append("")
        lines.extend(th.wrap_item(th.icon("warn"), t("cli_plan_risks_label"), plan["riesgos"],
                                  name_width=10, name_color="warn", detail_color="cream"))
    if hint:
        lines.extend(["", *th.summary_lines(t("cli_orq_plan_run_hint", task=tid), color="cream")])
    return "\n".join(lines)


def cmd_orquestador(a) -> int:
    from .cli import ctx
    home, _, cfg = ctx()
    if a.cadena or a.ejecutores:
        validos = set(ad.registry(cfg))
        orchestration.set_(home, a.proyecto, cadena=_lista(a.cadena), ejecutores=_lista(a.ejecutores),
                      nombres_validos=validos)
    r = orchestration.get(home, a.proyecto)
    print(render_orquestador(a.proyecto, r, cfg, theme=term.current()))
    return 0


def cmd_plan(a) -> int:
    from .cli import ctx
    from .guard import check_nesting
    from .sessions import valid
    home, store, cfg = ctx()
    check_nesting(store)                       # a Chorastra attempt cannot request plans
    if a.args[0] in ("run", "ejecutar"):
        if len(a.args) != 2:
            raise PolicyError(messages.text("cli_orq_err_exec_usage", cfg))
        th = term.current()
        print(th.header(messages.text("cli_plan_exec_title", cfg), a.args[1]))
        print()
        return ejecutar(store, a.args[1], a.paso, a.si,
                        say=lambda m: print("\n".join(th.wrap(m, indent=2, color="cream"))), home=home,
                        folder=getattr(a, "folder", None),
                        confirm_spend=bool(getattr(a, "confirmo_gasto", False)),
                        skip_invalid=bool(getattr(a, "skip_invalid", False)))
    a.objetivo = " ".join(a.args).strip()
    if not a.objetivo or not valid(a.project) or (a.session and not valid(a.session)):
        raise PolicyError(messages.text("cli_orq_err_plan_usage", cfg))
    roles = orchestration.get(home, a.project)
    cadena = _lista(a.cadena) or roles["cadena"]           # --cadena: only for this call (and tests)
    tid, plan = pedir_plan(store, cfg, home, a.objetivo, a.project, a.session, a.data, cadena, roles["ejecutores"]
                           if not a.ejecutores else _lista(a.ejecutores), a.presupuesto, a.timeout, a.use_reserve,
                           say=lambda m: print(m, file=sys.stderr), folder=getattr(a, "folder", None))
    return show_plan(store, cfg, tid, plan, hint=not getattr(a, "quiet", False))


def show_plan(store, cfg, tid: str, plan: dict, hint: bool = True) -> int:
    """Print a plan that was just requested. The exit code tells whether it has steps."""
    _, atts = store.task(tid)
    quien = next(x["provider"] for x in atts if x["status"] == "succeeded")
    print(render_plan(tid, quien, plan, cfg, theme=term.current(), hint=hint))
    return 0 if plan["pasos"] else 3


def register(sub, labels: dict[str, str] | None = None) -> None:
    import argparse
    from .cli import choice_map
    if labels is None:
        labels = messages.catalog(messages.installation_language())
    budget_type = choice_map(
        {"economic": "economico", "normal": "normal", "deep": "profundo",
         "economico": "economico", "profundo": "profundo"},
        "economic, normal, deep",
    )
    x = sub.add_parser("orchestrator", help=labels["cli_help_orchestrator"])
    x.add_argument("proyecto", nargs="?", default="general", metavar="PROJECT", help=labels["cli_help_project_name"])
    x.add_argument("--chain", dest="cadena", metavar="CHAIN", help=labels["cli_help_orchestrator_chain"])
    x.add_argument("--cadena", dest="cadena", help=argparse.SUPPRESS)
    x.add_argument("--executors", dest="ejecutores", metavar="PROVIDERS", help=labels["cli_help_orchestrator_executors"])
    x.add_argument("--ejecutores", dest="ejecutores", help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_orquestador)

    x = sub.add_parser("plan", help=labels["cli_help_plan"])
    x.add_argument("args", nargs="+", metavar="OBJECTIVE | run TASK",
                   help=labels["cli_help_plan_args"])
    x.add_argument("--project", default="general", metavar="PROJECT", help=labels["cli_help_ask_project"])
    x.add_argument("--session", metavar="SESSION", help=labels["cli_help_ask_session"])
    x.add_argument("--data", default="personal", metavar="LEVEL", help=labels["cli_help_ask_data"])
    x.add_argument("--budget", dest="presupuesto", type=budget_type, metavar="{economic,normal,deep}",
                   help=labels["cli_help_ask_history_budget"])
    x.add_argument("--presupuesto", dest="presupuesto", type=budget_type, help=argparse.SUPPRESS)
    x.add_argument("--chain", dest="cadena", metavar="CHAIN", help=labels["cli_help_plan_chain"])
    x.add_argument("--cadena", dest="cadena", help=argparse.SUPPRESS)
    x.add_argument("--executors", dest="ejecutores", metavar="PROVIDERS", help=labels["cli_help_plan_executors"])
    x.add_argument("--ejecutores", dest="ejecutores", help=argparse.SUPPRESS)
    x.add_argument("--timeout", type=float, metavar="SECONDS", help=labels["cli_help_ask_timeout"])
    x.add_argument("--use-reserve", action="store_true", help=labels["cli_help_ask_reserve"])
    x.add_argument("--step", dest="paso", type=int, action="append", metavar="STEP", help=labels["cli_help_plan_step"])
    x.add_argument("--paso", dest="paso", type=int, action="append", help=argparse.SUPPRESS)
    x.add_argument("--yes", dest="si", action="store_true", help=labels["cli_help_plan_yes"])
    x.add_argument("--si", dest="si", action="store_true", help=argparse.SUPPRESS)
    x.add_argument("--confirm-spend", dest="confirmo_gasto", action="store_true",
                   help=labels["cli_help_agent_confirm_spend"])
    x.add_argument("--skip-invalid", dest="skip_invalid", action="store_true",
                   help=labels["cli_help_plan_skip_invalid"])
    x.add_argument("--folder", dest="folder", metavar="FOLDER", help=labels["cli_help_plan_folder"])
    x.add_argument("--repo", dest="folder", help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_plan)
