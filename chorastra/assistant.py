"""New project assistant: diagnosis and guided setup (0 tokens, stdlib only)."""
from __future__ import annotations

import json
import shutil
import subprocess
from pathlib import Path

from .adapters import git_exe
from .policy import PolicyError, is_protected

IGNORED_DIRS = {".git", "node_modules", ".venv", "venv", "__pycache__", ".state"}
ALLOWED_ROOT_MD = {"README", "AGENTS", "CLAUDE", "GEMINI", "RELEVO", "CHANGELOG", "LICENSE"}
MAX_DEPTH = 3
MAX_ENTRIES = 5000
MAX_ROOT_FILES = 12
MAX_AGENTS_LINES = 60

AGENTS_TEMPLATE = """# Proyecto

Qué es: (describe brevemente el proyecto).

## Cómo retomar

Lee la ficha de la tarea en `tasks/` y, si no basta, `RELEVO.md` (estado generado).

## Reglas

- Un solo archivo de instrucciones: `AGENTS.md` (≤ 60 líneas).
- No crear `CLAUDE.md` al lado de `AGENTS.md`.
- Las guías largas van en `docs/` y se enlazan desde aquí; no se copian.

## Índice

- `docs/DECISIONES.md` — decisiones de diseño numeradas.
- `tasks/` — fichas de trabajo (`<ID>.json`).
- `tests/` — pruebas unitarias.
"""

GITIGNORE_TEMPLATE = """.state/
.env
__pycache__/
*.pyc
.venv/
"""

DECISIONES_TEMPLATE = """# Decisiones

## D1. Estructura inicial del proyecto

- **Contexto:** Se inicia el proyecto siguiendo la estructura recomendada.
- **Decisión:** Mantener `AGENTS.md` corto (≤ 60 líneas), fichas en `tasks/` y decisiones en `docs/DECISIONES.md`.
- **Consecuencia:** Menor consumo de contexto y trazabilidad clara.
"""

EJEMPLO_TASK = {
    "id": "EJEMPLO",
    "objetivo": "Definir la primera tarea del proyecto",
    "alcance": "Acotar los archivos y el resultado esperado",
    "archivos": ["AGENTS.md", "docs/DECISIONES.md"],
    "aceptacion": ["Pruebas unitarias pasando"],
    "permisos": {"leer": True, "escribir": True, "ejecutar": False},
    "proximo_paso": "Editar esta ficha con los datos reales de la tarea",
}


def _scan_tree(root: Path) -> tuple[list[Path], list[Path]]:
    """Traverses up to MAX_DEPTH levels and MAX_ENTRIES entries, ignoring IGNORED_DIRS."""
    files: list[Path] = []
    dirs: list[Path] = []
    if not root.exists() or not root.is_dir():
        return files, dirs

    stack: list[tuple[Path, int]] = [(root, 0)]
    seen = 0
    while stack and seen < MAX_ENTRIES:
        current, depth = stack.pop()
        if depth >= MAX_DEPTH:
            continue
        try:
            entries = sorted(current.iterdir(), key=lambda p: p.name)
        except OSError:
            continue
        for entry in entries:
            if seen >= MAX_ENTRIES:
                break
            seen += 1
            if entry.is_symlink() or entry.is_junction():
                continue
            if entry.is_dir():
                if entry.name in IGNORED_DIRS:
                    continue
                dirs.append(entry)
                stack.append((entry, depth + 1))
            else:
                files.append(entry)
    return files, dirs


def _line_count(path: Path) -> int:
    try:
        return len(path.read_text(encoding="utf-8", errors="replace").splitlines())
    except OSError:
        return 0


