"""Bounded delegation of an edit to a model (designed for local Qwen).

Flow: verify Git base -> isolated worktree on base -> extract only the target function (ast) ->
request the full corrected function -> replace -> run tests -> record diff. On failure,
retries with the exact error up to `max_attempts`. Never merges into the user's branch.
"""
from __future__ import annotations

import ast
import os
import re
import shlex
import subprocess
import time
from pathlib import Path

from .adapters import git_exe
from . import adapters, messages, project_tests
from .policy import PolicyError, prompt_sha
from .runner import run_attempt
from .store import Store
from .workcopy import _validate_target

CODE_BLOCK = re.compile(r"```(?:python)?\s*\n(.*?)```", re.S)


def git(cwd, *args, check=True):
    r = subprocess.run([git_exe(), "-C", str(cwd), *args], capture_output=True, text=True, encoding="utf-8")
    if check and r.returncode:
        raise RuntimeError(f"git {' '.join(args)}: {r.stderr.strip()}")
    return r.stdout.strip()


def find_function(source: str, name: str):
    for node in ast.walk(ast.parse(source)):
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and node.name == name:
            start = min([d.lineno for d in node.decorator_list] + [node.lineno])
            return start, node.end_lineno
    raise LookupError(f"Función {name} no encontrada")


_SHELL_EXECUTABLES = frozenset({
    "cmd", "powershell", "pwsh", "bash", "sh", "zsh", "dash", "ksh",
    "fish", "wsl", "mshta", "rundll32", "cscript", "wscript",
})


def parse_test_command(command: str | list[str], timeout: int = 300) -> list[str]:
    """Parse and validate a delegation test command, rejecting shell shims."""
    if isinstance(command, list):
        argv = list(command)
    elif isinstance(command, str):
        try:
            raw_tokens = shlex.split(command, posix=(os.name != "nt"))
        except ValueError as e:
            raise PolicyError(messages.text("sec_delegate_test_cmd_invalid", reason=str(e))) from e
        argv = [
            tok[1:-1] if len(tok) >= 2 and tok[0] == tok[-1] and tok[0] in ("'", '"') else tok
            for tok in raw_tokens
        ]
    else:
        raise PolicyError(messages.text("sec_delegate_test_cmd_invalid", reason="expected string or list"))
    try:
        project_tests.validate(argv, int(timeout))
    except (TypeError, ValueError) as e:
        raise PolicyError(messages.text("sec_delegate_test_cmd_invalid", reason=str(e))) from e
    exe = argv[0]
    exe_stem = Path(exe).name.lower()
    for ext in (".exe", ".cmd", ".bat", ".com"):
        if exe_stem.endswith(ext):
            exe_stem = exe_stem[: -len(ext)]
            break
    if exe_stem in _SHELL_EXECUTABLES:
        raise PolicyError(messages.text("sec_delegate_test_cmd_invalid", reason=f"shell executable rejected: {exe}"))
    if exe.lower() != "python":
        try:
            adapters.native_exe(exe)
        except ValueError as e:
            raise PolicyError(messages.text("sec_delegate_test_cmd_invalid", reason=str(e))) from e
    return argv


def run_tests(cwd, command, timeout=300):
    argv = parse_test_command(command, timeout)
    res = project_tests.run(argv, Path(cwd), int(timeout))
    return res["rc"] == 0, res["salida"]


def build_prompt(instruction, rel, func_src, test_hint, previous_error=None):
    parts = [
        "Tarea de edición acotada. Devuelve SOLO la función completa corregida en un bloque ```python.",
        "No cambies su nombre ni su firma. No añadas imports ni otras funciones. Sin explicación.",
        f"Objetivo: {instruction}",
        f"Archivo: {rel}",
        "Función actual:", f"```python\n{func_src}\n```",
    ]
    if test_hint:
        parts += ["Pruebas que deben pasar (extracto):", f"```python\n{test_hint}\n```"]
    if previous_error:
        parts += ["Tu intento anterior falló con este resultado de pruebas (recortado al final):",
                  f"```\n{previous_error[-1500:]}\n```"]
    return "\n".join(parts)


