"""Project and chat commands. All local, 0 tokens."""
from __future__ import annotations

import sys
from pathlib import Path

from . import messages, projects as pj, term
from .policy import PolicyError


def cmd_proyecto(a) -> int:
    from .cli import ctx
    home, store, cfg = ctx()
    th = term.current()
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    if getattr(a, "export_bundle", None):
        from . import bundle
        if a.si:
            preview, dest, nbytes = bundle.export_bundle_file(home, store, a.proyecto, a.export_bundle, cfg=cfg)
            print(bundle.render_preview(preview, None, cfg=cfg, theme=th))
            print("")
            print("\n".join(th.summary_lines(t("cli_bundle_written", path=dest, bytes=nbytes), color="cyan")))
        else:
            preview = bundle.preview_export(home, store, a.proyecto, cfg=cfg)
            print(bundle.render_preview(preview, a.export_bundle, cfg=cfg, theme=th))
        return 0
    if getattr(a, "import_bundle", None):
        from . import bundle
        res = bundle.import_bundle(home, store, a.import_bundle, target_project=a.proyecto, cfg=cfg)
        out = [
            th.header(t("cli_bundle_imported_title"), res["project"]),
            "",
            *th.summary_lines(
                t("cli_bundle_imported_summary", project=res["project"], knowledge=res["knowledge_added"],
                  notes=res["notes_added"], turns=res["turns_added"], sessions=res["sessions_imported"]),
                color="cyan",
            ),
        ]
        out.extend(th.summary_lines(t("template_bundle_imported", added=res["templates_added"],
                                      skipped=res["templates_skipped"]), color="cyan"))
        print("\n".join(out))
        return 0
    out = [th.header(t("cli_project_title"), a.proyecto), ""]
    if a.instrucciones is not None:
        texto = sys.stdin.read() if a.instrucciones == "-" else Path(a.instrucciones).read_text(encoding="utf-8")
        pj.guardar_instrucciones(home, a.proyecto, texto)
    for ruta in a.agregar or []:
        r = pj.agregar_conocimiento(home, a.proyecto, Path(ruta))
        out.extend(th.wrap_item(th.icon("local"), "", t("cli_proj_knowledge_added", name=r["nombre"], bytes=r["bytes"]), name_width=0, detail_color="cyan"))
    for nombre in a.quitar or []:
        ok = pj.quitar_conocimiento(home, a.proyecto, nombre)
        status = t("cli_proj_removed") if ok else t("cli_proj_not_found")
        out.extend(th.wrap_item(th.icon("local") if ok else th.icon("warn"), nombre, status, name_width=14, detail_color="cyan" if ok else "warn"))
    ins = pj.leer_instrucciones(home, a.proyecto)
    out.extend(th.kv(t("cli_project_label_instructions"), f"{len(ins)}", label_width=14, value_color="cream"))
    out.extend(th.kv(t("cli_project_label_folder"), str(pj.carpeta(home, a.proyecto)), label_width=14, value_color="muted"))
    out.extend(["", th.section(t("cli_project_knowledge_section"))])
    items = pj.listar_conocimiento(home, a.proyecto)
    if not items:
        out.append(th.item(th.icon("off"), t("cli_project_no_knowledge"), name_width=1, name_color="muted"))
    for k in items:
        meta = f"{k['bytes']} B {th.sym('dot')} sha256:{k['sha256_16']}"
        out.extend(th.wrap_item(th.icon("local"), k["nombre"], meta, name_width=24, detail_color="muted"))
    print("\n".join(out))
    return 0


def cmd_chat(a) -> int:
    from .cli import ctx
    _, store, cfg = ctx()
    th = term.current()
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    out = [th.header(t("cli_chat_title"), f"{a.proyecto}/{a.sesion}"), ""]
    if a.titulo:
        pj.renombrar(store, a.proyecto, a.sesion, a.titulo)
    if a.fijar is not None:
        pj.fijar(store, a.proyecto, a.sesion, a.fijar)
    if a.exportar:
        destino = Path(a.exportar)
        if destino.exists():
            raise PolicyError(t("cli_chat_err_exists", path=destino))
        destino.write_text(pj.exportar(store, a.proyecto, a.sesion), encoding="utf-8", newline="\n")
        out.extend(th.wrap_item(th.icon("local"), "", t("cli_chat_exported", path=destino), name_width=0, detail_color="cyan"))
    if a.rama:          # edit/retry (without --incluir) or branch (with --incluir) from a turn
        from .branches import bifurcar
        r = bifurcar(store, a.proyecto, a.sesion, a.rama, a.incluir)
        out.extend(th.summary_lines(t("cli_chat_branched", project=a.proyecto, session=r["session"],
                                      title=r["title"], count=r["heredados"], source=a.sesion), color="cyan"))
        print("\n".join(out))
        return 0
    m = pj.meta_sesiones(store).get((a.proyecto, a.sesion), {})
    pinned = t("cli_chat_pinned_suffix") if m.get("pinned") else ""
    out.extend(th.summary_lines(t("cli_chat_summary", project=a.proyecto, session=a.sesion,
                                  title=m.get("title") or a.sesion, pinned=pinned), color="cream"))
    print("\n".join(out))
    return 0