def diagnosticar(carpeta: str | Path, cfg=None) -> dict:
    """Inspects a folder without modifying anything and returns findings and proposals."""
    from . import messages
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    root = Path(carpeta).resolve()
    exists = root.exists() and root.is_dir()

    if not exists:
        files: list[Path] = []
        dirs: list[Path] = []
    else:
        files, dirs = _scan_tree(root)

    visible_files = [f for f in files if not f.name.startswith(".")]
    root_files = [f for f in files if f.parent == root]

    agents_path = root / "AGENTS.md"
    has_agents = agents_path.is_file()
    agents_lines = _line_count(agents_path) if has_agents else 0
    has_claude = (root / "CLAUDE.md").is_file()
    has_git = (root / ".git").exists()
    gitignore_path = root / ".gitignore"
    has_gitignore = gitignore_path.is_file()
    has_docs = (root / "docs").is_dir()
    has_decisiones = (root / "docs" / "DECISIONES.md").is_file()
    tasks_dir = root / "tasks"
    has_tasks_json = tasks_dir.is_dir() and any(
        p.is_file() and p.suffix.lower() == ".json" for p in tasks_dir.iterdir()
    )
    has_tests = (root / "tests").is_dir()

    loose_md = [
        f for f in root_files
        if f.suffix.lower() == ".md" and f.stem.upper() not in ALLOWED_ROOT_MD
    ]
    loose_tests = [
        f for f in root_files
        if f.name.startswith("test_") and f.suffix.lower() == ".py"
    ]
    too_many_root_files = len(root_files) > MAX_ROOT_FILES
    has_desorden = bool(loose_md or loose_tests or too_many_root_files)

    if not exists or (len(visible_files) <= 3 and not has_agents):
        estado = "nueva"
    elif has_agents and agents_lines <= MAX_AGENTS_LINES and has_git and has_gitignore and has_docs and not has_desorden:
        estado = "ordenada"
    else:
        estado = "desordenada"

    hallazgos: list[dict] = []
    if not has_agents:
        hallazgos.append({"ok": False, "texto": t("init_find_no_agents")})
    elif agents_lines > MAX_AGENTS_LINES:
        hallazgos.append({"ok": False, "texto": t("init_find_agents_long", lines=agents_lines, max=MAX_AGENTS_LINES)})
    else:
        hallazgos.append({"ok": True, "texto": t("init_find_agents_ok", lines=agents_lines)})

    if has_agents and has_claude:
        hallazgos.append({"ok": False, "texto": t("init_find_claude_dup")})

    hallazgos.append({
        "ok": has_git,
        "texto": t("init_find_git_ok") if has_git else t("init_find_git_missing"),
    })

    if not has_gitignore:
        hallazgos.append({"ok": False, "texto": t("init_find_gitignore_missing")})
    else:
        gi_text = gitignore_path.read_text(encoding="utf-8", errors="replace")
        missing_gi = [pat for pat in (".state/", ".env") if pat not in gi_text]
        if missing_gi:
            hallazgos.append({"ok": False, "texto": t("init_find_gitignore_incomplete", missing=", ".join(missing_gi))})
        else:
            hallazgos.append({"ok": True, "texto": t("init_find_gitignore_ok")})

    hallazgos.append({
        "ok": has_decisiones,
        "texto": t("init_find_decisions_ok") if has_decisiones else t("init_find_decisions_missing"),
    })
    hallazgos.append({
        "ok": has_tasks_json,
        "texto": t("init_find_tasks_ok") if has_tasks_json else t("init_find_tasks_missing"),
    })
    hallazgos.append({
        "ok": has_tests,
        "texto": t("init_find_tests_ok") if has_tests else t("init_find_tests_missing"),
    })

    if has_desorden:
        detalles = []
        if too_many_root_files:
            detalles.append(t("init_mess_files", count=len(root_files), max=MAX_ROOT_FILES))
        if loose_md:
            detalles.append(t("init_mess_md", count=len(loose_md)))
        if loose_tests:
            detalles.append(t("init_mess_tests", count=len(loose_tests)))
        hallazgos.append({"ok": False, "texto": t("init_find_root_mess", details="; ".join(detalles))})
    else:
        hallazgos.append({"ok": True, "texto": t("init_find_root_ok")})

    propuestas: list[dict] = []

    def add_prop(tipo: str, ruta: str, motivo: str, **extra) -> None:
        item = {"n": len(propuestas) + 1, "tipo": tipo, "ruta": ruta, "motivo": motivo}
        item.update(extra)
        propuestas.append(item)

    if not has_agents:
        add_prop("crear", "AGENTS.md", t("init_prop_agents"), contenido=AGENTS_TEMPLATE)
    if not has_gitignore:
        add_prop("crear", ".gitignore", t("init_prop_gitignore"), contenido=GITIGNORE_TEMPLATE)
    if not has_decisiones:
        add_prop("crear", "docs/DECISIONES.md", t("init_prop_decisions"), contenido=DECISIONES_TEMPLATE)
    if not (root / "tasks" / "EJEMPLO.json").exists() and not has_tasks_json:
        add_prop(
            "crear",
            "tasks/EJEMPLO.json",
            t("init_prop_example_task"),
            contenido=json.dumps(EJEMPLO_TASK, indent=2, ensure_ascii=False) + "\n",
        )
    if not has_git:
        add_prop("git_init", ".git", t("init_prop_git_init"))

    for md in loose_md:
        add_prop(
            "mover",
            f"docs/{md.name}",
            t("init_prop_move_md", name=md.name),
            origen=md.name,
            destino=f"docs/{md.name}",
        )
    for tf in loose_tests:
        add_prop(
            "mover",
            f"tests/{tf.name}",
            t("init_prop_move_test", name=tf.name),
            origen=tf.name,
            destino=f"tests/{tf.name}",
        )

    return {
        "carpeta": str(root),
        "estado": estado,
        "hallazgos": hallazgos,
        "propuestas": propuestas,
    }


