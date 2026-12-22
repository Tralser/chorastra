"""`chorastra herramientas` (fixed cost table and audit of recorded argv) and `chorastra gh` (GitHub via
`gh`, zero model tokens). All off by default: a tool is only enabled with `ask --herramienta`."""
from __future__ import annotations

import json
import subprocess
import sys
import time
from pathlib import Path

from . import herramientas as hr, messages, term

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
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    if getattr(a, "json", False):
        if not a.auditar:
            from .policy import PolicyError
            raise PolicyError(t("cli_tools_err_json_needs_audit"))
        r = auditoria(store, home, a.dias)
        print(json.dumps(r, ensure_ascii=False, indent=2))
        return 1 if r["infracciones"] else 0
    th = term.current()
    out = [
        th.header(t("cli_tools_title"), t("cli_zero_tokens")),
        "",
        *th.wrap(t("cli_tools_header"), indent=2, color="muted"),
        "",
    ]
    headers = [t("cli_tools_col_client"), t("cli_tools_col_tool"), t("cli_tools_col_cost"), t("cli_tools_col_enables")]
    unmeasured = t("cli_tools_unmeasured")
    raw_rows = []
    styled_rows = []
    for prov, tabla in hr.COSTO_FIJO.items():
        for h, n in tabla.items():
            coste = f"+{n:,} tok" if n is not None else unmeasured
            note_key = NOTA.get((prov, h))
            enables = t(note_key) if note_key else ""
            raw_rows.append((prov, h, coste, enables))
            styled_rows.append([th.style(prov, "cream"), th.style(h, "cyan"), th.style(coste, "warn" if n else "muted"), th.style(enables, "muted")])
    widths = [max(term.visible_len(headers[i]), *(term.visible_len(r[i]) for r in raw_rows)) for i in range(4)]
    natural = 2 + sum(widths) + 2 * 3
    if natural <= th.width:
        out.extend(th.table(headers, styled_rows))
    else:
        for prov, h, coste, enables in raw_rows:
            detail = f"{coste} {th.sym('dot')} {enables}" if enables else coste
            out.extend(th.wrap_item(th.icon("paid"), f"{prov} {h}", detail, name_width=14, detail_color="muted"))
    out.append("")
    out.extend(th.wrap(t("cli_tools_footer").strip(), indent=2, color="muted"))
    if a.auditar:
        r = auditoria(store, home, a.dias)
        out.extend(["", th.section(t("cli_tools_audit_section"))])
        tone = "error" if r["infracciones"] else "cyan"
        out.extend(th.summary_lines(t("cli_tools_audit_summary", days=f"{a.dias:g}", attempts=r["intentos"],
                                      missing=r["sin_argv"], violations=len(r["infracciones"])).strip(), color=tone))
        for x in r["infracciones"]:
            out.extend(th.wrap_item(th.icon("error"), x["intento"], f"({x['proveedor']}) {x['infraccion']}", name_width=14, detail_color="error"))
        print("\n".join(out))
        return 1 if r["infracciones"] else 0
    print("\n".join(out))
    return 0


def cmd_gh(a) -> int:
    argv = hr.gh_argv(list(a.args), si=a.si)      # read-only is free; irreversible actions require --si; everything else is never allowed
    if hr.es_irreversible(list(a.args)):
        err_th = term.current(sys.stderr)
        for line in err_th.wrap_item(err_th.icon("warn"), "", messages.text("cli_gh_approved", cmd=" ".join(argv)), name_width=0, detail_color="warn"):
            print(line, file=sys.stderr)
    r = subprocess.run(argv, capture_output=True, text=True, encoding="utf-8", errors="replace",
                       stdin=subprocess.DEVNULL, timeout=a.timeout)
    sys.stdout.write(r.stdout)
    sys.stderr.write(r.stderr)
    return r.returncode


def register(sub, labels: dict[str, str] | None = None) -> None:
    import argparse
    if labels is None:
        labels = messages.catalog(messages.installation_language())
    x = sub.add_parser("tools", help=labels["cli_help_tools"])
    x.add_argument("--audit", dest="auditar", action="store_true", help=labels["cli_help_tools_audit"])
    x.add_argument("--auditar", dest="auditar", action="store_true", help=argparse.SUPPRESS)
    x.add_argument("--days", dest="dias", type=float, default=7, metavar="DAYS", help=labels["cli_help_common_days"])
    x.add_argument("--dias", dest="dias", type=float, help=argparse.SUPPRESS)
    x.add_argument("--json", action="store_true", help=labels["cli_help_tools_json"])
    x.set_defaults(fn=cmd_herramientas)
    x = sub.add_parser("gh", help=labels["cli_help_gh"])
    x.add_argument("--yes", dest="si", action="store_true", help=labels["cli_help_gh_yes"])
    x.add_argument("--si", dest="si", action="store_true", help=argparse.SUPPRESS)
    x.add_argument("--timeout", type=float, default=60, metavar="SECONDS", help=labels["cli_help_gh_timeout"])
    x.add_argument("args", nargs="+", metavar="ARGS", help=labels["cli_help_gh_args"])
    x.set_defaults(fn=cmd_gh)
