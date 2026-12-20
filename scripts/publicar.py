"""Publishing: what leaves the private repository and what stays out.

The working repository is private and keeps the full history, including personal documents. It is never
made public as-is: the public version is **exported** to another folder with a fresh history (single commit),
excluding entries in `.publicignore` and only if no private markers or secrets remain in the exported files.

    python -B scripts/publicar.py               # dry check: what would be exported and any markers found (writes nothing)
    python -B scripts/publicar.py --exportar D  # clean copy in D with one commit; the user decides whether to push

Private markers: the user's home folder and Git email are detected automatically; the rest go in
`.env.publico` (ignored by Git; template in `.env.publico.example`). A line containing `publico-ok` is
allowed (e.g. a fake key in a test). Standard library only.
"""
from __future__ import annotations

import argparse
import fnmatch
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SECRET_RE = re.compile(r"gh[opsu]_[A-Za-z0-9]{20,}|sk-[A-Za-z0-9_-]{20,}|AIza[0-9A-Za-z_-]{30,}"
                       r"|xox[abprs]-[A-Za-z0-9-]{10,}|-----BEGIN [A-Z ]*PRIVATE KEY-----")
OK_MARK = "publico-ok"
NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)


def _git(root: Path, *args: str, env: dict | None = None) -> str:
    r = subprocess.run(["git", *args], cwd=root, capture_output=True, text=True, encoding="utf-8",
                       stdin=subprocess.DEVNULL, creationflags=NO_WINDOW, env=env)
    if r.returncode:
        raise SystemExit(f"git {' '.join(args)} falló: {r.stderr.strip()}")
    return r.stdout


def _env_file(root: Path) -> dict[str, str]:
    out = {}
    p = root / ".env.publico"
    if p.exists():
        for line in p.read_text(encoding="utf-8").splitlines():
            if "=" in line and not line.lstrip().startswith("#"):
                k, v = line.split("=", 1)
                out[k.strip()] = v.strip()
    return out


def markers(root: Path, home: Path | None = None, email: str | None = None) -> list[str]:
    """Strings that must not leak: user home directory (in all three path formats), Git email, and `.env.publico` entries."""
    home = home or Path.home()
    h = str(home)
    found = {h, h.replace("\\", "/"), "/" + h[0].lower() + h[2:].replace("\\", "/") if h[1:2] == ":" else h}
    if email is None:
        email = subprocess.run(["git", "config", "user.email"], cwd=root, capture_output=True, text=True,
                               stdin=subprocess.DEVNULL, creationflags=NO_WINDOW).stdout.strip()
    if email:
        found.add(email)
    extra = os.environ.get("CHORASTRA_MARCAS_PRIVADAS") or os.environ.get("SYNODIA_MARCAS_PRIVADAS") or _env_file(root).get("MARCAS_PRIVADAS", "")
    found.update(m.strip() for m in extra.split("|") if m.strip())
    return sorted((m for m in found if len(m) >= 4), key=str.lower)


def ignored_patterns(root: Path) -> list[str]:
    p = root / ".publicignore"
    if not p.exists():
        return []
    return [ln.strip() for ln in p.read_text(encoding="utf-8").splitlines() if ln.strip() and not ln.startswith("#")]


def is_private(path: str, patterns: list[str]) -> bool:
    for pat in patterns:
        if pat.endswith("/") and (path + "/").startswith(pat):
            return True
        if fnmatch.fnmatch(path, pat):
            return True
    return False


def plan(root: Path, marks: list[str] | None = None) -> dict:
    """Tracked files that would be exported, those excluded, and every private marker or secret found in exported files."""
    tracked = [p for p in _git(root, "ls-files", "-z").split("\0") if p]
    pats = ignored_patterns(root)
    public = [p for p in tracked if not is_private(p, pats)]
    marks = markers(root) if marks is None else marks
    low = [(m, m.lower()) for m in marks]
    findings = []
    for rel in public:
        try:
            text = (root / rel).read_text(encoding="utf-8")
        except (UnicodeDecodeError, OSError):
            continue                                   # binary files: skip text scan
        for n, line in enumerate(text.splitlines(), 1):
            if OK_MARK in line:
                continue
            ll = line.lower()
            for m, ml in low:
                if ml in ll:
                    findings.append((rel, n, f"marca privada «{m}»"))
            if SECRET_RE.search(line):
                findings.append((rel, n, "posible secreto"))
    return {"public": public, "private": [p for p in tracked if p not in public], "findings": findings}


def export(root: Path, dest: Path, result: dict, author: str | None = None) -> None:
    if result["findings"]:
        raise SystemExit("No exporto: quedan marcas privadas o secretos en lo que saldría (revisa la lista).")
    if dest.exists() and any(dest.iterdir()):
        raise SystemExit(f"{dest} ya existe y no está vacía.")
    dest.mkdir(parents=True, exist_ok=True)
    for rel in result["public"]:
        target = dest / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(root / rel, target)
    _git(dest, "init", "-q", "-b", "main")
    _exclude_private(root, dest)
    _git(dest, "add", "-A")
    env = None
    if author:                       # same author signs as committer so the public commit does not inherit another identity
        m = re.fullmatch(r"\s*(.+?)\s*<([^<>\s]+)>\s*", author)
        if not m:
            raise SystemExit('Autor inválido: usa "Nombre <correo>".')
        env = {**os.environ, "GIT_AUTHOR_NAME": m[1], "GIT_AUTHOR_EMAIL": m[2],
               "GIT_COMMITTER_NAME": m[1], "GIT_COMMITTER_EMAIL": m[2]}
    _git(dest, "commit", "-q", "-m", "Initial public snapshot", env=env)


def _exclude_private(root: Path, dest: Path) -> None:
    """Make the public checkout ignore the private files without listing them in a published file.

    `.git/info/exclude` works like `.gitignore` but is never committed, so the owner can keep the private files in
    the public working folder without exposing their names or committing them by mistake."""
    exclude = dest / ".git" / "info" / "exclude"
    exclude.parent.mkdir(parents=True, exist_ok=True)
    lines = ["# Private files kept next to the public checkout (from .publicignore in the private repository)."]
    lines += [p if p.startswith("/") or "/" in p.rstrip("/") or p.endswith("/") or "*" in p else "/" + p
              for p in ignored_patterns(root)]
    exclude.write_text("\n".join(lines) + "\n", encoding="utf-8")


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--exportar", metavar="CARPETA", help="crear la copia pública con historia nueva")
    ap.add_argument("--autor", help='autor del commit público, p. ej. "Nombre <usuario@users.noreply.github.com>"')
    a = ap.parse_args(argv)
    r = plan(ROOT)
    print(f"Saldrían {len(r['public'])} archivos; quedan fuera {len(r['private'])} (por .publicignore).")
    for rel, n, what in r["findings"]:
        print(f"  {rel}:{n}: {what}")
    if not r["findings"]:
        print("Sin marcas privadas ni secretos en lo que saldría.")
    if a.exportar:
        export(ROOT, Path(a.exportar).resolve(), r, a.autor)
        print(f"Copia pública lista en {a.exportar} (un commit, sin push).")
    return 1 if r["findings"] else 0


if __name__ == "__main__":
    sys.exit(main())