def _dentro(root: Path, rel: str) -> Path:
    """Resolves a proposal path, ensuring it stays inside the folder (a tampered proposal cannot escape)."""
    dest = (root / rel).resolve()
    if dest != root and root not in dest.parents:
        raise PolicyError(f"Ruta fuera de la carpeta: {rel}")
    return dest


def aplicar(carpeta: str | Path, diag: dict, aprobadas: set[int], cfg=None) -> list[dict]:
    """Applies only approved proposals without overwriting existing files."""
    from . import messages
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    root = Path(carpeta).resolve()
    if is_protected(root):
        raise PolicyError(f"Carpeta protegida: {root}")
    resultados: list[dict] = []

    for prop in diag.get("propuestas", []):
        n = prop["n"]
        if n not in aprobadas:
            continue
        tipo = prop["tipo"]

        if tipo == "crear":
            dest = _dentro(root, prop["ruta"])
            if dest.exists():
                resultados.append({"n": n, "hecho": False, "detalle": t("init_res_exists", path=prop["ruta"])})
                continue
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_text(prop["contenido"], encoding="utf-8")
            resultados.append({"n": n, "hecho": True, "detalle": t("init_res_created", path=prop["ruta"])})

        elif tipo == "mover":
            src = _dentro(root, prop["origen"])
            dest = _dentro(root, prop["destino"])
            if not src.exists():
                resultados.append({"n": n, "hecho": False, "detalle": t("init_res_missing_src", path=prop["origen"])})
                continue
            if dest.exists():
                resultados.append({"n": n, "hecho": False, "detalle": t("init_res_dest_exists", path=prop["destino"])})
                continue
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.move(str(src), str(dest))
            resultados.append({"n": n, "hecho": True, "detalle": t("init_res_moved", src=prop["origen"], dest=prop["destino"])})

        elif tipo == "git_init":
            root.mkdir(parents=True, exist_ok=True)
            try:
                proc = subprocess.run(
                    [git_exe(), "init"],
                    cwd=str(root),
                    capture_output=True,
                    text=True,
                    encoding="utf-8",
                    errors="replace",
                    stdin=subprocess.DEVNULL,
                    timeout=15,
                )
            except (FileNotFoundError, subprocess.TimeoutExpired) as exc:
                resultados.append({"n": n, "hecho": False, "detalle": t("init_res_git_err", error=exc)})
                continue
            if proc.returncode == 0:
                resultados.append({"n": n, "hecho": True, "detalle": t("init_res_git_ok")})
            else:
                err = (proc.stderr or proc.stdout or "").strip()
                resultados.append({"n": n, "hecho": False, "detalle": t("init_res_git_fail", error=err)})

        else:
            resultados.append({"n": n, "hecho": False, "detalle": t("init_res_unknown_type", kind=tipo)})

    return resultados


