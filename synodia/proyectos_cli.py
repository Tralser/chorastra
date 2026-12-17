"""V5a (note 89): project and chat commands. All local, 0 tokens."""
from __future__ import annotations

import sys
from pathlib import Path

from . import proyectos as pj
from .policy import PolicyError


def cmd_proyecto(a) -> int:
    from .cli import ctx
    home, _, _ = ctx()
    if a.instrucciones is not None:
        texto = sys.stdin.read() if a.instrucciones == "-" else Path(a.instrucciones).read_text(encoding="utf-8")
        pj.guardar_instrucciones(home, a.proyecto, texto)
    for ruta in a.agregar or []:
        r = pj.agregar_conocimiento(home, a.proyecto, Path(ruta))
        print(f"conocimiento: {r['nombre']} ({r['bytes']} B)")
    for nombre in a.quitar or []:
        print(f"{nombre}: {'quitado' if pj.quitar_conocimiento(home, a.proyecto, nombre) else 'no existía'}")
    ins = pj.leer_instrucciones(home, a.proyecto)
    print(f"{a.proyecto}: instrucciones {len(ins)} caracteres · carpeta {pj.carpeta(home, a.proyecto)}")
    for k in pj.listar_conocimiento(home, a.proyecto):
        print(f"  - {k['nombre']:<40} {k['bytes']:>8} B  sha256:{k['sha256_16']}")
    return 0


def cmd_chat(a) -> int:
    from .cli import ctx
    _, store, _ = ctx()
    if a.titulo:
        pj.renombrar(store, a.proyecto, a.sesion, a.titulo)
    if a.fijar is not None:
        pj.fijar(store, a.proyecto, a.sesion, a.fijar)
    if a.exportar:
        destino = Path(a.exportar)
        if destino.exists():
            raise PolicyError(f"{destino} ya existe: no se sobrescribe.")
        destino.write_text(pj.exportar(store, a.proyecto, a.sesion), encoding="utf-8")
        print(f"exportado a {destino}")
    if a.rama:          # V5b: edit/retry (without --incluir) or branch (with --incluir) from a turn
        from .ramas import bifurcar
        r = bifurcar(store, a.proyecto, a.sesion, a.rama, a.incluir)
        print(f"rama {a.proyecto}/{r['session']} «{r['title']}»: hereda {r['heredados']} turno(s) de {a.sesion}")
        return 0
    m = pj.meta_sesiones(store).get((a.proyecto, a.sesion), {})
    print(f"{a.proyecto}/{a.sesion}: «{m.get('title') or a.sesion}»" + (" · fijado" if m.get("pinned") else ""))
    return 0


def cmd_buscar(a) -> int:
    from .cli import ctx
    _, store, _ = ctx()
    for h in pj.buscar(store, a.texto, a.project, a.n):
        print(f"{h['project']}/{h['session']} [{h['campo']}] {h['task_id'] or ''}  {h['fragmento']}")
    return 0


def register(sub) -> None:
    x = sub.add_parser("proyecto", help="instrucciones y archivos de conocimiento del proyecto (V5a)")
    x.add_argument("proyecto")
    x.add_argument("--instrucciones", metavar="ARCHIVO", help="reemplaza las instrucciones ('-' lee stdin)")
    x.add_argument("--agregar", action="append", metavar="RUTA", help="añade un archivo de conocimiento")
    x.add_argument("--quitar", action="append", metavar="NOMBRE")
    x.set_defaults(fn=cmd_proyecto)
    x = sub.add_parser("chat", help="renombrar, fijar, exportar o ramificar un chat (sesión) (V5a-b)")
    x.add_argument("proyecto"); x.add_argument("sesion")
    x.add_argument("--titulo")
    g = x.add_mutually_exclusive_group()
    g.add_argument("--fijar", dest="fijar", action="store_true", default=None)
    g.add_argument("--desfijar", dest="fijar", action="store_false")
    x.add_argument("--exportar", metavar="ARCHIVO.md")
    x.add_argument("--rama", metavar="TAREA", help="crea una rama del chat en ese turno (V5b)")
    x.add_argument("--incluir", action="store_true", help="con --rama, la rama hereda también ese turno")
    x.set_defaults(fn=cmd_chat)
    x = sub.add_parser("buscar", help="busca en títulos, preguntas y respuestas de los chats (V5a)")
    x.add_argument("texto"); x.add_argument("--project"); x.add_argument("-n", type=int, default=30)
    x.set_defaults(fn=cmd_buscar)
