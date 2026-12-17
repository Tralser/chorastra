"""Check that a change touched only comments and docstrings.

    python -B scripts/check_comments_only.py <git-ref> file.py [file.py ...]

Compares the syntax tree of each file with the version in a Git ref (for example HEAD), ignoring docstrings.
Comments never reach the tree, so any difference means the code itself changed. Exit code 1 on differences.
"""
from __future__ import annotations

import ast
import subprocess
import sys


def code_shape(source: str) -> str:
    """Dump of the syntax tree without docstrings or positions."""
    tree = ast.parse(source)
    for node in ast.walk(tree):
        if isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)) \
                and ast.get_docstring(node, clean=False) is not None:
            node.body[0].value.value = ""
    return ast.dump(tree)


def same_code(old: str, new: str) -> bool:
    return code_shape(old) == code_shape(new)


def main(argv: list[str]) -> int:
    if len(argv) < 2:
        print(__doc__)
        return 2
    ref, files, bad = argv[0], argv[1:], 0
    for path in files:
        r = subprocess.run(["git", "show", f"{ref}:{path}"], capture_output=True, text=True, encoding="utf-8",
                           stdin=subprocess.DEVNULL, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        if r.returncode:
            print(f"ERROR  {path}: {r.stderr.strip()}")
            bad += 1
            continue
        with open(path, encoding="utf-8") as f:
            ok = same_code(r.stdout, f.read())
        print(f"{'same  ' if ok else 'CHANGED'} {path}")
        bad += not ok
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