def _parse_aprobar(raw: str | None, cfg=None) -> set[int]:
    if not raw:
        return set()
    from . import messages
    out: set[int] = set()
    for part in raw.split(","):
        part = part.strip()
        if not (part.isascii() and part.isdigit()):
            raise PolicyError(messages.text("cli_new_err_approve_fmt", cfg, raw=repr(raw)))
        out.add(int(part))
    return out


_STATUS_KEYS = {"nueva": "init_status_new", "ordenada": "init_status_tidy", "desordenada": "init_status_untidy"}
_TYPE_KEYS = {"crear": "init_prop_type_create", "mover": "init_prop_type_move", "git_init": "init_prop_type_git_init"}


def cmd_nuevo(args) -> int:
    from . import messages, term
    from .policy import load_config, state_home
    cfg = load_config(state_home())
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    th = term.current()
    diag = diagnosticar(args.carpeta, cfg=cfg)
    status_label = t(_STATUS_KEYS[diag["estado"]]) if diag["estado"] in _STATUS_KEYS else diag["estado"]
    out = [
        th.header(t("cli_new_title"), status_label),
        "",
        *th.wrap(t("cli_new_folder", folder=diag["carpeta"]), indent=2, color="muted"),
        *th.wrap(t("cli_new_status", status=status_label), indent=2, color=th.status_tone(diag["estado"])),
        "",
        th.section(t("cli_new_findings")),
    ]
    for h in diag["hallazgos"]:
        icon = th.icon("local") if h["ok"] else th.icon("error")
        out.extend(th.wrap_item(icon, "", h["texto"], name_width=0, detail_color="cream" if h["ok"] else "warn"))
    out.extend(["", th.section(t("cli_new_proposals"))])
    if not diag["propuestas"]:
        out.append(th.item(th.icon("off"), t("cli_new_none").strip(), name_width=1, name_color="muted"))
    for p in diag["propuestas"]:
        tlabel = t(_TYPE_KEYS[p["tipo"]]) if p["tipo"] in _TYPE_KEYS else p["tipo"]
        detail = f"{tlabel} {p['ruta']} {th.sym('dot')} {p['motivo']}"
        out.extend(th.wrap_item(th.icon("warn"), f"[{p['n']}]", detail, name_width=4, name_color="brass", detail_color="cream"))

    aprobadas = _parse_aprobar(args.aprobar, cfg)
    desconocidas = aprobadas - {p["n"] for p in diag["propuestas"]}
    if desconocidas:
        raise PolicyError(t("cli_new_err_unknown_proposals", items=sorted(desconocidas)))
    if args.si and not aprobadas:
        out.append("")
        out.extend(th.wrap(t("cli_new_warn_yes_no_approve"), indent=2, color="warn"))
        print("\n".join(out))
        return 0
    if args.aprobar and not args.si:
        out.append("")
        out.extend(th.wrap(t("cli_new_warn_approve_no_yes"), indent=2, color="warn"))
        print("\n".join(out))
        return 0
    if args.si and aprobadas:
        res = aplicar(args.carpeta, diag, aprobadas, cfg=cfg)
        out.extend(["", th.section(t("cli_new_result"))])
        for r in res:
            icon = th.icon("local") if r["hecho"] else th.icon("error")
            out.extend(th.wrap_item(icon, f"[{r['n']}]", r["detalle"], name_width=4, name_color="brass",
                                    detail_color="cyan" if r["hecho"] else "error"))
    print("\n".join(out))
    return 0


def register(subparsers, labels: dict[str, str] | None = None) -> None:
    import argparse
    from . import messages
    if labels is None:
        labels = messages.catalog(messages.installation_language())
    p = subparsers.add_parser("init", help=labels["cli_help_new"])
    p.add_argument("carpeta", metavar="FOLDER", help=labels["cli_help_new_folder"])
    p.add_argument("--approve", dest="aprobar", help=labels["cli_help_new_approve"])
    p.add_argument("--aprobar", dest="aprobar", help=argparse.SUPPRESS)
    p.add_argument("--yes", dest="si", action="store_true", help=labels["cli_help_new_yes"])
    p.add_argument("--si", dest="si", action="store_true", help=argparse.SUPPRESS)
    p.set_defaults(fn=cmd_nuevo)
