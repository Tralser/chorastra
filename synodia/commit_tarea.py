"""Local commit limited to the set of files applied by a task."""
from __future__ import annotations

import json
import tempfile
from pathlib import Path

from . import agent, pruebas, workcopy
from .policy import PolicyError, is_protected

AUTHORS = {"codex": ("Codex", "openai.com"), "claude": ("Claude", "anthropic.com"),
           "agy": ("Gemini", "google.com")}


def prepare(store, tid: str) -> tuple[Path, list[str], dict, str]:
    info = agent.info_of(store, tid)
    task, attempts = store.task(tid)
    meta = json.loads(task["meta"])
    root = Path(info["folder"]).resolve()
    paths = (meta.get("applied") or {}).get("applied") or []
    if not paths or info["mode"] != "worktree" or is_protected(root):
        raise PolicyError("Se necesita una tarea aplicada a un repositorio Git.")
    if meta.get("commit"):
        raise PolicyError("La tarea ya tiene un commit registrado.")
    top = workcopy._git_checked(root, "rev-parse", "--show-toplevel").stdout.strip()
    if Path(top).resolve() != root:
        raise PolicyError("La raíz Git no coincide con la carpeta de la tarea.")
    paths = list(dict.fromkeys(workcopy._validate_target(root, path)[0] for path in paths))
    if any(any(part.casefold() == ".git" for part in Path(path).parts) for path in paths):
        raise PolicyError("Los metadatos de Git no se incluyen en un commit de tarea.")
    author = next((a for a in reversed(attempts) if a["status"] == "succeeded"), {})
    name, domain = AUTHORS.get(author.get("provider"), ("Synodia", "localhost"))
    model = str(author.get("model") or "").split("\n", 1)[0].strip().replace("<", "").replace(">", "").replace("\r", "")
    if model and model.casefold() != name.casefold():
        name += f" ({model})"
    return root, paths, meta, f"Co-Authored-By: {name} <noreply@{domain}>"


def details(root: Path, paths: list[str], meta: dict) -> str:
    branch = workcopy._git_checked(root, "branch", "--show-current").stdout.strip()
    result = pruebas.status(meta, "real")
    tests = "sin ejecutar" if result is None else "aprobadas" if result["rc"] == 0 else "fallidas"
    status = workcopy._git_checked(root, "status", "--porcelain=v1", "--no-renames", "-z").stdout.split("\x00")
    other = [row for row in status if row and row[3:] not in paths]
    lines = [f"Rama: {branch or 'HEAD separado'}", f"Pruebas de la carpeta real: {tests}.", "Archivos:"]
    lines.extend(f"  {path}" for path in paths)
    if other:
        lines.append(f"Hay {len(other)} cambios ajenos que quedarán fuera.")
    return "\n".join(lines)


def commit(store, tid: str, message: str | None, confirmed: bool) -> str:
    root, paths, meta, trailer = prepare(store, tid)
    if not confirmed:
        return details(root, paths, meta)
    if not isinstance(message, str) or not message.strip() or len(message) > 4000 or "\x00" in message:
        raise PolicyError("Escribe un mensaje de commit válido.")
    if any(line.lstrip().lower().startswith("co-authored-by:") for line in message.splitlines()):
        raise PolicyError("Synodia agrega la autoría al mensaje de la tarea.")
    git = workcopy._git_checked
    staged = git(root, "--literal-pathspecs", "diff", "--cached", "--name-only", "-z", "--", *paths).stdout
    if staged:
        raise PolicyError("Hay archivos de esta tarea en el índice. Resuelve esa selección antes del commit.")
    git(root, "--literal-pathspecs", "add", "--", *paths)
    try:
        with tempfile.TemporaryDirectory(prefix="synodia-hooks-") as hooks:
            git(root, "--literal-pathspecs", "-c", f"core.hooksPath={hooks}", "commit", "--only",
                "-m", message.strip(), "-m", trailer, "--", *paths)
    except Exception:
        git(root, "--literal-pathspecs", "reset", "-q", "HEAD", "--", *paths)
        raise
    sha = git(root, "rev-parse", "HEAD").stdout.strip()
    store.set_meta(tid, "agent.commit", commit={"sha": sha, "archivos": paths})
    return f"Commit {sha[:12]} guardado."


def command(args) -> int:
    from .cli import ctx
    _, store, _ = ctx()
    try:
        print(commit(store, args.task, args.mensaje, args.si))
    except (RuntimeError, OSError) as exc:
        raise PolicyError(str(exc)) from exc
    return 0


def register(subparsers) -> None:
    parser = subparsers.add_parser("commit-tarea", help="commit local de los archivos aplicados por una tarea")
    parser.add_argument("task")
    parser.add_argument("--mensaje")
    parser.add_argument("--si", action="store_true")
    parser.set_defaults(fn=command)
