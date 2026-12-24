"""CLI presentation and subcommand registration for agent mode."""
from __future__ import annotations

import json
import sys
from pathlib import Path

from . import messages, permissions, term, workcopy
from .policy import PolicyError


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
            raise PolicyError(messages.text("err_hunk_format", value=spec))
        ruta, id_str = spec.rsplit(":", 1)
        try:
            hunk_id = int(id_str)
        except ValueError as e:
            raise PolicyError(messages.text("err_hunk_id", value=spec)) from e
        if ruta not in selection:
            selection[ruta] = [hunk_id]
        elif selection[ruta] is not None:
            selection[ruta].append(hunk_id)
    return selection


def _cmd_agente(args) -> int:
    from . import agent
    from .messages import text as msg_text
    store, cfg, home = _cli_env(args)
    if args.session:
        from .sessions import valid
        if not (valid(args.session) and valid(args.proyecto)):
            raise PolicyError(msg_text("cli_err_invalid_project_or_session", cfg))
    tid = agent.run_agent(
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
        handoff=getattr(args, "handoff", None),
        full_agent=getattr(args, "full_agent", False),
    )
    th = term.current()
    from .cli_tasks import _attempt_error_hint, _format_usage_line, status_label
    rows = store.query(
        "SELECT status, usage, error, error_class, output FROM attempts WHERE task_id = ? ORDER BY rowid DESC LIMIT 1",
        (tid,),
    )
    status = rows[0]["status"] if rows else ""
    out = [th.header(msg_text("cli_agent_title", cfg), tid), ""]
    if rows:
        row = rows[0]
        out.extend(th.wrap_item(th.status_icon(status), args.provider,
                                msg_text("cli_agent_status", cfg, status=status_label(status, cfg)),
                                name_width=10, detail_color=th.status_tone(status)))
        u = json.loads(row["usage"]) if row["usage"] else {}
        if u:
            usage_str = _format_usage_line(u, cfg, th)
            if usage_str:
                out.extend(th.wrap(usage_str, indent=4, color="muted"))
        if row["error"]:
            err_th = term.current(sys.stderr)
            hint = _attempt_error_hint(tid, args.provider, row["error_class"], row["error"], cfg)
            detail = hint or msg_text("cli_agent_error", cfg, error=row["error"])
            for line in err_th.wrap(detail, indent=2, color="error"):
                print(line, file=sys.stderr)
    info = agent.info_of(store, tid, cfg)
    if info.get("dirty"):
        err_th = term.current(sys.stderr)
        for line in err_th.wrap(msg_text("cli_agent_dirty_warn", cfg, files=", ".join(info["dirty"])), indent=2, color="warn"):
            print(line, file=sys.stderr)
    task_row, _ = store.task(tid)
    task_meta = json.loads((task_row or {}).get("meta") or "{}")
    effective_mode = args.modo or task_meta.get("modo") or task_meta.get("mode") or "preguntar"
    verify = (task_meta.get("pruebas") or {}).get("copia")
    verify_lines = agent._render_verify_lines(verify, cfg, th, show_output=True)
    if verify_lines:
        out.append("")
        out.extend(verify_lines)
    files = workcopy.changes(info)
    scope = agent._effective_scope(home, args.proyecto, task_meta=task_meta)
    violations = workcopy.check_scope([f["path"] for f in files], scope["allow"], scope["deny"])
    if violations:
        out.append("")
        out.extend(agent._render_scope_warnings(violations, cfg, th))
    if not permissions.writes(effective_mode) and not files and rows and rows[0].get("output"):
        from .memory import strip_memory_lines
        cleaned = strip_memory_lines(rows[0]["output"])
        if cleaned:
            out.append("")
            out.append(th.markdown(cleaned, indent=2))
    else:
        out.append("")
        out.append(workcopy.render(files, cfg, theme=th))
        if files and not getattr(args, "continue_copy", None) and not getattr(args, "quiet", False):
            out.extend(["", *th.summary_lines(msg_text("cli_agent_next_apply", cfg, task=tid), color="cream")])
    print("\n".join(out))
    return 0 if (rows and rows[0]["status"] == "succeeded") else 1


