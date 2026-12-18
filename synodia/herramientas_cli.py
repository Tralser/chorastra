"""V7: `synodia herramientas` (fixed cost table and audit of recorded argv) and `synodia gh` (GitHub via
`gh`, zero model tokens). All off by default: a tool is only enabled with `ask --herramienta`."""
from __future__ import annotations

import json
import subprocess
import sys
import time
from pathlib import Path

from . import herramientas as hr, messages

NOTA = {("claude", "web"): "cli_tools_note_claude_web", ("claude", "mcp"): "cli_tools_note_claude_mcp",
        ("codex", "web"): "cli_tools_note_codex_web"}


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
    home, store, cfg = ctx()
    if getattr(a, "json", False):
        if not a.auditar:
            from .policy import PolicyError
            raise PolicyError(messages.text("cli_tools_err_json_needs_audit", cfg))
        r = auditoria(store, home, a.dias)
        print(json.dumps(r, ensure_ascii=False, indent=2))
        return 1 if r["infracciones"] else 0
    print(messages.text("cli_tools_header", cfg))
    print(f"  {messages.text('cli_tools_col_client', cfg):8} {messages.text('cli_tools_col_tool', cfg):12} "
          f"{messages.text('cli_tools_col_cost', cfg):18} {messages.text('cli_tools_col_enables', cfg)}")
    unmeasured = messages.text("cli_tools_unmeasured", cfg)
    for prov, tabla in hr.COSTO_FIJO.items():
        for h, n in tabla.items():
            coste = f"+{n:,} tok".replace(",", ".") if n is not None else unmeasured
            note_key = NOTA.get((prov, h))
            print(f"  {prov:8} {h:12} {coste:18} {messages.text(note_key, cfg) if note_key else ''}")
    print(messages.text("cli_tools_footer", cfg))
    if a.auditar:
        r = auditoria(store, home, a.dias)
        print(messages.text("cli_tools_audit_summary", cfg, days=f"{a.dias:g}", attempts=r["intentos"],
                            missing=r["sin_argv"], violations=len(r["infracciones"])))
        for x in r["infracciones"]:
            print(f"  {x['intento']} ({x['proveedor']}): {x['infraccion']}")
        return 1 if r["infracciones"] else 0
    return 0


def cmd_gh(a) -> int:
    argv = hr.gh_argv(list(a.args), si=a.si)      # read-only is free; irreversible actions require --si; everything else is never allowed
    if hr.es_irreversible(list(a.args)):
        print(messages.text("cli_gh_approved", cmd=" ".join(argv)), file=sys.stderr)
    r = subprocess.run(argv, capture_output=True, text=True, encoding="utf-8", errors="replace",
                       stdin=subprocess.DEVNULL, timeout=a.timeout)
    sys.stdout.write(r.stdout)
    sys.stderr.write(r.stderr)
    return r.returncode


def register(sub) -> None:
    labels = messages.catalog(messages.installation_language())
    x = sub.add_parser("herramientas", help=labels["cli_help_tools"])
    x.add_argument("--auditar", action="store_true", help=labels["cli_help_tools_audit"])
    x.add_argument("--dias", type=float, default=7)
    x.add_argument("--json", action="store_true", help=labels["cli_help_tools_json"])
    x.set_defaults(fn=cmd_herramientas)
    x = sub.add_parser("gh", help=labels["cli_help_gh"])
    x.add_argument("--si", action="store_true", help=labels["cli_help_gh_yes"])
    x.add_argument("--timeout", type=float, default=60)
    x.add_argument("args", nargs="+", help=labels["cli_help_gh_args"])
    x.set_defaults(fn=cmd_gh)