def cmd_buscar(a) -> int:
    from .cli import ctx
    _, store, cfg = ctx()
    th = term.current()
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    hits = pj.buscar(store, a.texto, a.project, a.n)
    count_key = "cli_search_count_one" if len(hits) == 1 else "cli_search_count_other"
    out = [th.header(t("cli_search_title"), t(count_key, count=len(hits))), ""]
    if not hits:
        out.append(th.item(th.icon("off"), t("cli_search_empty"), name_width=1, name_color="muted"))
        print("\n".join(out))
        return 0
    for h in hits:
        where = f"{h['project']}/{h['session']}"
        meta = f"[{h['campo']}]" + (f" {h['task_id']}" if h["task_id"] else "")
        out.extend(th.wrap_item(th.icon("local"), where, meta, name_width=20, name_color="brass", detail_color="muted"))
        out.extend(th.wrap(h["fragmento"], indent=4, color="cream"))
    out.append("")
    out.extend(th.summary_lines(t(count_key, count=len(hits)), color="cream"))
    print("\n".join(out))
    return 0


def register(sub, labels: dict[str, str] | None = None) -> None:
    import argparse
    if labels is None:
        labels = messages.catalog(messages.installation_language())
    x = sub.add_parser("project", help=labels["cli_help_project"])
    x.add_argument("proyecto", metavar="PROJECT", help=labels["cli_help_project_name"])
    x.add_argument("--instructions", dest="instrucciones", metavar="FILE", help=labels["cli_help_project_instructions"])
    x.add_argument("--instrucciones", dest="instrucciones", help=argparse.SUPPRESS)
    x.add_argument("--add", dest="agregar", action="append", metavar="PATH", help=labels["cli_help_project_add"])
    x.add_argument("--agregar", dest="agregar", action="append", help=argparse.SUPPRESS)
    x.add_argument("--remove", dest="quitar", action="append", metavar="NAME", help=labels["cli_help_project_remove"])
    x.add_argument("--quitar", dest="quitar", action="append", help=argparse.SUPPRESS)
    x.add_argument("--export-bundle", dest="export_bundle", metavar="FILE.zip", help=labels["cli_help_project_export_bundle"])
    x.add_argument("--exportar-paquete", dest="export_bundle", help=argparse.SUPPRESS)
    x.add_argument("--import-bundle", dest="import_bundle", metavar="FILE.zip", help=labels["cli_help_project_import_bundle"])
    x.add_argument("--importar-paquete", dest="import_bundle", help=argparse.SUPPRESS)
    x.add_argument("--yes", dest="si", action="store_true", help=labels["cli_help_project_yes"])
    x.add_argument("--si", dest="si", action="store_true", help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_proyecto)

    x = sub.add_parser("chat", help=labels["cli_help_chat"])
    x.add_argument("proyecto", metavar="PROJECT", help=labels["cli_help_project_name"])
    x.add_argument("sesion", metavar="SESSION", help=labels["cli_help_chat_session"])
    x.add_argument("--title", dest="titulo", metavar="TITLE", help=labels["cli_help_chat_title"])
    x.add_argument("--titulo", dest="titulo", help=argparse.SUPPRESS)
    g = x.add_mutually_exclusive_group()
    g.add_argument("--pin", dest="fijar", action="store_true", default=None, help=labels["cli_help_chat_pin"])
    g.add_argument("--unpin", dest="fijar", action="store_false", help=labels["cli_help_chat_unpin"])
    g.add_argument("--fijar", dest="fijar", action="store_true", help=argparse.SUPPRESS)
    g.add_argument("--desfijar", dest="fijar", action="store_false", help=argparse.SUPPRESS)
    x.add_argument("--export", dest="exportar", metavar="FILE.md", help=labels["cli_help_chat_export"])
    x.add_argument("--exportar", dest="exportar", help=argparse.SUPPRESS)
    x.add_argument("--branch", dest="rama", metavar="TASK", help=labels["cli_help_chat_branch"])
    x.add_argument("--rama", dest="rama", help=argparse.SUPPRESS)
    x.add_argument("--include", dest="incluir", action="store_true", help=labels["cli_help_chat_include"])
    x.add_argument("--incluir", dest="incluir", action="store_true", help=argparse.SUPPRESS)
    x.set_defaults(fn=cmd_chat)

    x = sub.add_parser("search", help=labels["cli_help_search"])
    x.add_argument("texto", metavar="TEXT", help=labels["cli_help_search_query"])
    x.add_argument("--project", metavar="PROJECT", help=labels["cli_help_ask_project"])
    x.add_argument("-n", type=int, default=30, metavar="COUNT", help=labels["cli_help_search_limit"])
    x.set_defaults(fn=cmd_buscar)