def _cmd_cambios(args) -> int:
    from . import agent
    from .messages import text as msg_text
    store, cfg, home = _cli_env(args)
    info = agent.info_of(store, args.tarea, cfg)
    files = workcopy.changes(info)
    if args.json:
        print(json.dumps(files, ensure_ascii=False, indent=2))
    else:
        task_row, _ = store.task(args.tarea)
        task_meta = json.loads((task_row or {}).get("meta") or "{}")
        project = task_meta.get("project") or task_meta.get("proyecto") or "general"
        scope = agent._effective_scope(home, project, task_meta=task_meta)
        violations = workcopy.check_scope([f["path"] for f in files], scope["allow"], scope["deny"])
        th = term.current()
        parts = [th.header(msg_text("cli_changes_title", cfg), args.tarea), ""]
        if violations:
            parts.extend(agent._render_scope_warnings(violations, cfg, th))
            parts.append("")
        parts.append(workcopy.render(files, cfg, theme=th))
        print("\n".join(parts))
    return 0


def _cmd_aplicar(args) -> int:
    from . import agent
    from .messages import text as msg_text
    store, cfg, home = _cli_env(args)
    info = agent.info_of(store, args.tarea, cfg, home=home)
    files = workcopy.changes(info)
    selection = _parse_selection(files, args.archivo, args.bloque)
    task_row, _ = store.task(args.tarea)
    task_meta = json.loads((task_row or {}).get("meta") or "{}")
    project = task_meta.get("project") or task_meta.get("proyecto") or "general"
    scope = agent._effective_scope(home, project, task_meta=task_meta, cli_allow=args.allow_path, cli_deny=args.deny_path)
    violations = workcopy.check_scope(list(selection), scope["allow"], scope["deny"])
    blocked = {v["path"]: v for v in violations}
    th = term.current()
    if not args.si:
        verify = (task_meta.get("pruebas") or {}).get("copia")
        out = [th.header(msg_text("cli_apply_title", cfg), args.tarea), ""]
        out.extend(agent._render_verify_lines(verify, cfg, th, show_none=True))
        if violations:
            out.append("")
            out.extend(agent._render_scope_warnings(violations, cfg, th))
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
            if any(p not in blocked for p in selection):
                out.extend(["", *th.summary_lines(msg_text("cli_apply_confirm_hint", cfg, task=args.tarea), color="cream")])
        print("\n".join(out))
        return 3
    allowed_selection = {p: s for p, s in selection.items() if p not in blocked}
    cp_dir = workcopy.new_checkpoint_dir(home, args.tarea)[1] if allowed_selection else None
    res = workcopy.apply(info, allowed_selection, checkpoint_dir=cp_dir) if allowed_selection else {
        "applied": [], "conflicts": [], "plus": 0, "minus": 0,
    }
    for v in violations:
        res["conflicts"].append({"path": v["path"], "reason": agent._scope_violation_text(v, cfg)})
    if violations:
        res["partial"] = True
    if res["applied"]:
        store.set_meta(args.tarea, "agent.applied", applied=res, undone=None)
        permissions.record(store, args.tarea, "aplicar", "cli", archivos=res["applied"])
        from .brief_cli import al_terminar
        al_terminar(store, home, args.tarea)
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
        "write_failed": "conflict_write",
        "already_reverted": "undo_reason_already",
    }
    return msg_text(key_map[reason], cfg) if reason in key_map else reason


def _cmd_deshacer(args) -> int:
    from . import agent
    from .messages import text as msg_text
    store, cfg, home = _cli_env(args)
    tid, info, cp_rel = agent._undo_target(store, home, args.tarea, cfg)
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
            else:
                out.extend(["", *th.summary_lines(msg_text("cli_undo_confirm_hint", cfg, task=tid), color="cream")])
        print("\n".join(out))
        return 3
    res = workcopy.undo_apply(info, home, cp_rel)
    store.set_meta(tid, "agent.undone", undone=res)
    permissions.record(store, tid, "deshacer", "cli", archivos=res["reverted"])
    if res.get("undone") or res.get("reverted"):
        from .brief_cli import quitar_hecho_tarea
        quitar_hecho_tarea(store, home, tid)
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
    from . import agent
    from .messages import text as msg_text
    store, cfg, home = _cli_env(args)
    info = agent.info_of(store, args.tarea, cfg, home=home)
    th = term.current()
    if not args.si:                              # deleting the copy is irreversible: always prompt
        out = [
            th.header(msg_text("cli_discard_title", cfg), args.tarea),
            "",
            *th.wrap_item(th.icon("warn"), "", msg_text("cli_discard_preview", cfg, work=info["work"]), name_width=0, detail_color="warn"),
            "",
            *th.summary_lines(msg_text("cli_discard_confirm_hint", cfg, task=args.tarea), color="cream"),
        ]
        print("\n".join(out))
        return 3
    workcopy.discard(info, home=home)
    store.set_meta(args.tarea, "agent.discarded", discarded=True)
    permissions.record(store, args.tarea, "descartar", "cli")
    out = [
        th.header(msg_text("cli_discard_title", cfg), args.tarea),
        "",
        *th.summary_lines(msg_text("cli_discard_done", cfg, task=args.tarea), color="cyan"),
    ]
    print("\n".join(out))
    return 0