def delegate(store: Store, adapter, repo: Path, rel: str, func: str, instruction: str, test_cmd: str,
             runs_dir: Path, base: str | None = None, test_hint: str = "", max_attempts=2, model=None,
             timeout_s=600, effort=None):
    repo = repo.resolve()
    norm_rel, _ = _validate_target(repo, rel)
    parse_test_command(test_cmd)
    tracked = git(repo, "--literal-pathspecs", "ls-files", "-s", "--", norm_rel)
    if not tracked:
        raise PolicyError(messages.text("sec_delegate_untracked", path=norm_rel))
    if tracked.split()[0] in ("120000", "160000"):
        raise PolicyError(messages.text("sec_symlink_rejected", path=norm_rel))
    head = git(repo, "rev-parse", "HEAD")
    if base and not head.startswith(base):
        raise RuntimeError(f"La base declarada {base} no coincide con HEAD {head[:12]}: no se escribe.")
    if git(repo, "status", "--porcelain"):
        raise RuntimeError("El repo tiene cambios sin commit: no se delega sobre una base ambigua.")
    tid, _ = store.create_task("delegate", f"{norm_rel}:{func} — {instruction}", [],
                               meta={"repo": str(repo), "base": head, "file": norm_rel, "function": func,
                                     "tests": test_cmd, "provider": adapter.name})
    wt = runs_dir.parent / "worktrees" / tid
    git(repo, "worktree", "add", "--detach", str(wt), head)
    norm_rel, target = _validate_target(wt.resolve(), norm_rel)
    original = target.read_text(encoding="utf-8")
    a, b = find_function(original, func)
    lines = original.splitlines(keepends=True)
    func_src = "".join(lines[a - 1:b]).rstrip("\n")
    error = None
    t0 = time.time()
    for n in range(1, max_attempts + 1):
        prompt = build_prompt(instruction, rel, func_src, test_hint, error)
        aid = store.add_attempt(tid, adapter.name, model, adapter.simulated, prompt_sha(prompt), len(prompt))
        run_attempt(store, tid, aid, adapter, prompt, model, runs_dir / aid, timeout_s,
                    opts={"effort": effort} if effort else None)
        _, atts = store.task(tid)
        att = next(x for x in atts if x["id"] == aid)
        if att["status"] != "succeeded":
            store.set_task_status(tid, "failed", reason=f"intento {n}: {att['status']}", worktree=str(wt))
            return tid
        m = CODE_BLOCK.search(att["output"] or "")
        candidate = (m.group(1) if m else att["output"] or "").strip("\n")
        try:
            tree = ast.parse(candidate)
            ok_shape = (len(tree.body) == 1 and isinstance(tree.body[0], (ast.FunctionDef, ast.AsyncFunctionDef))
                        and tree.body[0].name == func)
        except SyntaxError as e:
            ok_shape, error = False, f"SyntaxError: {e}"
        if not ok_shape:
            error = error or "La respuesta no era exactamente una definición de la función pedida."
            continue
        indent = re.match(r"\s*", lines[a - 1]).group(0)
        new_block = "".join(indent + ln if ln.strip() else ln for ln in candidate.splitlines(keepends=True))
        target.write_text("".join(lines[:a - 1]) + new_block.rstrip("\n") + "\n" + "".join(lines[b:]),
                          encoding="utf-8")
        passed, out = run_tests(wt, test_cmd)
        if passed:
            diff = git(wt, "diff")
            store.set_task_status(tid, "completed", worktree=str(wt), attempts=n, diff=diff,
                                  seconds=round(time.time() - t0, 1), integrated=False)
            return tid
        error = out
        target.write_text(original, encoding="utf-8")  # each attempt starts from the base, not from the previous failure
    store.set_task_status(tid, "needs_review", worktree=str(wt), reason="pruebas no superadas", last_error=error[-2000:])
    return tid
