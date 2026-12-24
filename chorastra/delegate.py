"""Bounded delegation of an edit to a model (designed for local Qwen).

Flow: verify Git base -> isolated worktree on base -> extract only the target function (ast) ->
request the full corrected function -> replace -> run tests -> record diff. On failure,
retries with the exact error up to `max_attempts`. Never merges into the user's branch.
"""
from __future__ import annotations

import ast
import io
import os
import re
import shlex
import subprocess
import time
from pathlib import Path

from .adapters import git_exe
from . import adapters, messages, project_tests
from .bundle import contains_secret
from .policy import PolicyError, is_credential_path, prompt_sha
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
    raise LookupError(messages.text("err_delegate_function", name=name))


def _lines(text: str) -> list[str]:
    """The lines as Python counts them in its code: other characters that break a line, such as a form feed, do not."""
    return io.StringIO(text).readlines()


def _read(path: Path) -> tuple[str, str]:
    """The text of a file with plain line ends, and the line end that it has."""
    raw = path.read_bytes().decode("utf-8")
    return raw.replace("\r\n", "\n").replace("\r", "\n"), "\r\n" if "\r\n" in raw else "\n"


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
        "Small editing task. Return ONLY the complete corrected function in a ```python block.",
        "Keep its name and signature. Add no imports or other functions. No explanation.",
        f"Goal: {instruction}",
        f"File: {rel}",
        "Current function:", f"```python\n{func_src}\n```",
    ]
    if test_hint:
        parts += ["Tests that must pass (excerpt):", f"```python\n{test_hint}\n```"]
    if previous_error:
        parts += ["Your previous attempt failed with this test output (tail only):",
                  f"```\n{previous_error[-1500:]}\n```"]
    return "\n".join(parts)


def delegate(store: Store, adapter, repo: Path, rel: str, func: str, instruction: str, test_cmd: str,
             runs_dir: Path, base: str | None = None, test_hint: str = "", max_attempts=2, model=None,
             timeout_s=600, effort=None):
    repo = repo.resolve()
    norm_rel, target = _validate_target(repo, rel)
    if is_credential_path(target):
        raise PolicyError(messages.text("sec_credential_file_rejected", name=target.name))
    parse_test_command(test_cmd)
    tracked = git(repo, "--literal-pathspecs", "ls-files", "-s", "--", norm_rel)
    if not tracked:
        raise PolicyError(messages.text("sec_delegate_untracked", path=norm_rel))
    if tracked.split()[0] in ("120000", "160000"):
        raise PolicyError(messages.text("sec_symlink_rejected", path=norm_rel))
    head = git(repo, "rev-parse", "HEAD")
    if base and not head.startswith(base):
        raise RuntimeError(messages.text("err_delegate_base", base=base, head=head[:12]))
    if git(repo, "status", "--porcelain"):
        raise RuntimeError(messages.text("err_delegate_dirty"))
    original, line_end = _read(target)                  # nothing is pending, so the copy will have the same
    try:
        a, b = find_function(original, func)
    except SyntaxError as e:
        raise PolicyError(f"{norm_rel}: SyntaxError: {e}") from e
    lines = _lines(original)
    func_src = "".join(lines[a - 1:b]).rstrip("\n")
    if adapter.commercial and contains_secret(f"{func_src}\n{test_hint}"):
        raise PolicyError(messages.text("sec_secret_content_rejected", name=target.name))
    tid, _ = store.create_task("delegate", f"{norm_rel}:{func} — {instruction}", [],
                               meta={"repo": str(repo), "base": head, "file": norm_rel, "function": func,
                                     "tests": test_cmd, "provider": adapter.name})
    wt = runs_dir.parent / "worktrees" / tid
    try:
        git(repo, "worktree", "add", "--detach", str(wt), head)
    except RuntimeError as e:
        store.set_task_status(tid, "failed", reason=str(e))
        raise
    norm_rel, target = _validate_target(wt.resolve(), norm_rel)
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
            store.set_task_status(tid, "failed", reason=f"attempt {n}: {att['status']}", worktree=str(wt))
            return tid
        m = CODE_BLOCK.search(att["output"] or "")
        candidate = (m.group(1) if m else att["output"] or "").strip("\n")
        wrong = "The answer was not exactly one definition of the requested function."
        try:
            tree = ast.parse(candidate)
            ok_shape = (len(tree.body) == 1 and isinstance(tree.body[0], (ast.FunctionDef, ast.AsyncFunctionDef))
                        and tree.body[0].name == func)
        except SyntaxError as e:
            ok_shape, wrong = False, f"SyntaxError: {e}"
        if not ok_shape:
            error = wrong
            continue
        indent = re.match(r"\s*", lines[a - 1]).group(0)
        new_block = "".join(indent + ln if ln.strip() else ln for ln in _lines(candidate))
        target.write_text("".join(lines[:a - 1]) + new_block.rstrip("\n") + "\n" + "".join(lines[b:]),
                          encoding="utf-8", newline=line_end)
        passed, out = run_tests(wt, test_cmd)
        if passed:
            diff = git(wt, "diff", "--no-ext-diff", "--no-color")
            store.set_task_status(tid, "completed", worktree=str(wt), attempts=n, diff=diff,
                                  seconds=round(time.time() - t0, 1), integrated=False)
            return tid
        error = out
        target.write_text(original, encoding="utf-8", newline=line_end)  # each attempt starts from the base, not from the previous failure
    store.set_task_status(tid, "needs_review", worktree=str(wt), reason="tests not passed", last_error=error[-2000:])
    return tid