def _cmd_aprobar_plan(args) -> int:
    from . import agent
    from .messages import text as msg_text
    store, cfg, home = _cli_env(args)
    new = agent.approve_plan(store, cfg, home, args.tarea, confirmo_gasto=args.confirmo_gasto)
    th = term.current()
    print("\n".join([
        th.header(msg_text("cli_approve_plan_title", cfg), args.tarea),
        "",
        *th.summary_lines(msg_text("cli_plan_approved_run", cfg, task=new), color="cyan"),
    ]))
    return 0


def render_permisos(proyecto: str, cfgp: dict, cfg=None, *, theme: term.Theme | None = None) -> str:
    from . import agent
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
    for prov in agent.AGENTS:
        flags_str = " ".join(permissions.flags(prov, cfgp["modo"], cfgp["herramientas"] if prov == "claude" else None))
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
    cfgp = permissions.set_(home, args.proyecto, **cambios) if cambios else permissions.get(home, args.proyecto)
    print(render_permisos(args.proyecto, cfgp, cfg, theme=term.current()))
    return 0


def _cmd_aprobaciones(args) -> int:
    from .messages import text as msg_text
    store, cfg, _ = _cli_env(args)
    th = term.current()
    body = permissions.render(permissions.listar(store, args.dias), cfg, theme=th)
    print("\n".join([th.header(msg_text("cli_approvals_title", cfg), msg_text("cli_zero_tokens", cfg)), "", body]))
    return 0


