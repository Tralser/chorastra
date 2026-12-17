"""V7: `synodia herramientas` (fixed cost table and audit of recorded argv) and `synodia gh` (GitHub via
`gh`, zero model tokens). All off by default: a tool is only enabled with `ask --herramienta`."""
from __future__ import annotations

import json
import subprocess
import sys
import time
from pathlib import Path

from . import herramientas as hr

NOTA = {("claude", "web"): "WebSearch y WebFetch", ("claude", "mcp"): "un servidor MCP por archivo (--mcp-config)",
        ("codex", "web"): 'web_search="live"'}


def auditoria(store, home: Path, dias: float = 7) -> dict:
    """Scans recent attempts with recorded argv and compares their tools with those requested by their task."""
    desde = time.time() - dias * 86400
    filas = store.query("SELECT a.id, a.provider, t.meta FROM attempts a JOIN tasks t ON t.id = a.task_id "
                        "WHERE a.started_at >= ? ORDER BY a.started_at", (desde,))
    vistos, sin_argv, infracciones = 0, 0, []
    for f in filas:
        p = Path(home) / "runs" / f["id"] / "argv.json"
        if not p.is_file():
            sin_argv += 1
            continue
        vistos += 1
        pedidas = (json.loads(f["meta"] or "{}") or {}).get("herramientas")
        for msg in hr.auditar(json.loads(p.read_text(encoding="utf-8")), f["provider"], pedidas):
            infracciones.append({"intento": f["id"], "proveedor": f["provider"], "infraccion": msg})
    return {"intentos": vistos, "sin_argv": sin_argv, "infracciones": infracciones}


def cmd_herramientas(a) -> int:
    from .cli import ctx
    home, store, _ = ctx()
    if getattr(a, "json", False):
        if not a.auditar:
            from .policy import PolicyError
            raise PolicyError("--json requiere --auditar")
        r = auditoria(store, home, a.dias)
        print(json.dumps(r, ensure_ascii=False, indent=2))
        return 1 if r["infracciones"] else 0
    print("Herramientas bajo demanda (todo apagado por defecto; se encienden con `ask --herramienta`):")
    print(f"  {'cliente':8} {'herramienta':12} {'coste fijo extra':18} qué enciende")
    for prov, tabla in hr.COSTO_FIJO.items():
        for h, n in tabla.items():
            coste = f"+{n:,} tok".replace(",", ".") if n is not None else "sin medir"
            print(f"  {prov:8} {h:12} {coste:18} {NOTA.get((prov, h), '')}")
    print("  agy y locales: sin herramientas por llamada (agy va en plan + sandbox). GitHub: `synodia gh`, 0 tokens.")
    if a.auditar:
        r = auditoria(store, home, a.dias)
        print(f"\nAuditoría de {a.dias:g} días: {r['intentos']} intentos con argv registrado "
              f"({r['sin_argv']} anteriores a V7, sin argv). Herramientas no pedidas: {len(r['infracciones'])}.")
        for x in r["infracciones"]:
            print(f"  {x['intento']} ({x['proveedor']}): {x['infraccion']}")
        return 1 if r["infracciones"] else 0
    return 0


def cmd_gh(a) -> int:
    argv = hr.gh_argv(list(a.args), si=a.si)      # read-only is free; irreversible actions require --si; everything else is never allowed
    if hr.es_irreversible(list(a.args)):
        print(f"aprobado con --si: {' '.join(argv)}", file=sys.stderr)
    r = subprocess.run(argv, capture_output=True, text=True, encoding="utf-8", errors="replace",
                       stdin=subprocess.DEVNULL, timeout=a.timeout)
    sys.stdout.write(r.stdout)
    sys.stderr.write(r.stderr)
    return r.returncode


def register(sub) -> None:
    x = sub.add_parser("herramientas", help="V7: coste fijo por herramienta y auditoría del argv registrado")
    x.add_argument("--auditar", action="store_true", help="comprueba que ningún intento llevó herramientas no pedidas")
    x.add_argument("--dias", type=float, default=7)
    x.add_argument("--json", action="store_true", help="con --auditar, imprime la auditoría en JSON")
    x.set_defaults(fn=cmd_herramientas)
    x = sub.add_parser("gh", help="V7: GitHub vía gh (PR, issues, CI) sin tokens; lo irreversible exige --si")
    x.add_argument("--si", action="store_true", help="aprueba una acción irreversible (crear, comentar, fusionar…)")
    x.add_argument("--timeout", type=float, default=60)
    x.add_argument("args", nargs="+", help="subcomando de gh, p. ej. pr list")
    x.set_defaults(fn=cmd_gh)
