"""V5a (note 89): project and chat commands. All local, 0 tokens."""
from __future__ import annotations

import sys
from pathlib import Path

from . import messages, proyectos as pj
from .policy import PolicyError


def cmd_proyecto(a) -> int:
    from .cli import ctx
    home, _, cfg = ctx()
    if a.instrucciones is not None:
        texto = sys.stdin.read() if a.instrucciones == "-" else Path(a.instrucciones).read_text(encoding="utf-8")
        pj.guardar_instrucciones(home, a.proyecto, texto)
    for ruta in a.agregar or []:
        r = pj.agregar_conocimiento(home, a.proyecto, Path(ruta))
        print(messages.text("cli_proj_knowledge_added", cfg, name=r["nombre"], bytes=r["bytes"]))
    for nombre in a.quitar or []:
        status = messages.text("cli_proj_removed", cfg) if pj.quitar_conocimiento(home, a.proyecto, nombre) else messages.text("cli_proj_not_found", cfg)
        print(f"{nombre}: {status}")
    ins = pj.leer_instrucciones(home, a.proyecto)
    print(messages.text("cli_proj_summary", cfg, project=a.proyecto, chars=len(ins), folder=pj.carpeta(home, a.proyecto)))
    for k in pj.listar_conocimiento(home, a.proyecto):
        print(f"  - {k['nombre']:<40} {k['bytes']:>8} B  sha256:{k['sha256_16']}")
    return 0


def cmd_chat(a) -> int:
    from .cli import ctx
    _, store, cfg = ctx()
    if a.titulo:
        pj.renombrar(store, a.proyecto, a.sesion, a.titulo)
    if a.fijar is not None:
        pj.fijar(store, a.proyecto, a.sesion, a.fijar)
    if a.exportar:
        destino = Path(a.exportar)
        if destino.exists():
            raise PolicyError(messages.text("cli_chat_err_exists", cfg, path=destino))
        destino.write_text(pj.exportar(store, a.proyecto, a.sesion), encoding="utf-8")
        print(messages.text("cli_chat_exported", cfg, path=destino))
    if a.rama:          # V5b: edit/retry (without --incluir) or branch (with --incluir) from a turn
        from .ramas import bifurcar
        r = bifurcar(store, a.proyecto, a.sesion, a.rama, a.incluir)
        print(messages.text("cli_chat_branched", cfg, project=a.proyecto, session=r["session"],
                            title=r["title"], count=r["heredados"], source=a.sesion))
        return 0
    m = pj.meta_sesiones(store).get((a.proyecto, a.sesion), {})
    pinned = messages.text("cli_chat_pinned_suffix", cfg) if m.get("pinned") else ""
    print(messages.text("cli_chat_summary", cfg, project=a.proyecto, session=a.sesion,
                        title=m.get("title") or a.sesion, pinned=pinned))
    return 0


def cmd_buscar(a) -> int:
    from .cli import ctx
    _, store, _ = ctx()
    for h in pj.buscar(store, a.texto, a.project, a.n):
        print(f"{h['project']}/{h['session']} [{h['campo']}] {h['task_id'] or ''}  {h['fragmento']}")
    return 0


def register(sub) -> None:
    labels = messages.catalog(messages.installation_language())
    x = sub.add_parser("proyecto", help=labels["cli_help_project"])
    x.add_argument("proyecto")
    x.add_argument("--instrucciones", metavar="ARCHIVO", help=labels["cli_help_project_instructions"])
    x.add_argument("--agregar", action="append", metavar="RUTA", help=labels["cli_help_project_add"])
    x.add_argument("--quitar", action="append", metavar="NOMBRE")
    x.set_defaults(fn=cmd_proyecto)
    x = sub.add_parser("chat", help=labels["cli_help_chat"])
    x.add_argument("proyecto"); x.add_argument("sesion")
    x.add_argument("--titulo")
    g = x.add_mutually_exclusive_group()
    g.add_argument("--fijar", dest="fijar", action="store_true", default=None)
    g.add_argument("--desfijar", dest="fijar", action="store_false")
    x.add_argument("--exportar", metavar="ARCHIVO.md")
    x.add_argument("--rama", metavar="TAREA", help=labels["cli_help_chat_branch"])
    x.add_argument("--incluir", action="store_true", help=labels["cli_help_chat_include"])
    x.set_defaults(fn=cmd_chat)
    x = sub.add_parser("buscar", help=labels["cli_help_search"])
    x.add_argument("texto"); x.add_argument("--project"); x.add_argument("-n", type=int, default=30)
    x.set_defaults(fn=cmd_buscar)