def register(sub, labels: dict[str, str] | None = None) -> None:
    """Register agent subcommands on the main CLI parser."""
    import argparse
    from .cli import choice_map
    from .messages import catalog, installation_language

    if labels is None:
        labels = catalog(installation_language())
    mode_type = choice_map(
        {"ask": "preguntar", "read": "lectura", "edit": "edicion", "plan": "plan",
         "preguntar": "preguntar", "lectura": "lectura", "edicion": "edicion"},
        "ask, read, edit, plan",
    )

    p_ag = sub.add_parser("agent", help=labels["cli_help_agent"])
    p_ag.add_argument("carpeta", metavar="FOLDER", help=labels["cli_help_agent_folder"])
    p_ag.add_argument("tarea", metavar="TASK", help=labels["cli_help_agent_task"])
    p_ag.add_argument("-p", "--provider", default="claude", metavar="PROVIDER", help=labels["cli_help_agent_provider"])
    p_ag.add_argument("-m", "--model", default=None, metavar="MODEL", help=labels["cli_help_ask_model"])
    p_ag.add_argument("--effort", choices=["none", "low", "medium", "high", "xhigh", "max"], help=labels["cli_help_ask_effort"])
    p_ag.add_argument("--data", default="personal", metavar="LEVEL", help=labels["cli_help_ask_data"])
    p_ag.add_argument("--timeout", type=float, default=1800, metavar="SECONDS", help=labels["cli_help_ask_timeout"])
    p_ag.add_argument("--project", dest="proyecto", default="general", metavar="PROJECT", help=labels["cli_help_ask_project"])
    p_ag.add_argument("--proyecto", dest="proyecto", help=argparse.SUPPRESS)
    p_ag.add_argument("--session", metavar="SESSION", help=labels["cli_help_agent_session"])
    p_ag.add_argument("--mode", dest="modo", type=mode_type, metavar="{ask,read,edit,plan}", help=labels["cli_help_agent_mode"])
    p_ag.add_argument("--modo", dest="modo", type=mode_type, help=argparse.SUPPRESS)
    p_ag.add_argument("--confirm-spend", dest="confirmo_gasto", action="store_true", help=labels["cli_help_agent_confirm_spend"])
    p_ag.add_argument("--confirmo-gasto", dest="confirmo_gasto", action="store_true", help=argparse.SUPPRESS)
    p_ag.add_argument("--allow-path", action="append", default=[], metavar="GLOB", help=labels["cli_help_allow_path"])
    p_ag.add_argument("--deny-path", action="append", default=[], metavar="GLOB", help=labels["cli_help_deny_path"])
    p_ag.add_argument("--continue-copy", dest="continue_copy", default=None, metavar="TASK", help=labels["cli_help_continue_copy"])
    p_ag.add_argument("--full-agent", action="store_true", help=labels["cli_help_agent_full"])
    p_ag.add_argument("--handoff", dest="handoff", default=None, help=argparse.SUPPRESS)
    p_ag.set_defaults(fn=_cmd_agente)

    p_ch = sub.add_parser("changes", help=labels["cli_help_changes"])
    p_ch.add_argument("tarea", metavar="TASK", help=labels["cli_help_common_task"])
    p_ch.add_argument("--json", action="store_true", help=labels["cli_help_common_json"])
    p_ch.set_defaults(fn=_cmd_cambios)

    p_ap = sub.add_parser("apply", help=labels["cli_help_apply"])
    p_ap.add_argument("tarea", metavar="TASK", help=labels["cli_help_common_task"])
    p_ap.add_argument("--file", dest="archivo", action="append", default=[], metavar="PATH", help=labels["cli_help_apply_file"])
    p_ap.add_argument("--archivo", dest="archivo", action="append", help=argparse.SUPPRESS)
    p_ap.add_argument("--hunk", dest="bloque", action="append", default=[], metavar="PATH:ID", help=labels["cli_help_apply_hunk"])
    p_ap.add_argument("--bloque", dest="bloque", action="append", help=argparse.SUPPRESS)
    p_ap.add_argument("--yes", dest="si", action="store_true", help=labels["cli_help_apply_yes"])
    p_ap.add_argument("--si", dest="si", action="store_true", help=argparse.SUPPRESS)
    p_ap.add_argument("--allow-path", action="append", default=[], metavar="GLOB", help=labels["cli_help_allow_path"])
    p_ap.add_argument("--deny-path", action="append", default=[], metavar="GLOB", help=labels["cli_help_deny_path"])
    p_ap.set_defaults(fn=_cmd_aplicar)

    p_un = sub.add_parser("undo", help=labels["cli_help_undo"])
    p_un.add_argument("tarea", nargs="?", metavar="TASK", help=labels["cli_help_undo_task"])
    p_un.add_argument("--yes", dest="si", action="store_true", help=labels["cli_help_undo_yes"])
    p_un.add_argument("--si", dest="si", action="store_true", help=argparse.SUPPRESS)
    p_un.add_argument("--json", action="store_true", help=labels["cli_help_common_json"])
    p_un.set_defaults(fn=_cmd_deshacer)

    p_ds = sub.add_parser("discard", help=labels["cli_help_discard"])
    p_ds.add_argument("tarea", metavar="TASK", help=labels["cli_help_common_task"])
    p_ds.add_argument("--yes", dest="si", action="store_true", help=labels["cli_help_discard_yes"])
    p_ds.add_argument("--si", dest="si", action="store_true", help=argparse.SUPPRESS)
    p_ds.set_defaults(fn=_cmd_descartar)

    x = sub.add_parser("approve-plan", help=labels["cli_help_approve_plan"])
    x.add_argument("tarea", metavar="TASK", help=labels["cli_help_common_task"])
    x.add_argument("--confirm-spend", dest="confirmo_gasto", action="store_true", help=labels["cli_help_agent_confirm_spend"])
    x.add_argument("--confirmo-gasto", dest="confirmo_gasto", action="store_true", help=argparse.SUPPRESS)
    x.set_defaults(fn=_cmd_aprobar_plan)

    x = sub.add_parser("permissions", help=labels["cli_help_permissions"])
    x.add_argument("proyecto", nargs="?", default="general", metavar="PROJECT", help=labels["cli_help_project_name"])
    x.add_argument("--mode", dest="modo", type=mode_type, metavar="{ask,read,edit,plan}", help=labels["cli_help_agent_mode"])
    x.add_argument("--modo", dest="modo", type=mode_type, help=argparse.SUPPRESS)
    x.add_argument("--tools", dest="herramientas", metavar="TOOLS", help=labels["cli_help_permissions_tools"])
    x.add_argument("--herramientas", dest="herramientas", help=argparse.SUPPRESS)
    x.add_argument("--threshold", dest="umbral", metavar="TOKENS", help=labels["cli_help_permissions_threshold"])
    x.add_argument("--umbral", dest="umbral", help=argparse.SUPPRESS)
    x.set_defaults(fn=_cmd_permisos)

    x = sub.add_parser("approvals", help=labels["cli_help_approvals"])
    x.add_argument("--days", dest="dias", type=float, default=7, metavar="DAYS", help=labels["cli_help_common_days"])
    x.add_argument("--dias", dest="dias", type=float, help=argparse.SUPPRESS)
    x.set_defaults(fn=_cmd_aprobaciones)
