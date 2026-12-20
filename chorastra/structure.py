"""Deterministic map of a repository: what is there, where, and what for, without inference.

Replaces the agent's initial exploration (listing, opening, searching) with a compact index: per tracked
file, its line count, its declared purpose (docstring or first heading), and its top-level symbols
with line ranges. Tagged with the Git HEAD to know if it is up to date.
"""
from __future__ import annotations

import ast
import subprocess
from pathlib import Path

from .adapters import git_exe
from .context import tracked_files
from .policy import MAX_FILE_BYTES, is_protected

TEXT_EXT = {".py", ".md", ".json", ".toml", ".txt", ".yml", ".yaml", ".js", ".ts", ".ps1", ".sh", ".cfg", ".ini"}


def head(repo: Path) -> str:
    r = subprocess.run([git_exe(), "-C", str(repo), "rev-parse", "--short", "HEAD"], capture_output=True, text=True)
    return r.stdout.strip() or "sin-commit"


def describe(path: Path) -> tuple[int, str, list[str]]:
    text = path.read_text(encoding="utf-8")
    lines = text.splitlines()
    purpose, symbols = "", []
    if path.suffix == ".py":
        try:
            tree = ast.parse(text)
        except SyntaxError:
            return len(lines), "(no compila)", []
        doc = ast.get_docstring(tree)
        purpose = doc.strip().splitlines()[0] if doc else ""
        for n in tree.body:
            if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                if isinstance(n, ast.ClassDef):
                    methods = [m.name for m in n.body if isinstance(m, (ast.FunctionDef, ast.AsyncFunctionDef))
                               and not (m.name.startswith("__") and m.name != "__init__")]
                    inner = f" [{' '.join(methods)}]" if methods else ""
                    symbols.append(f"class {n.name}:{n.lineno}-{n.end_lineno}{inner}")
                else:
                    symbols.append(f"{n.name}:{n.lineno}-{n.end_lineno}")
    elif path.suffix == ".md":
        purpose = next((l.lstrip("# ").strip() for l in lines if l.startswith("#")), "")
        symbols = [f"{l.lstrip('# ').strip()}:{i}" for i, l in enumerate(lines, 1) if l.startswith("## ")][:12]
    elif path.suffix == ".json":
        import json
        try:
            data = json.loads(text)
            purpose = ("JSON {" + ", ".join(list(data)[:6]) + "}") if isinstance(data, dict) else f"JSON [{len(data)}]"
        except json.JSONDecodeError:
            purpose = "JSON (no parsea o JSONL)"
    elif lines:
        purpose = lines[0].strip()[:80]
    return len(lines), purpose[:110], symbols


def build_map(repo: Path, max_symbols: int = 14) -> str:
    repo = repo.resolve()
    files = sorted(tracked_files(repo))
    out = [f"# Mapa de {repo.name} @ {head(repo)}",
           "Generado por `chorastra map` (determinista). Formato: ruta (líneas) — propósito · símbolos:línea_ini-fin.", ""]
    current_dir = None
    for rel in files:
        p = repo / rel
        cur = repo
        is_link = False
        for part in Path(rel).parts:
            cur = cur / part
            if cur.is_symlink():
                is_link = True
                break
        if is_link or not p.resolve().is_relative_to(repo) or is_protected(p) or is_protected(p.resolve()) or not p.is_file():
            continue
        d = str(Path(rel).parent).replace("\\", "/")
        if d != current_dir:
            out.append(f"\n## {d if d != '.' else '(raíz)'}")
            current_dir = d
        small_plain = p.suffix == "" or p.name.startswith(".")
        if (p.suffix.lower() not in TEXT_EXT and not (small_plain and p.stat().st_size < 65536)) \
                or p.stat().st_size > MAX_FILE_BYTES:
            out.append(f"- {Path(rel).name} (binario o grande, {p.stat().st_size} B)")
            continue
        try:
            n, purpose, syms = describe(p)
        except UnicodeDecodeError:
            out.append(f"- {Path(rel).name} (no UTF-8)")
            continue
        extra = f" · {', '.join(syms[:max_symbols])}" + (f" (+{len(syms) - max_symbols})" if len(syms) > max_symbols else "") \
            if syms else ""
        out.append(f"- {Path(rel).name} ({n}) — {purpose or 's/d'}{extra}")
    return "\n".join(out) + "\n"
