"""Local commit limited to the set of files applied by a task."""
from __future__ import annotations

import json
import tempfile
from pathlib import Path

from . import agent, messages, project_tests, term, workcopy
from .policy import PolicyError, is_protected

AUTHORS = {"codex": ("Codex", "openai.com"), "claude": ("Claude", "anthropic.com"),
           "agy": ("Gemini", "google.com")}


def prepare(store, tid: str, cfg=None) -> tuple[Path, list[str], dict, str]:
    info = agent.info_of(store, tid, cfg)
    task, attempts = store.task(tid)
    meta = json.loads(task["meta"])
    root = Path(info["folder"]).resolve()
    paths = (meta.get("applied") or {}).get("applied") or []
    if not paths or info["mode"] != "worktree" or is_protected(root):
        raise PolicyError(messages.text("cli_commit_err_need_git"))
    if meta.get("commit"):
        raise PolicyError(messages.text("cli_commit_err_already"))
    top = workcopy._git_checked(root, "rev-parse", "--show-toplevel").stdout.strip()
    if Path(top).resolve() != root:
        raise PolicyError(messages.text("cli_commit_err_root"))
    paths = list(dict.fromkeys(workcopy._validate_target(root, path)[0] for path in paths))
    if any(any(part.casefold() == ".git" for part in Path(path).parts) for path in paths):
        raise PolicyError(messages.text("cli_commit_err_git_meta"))
    author = next((a for a in reversed(attempts) if a["status"] == "succeeded"), {})
    name, domain = AUTHORS.get(author.get("provider"), ("Chorastra", "localhost"))
    model = str(author.get("model") or "").split("\n", 1)[0].strip().replace("<", "").replace(">", "").replace("\r", "")
    if model and model.casefold() != name.casefold():
        name += f" ({model})"
    return root, paths, meta, f"Co-Authored-By: {name} <noreply@{domain}>"


def details(root: Path, paths: list[str], meta: dict, *, tid: str = "", cfg=None, theme: term.Theme | None = None) -> str:
    th = term.current() if theme is None else theme
    branch = workcopy._git_checked(root, "branch", "--show-current").stdout.strip()
    result = project_tests.status(meta, "real")
    tests = (messages.text("cli_commit_tests_none", cfg) if result is None
             else messages.text("cli_commit_tests_ok", cfg) if result["rc"] == 0
             else messages.text("cli_commit_tests_fail", cfg))
    status = workcopy._git_checked(root, "status", "--porcelain=v1", "--no-renames", "-z").stdout.split("\x00")
    other = [row for row in status if row and row[3:] not in paths]
    lines = [
        th.header(messages.text("cli_commit_title", cfg), tid),
        "",
        *th.wrap_item(th.icon("local"), "", messages.text("cli_commit_branch", cfg, branch=branch or messages.text("cli_commit_detached", cfg)), name_width=0, detail_color="cyan"),
        *th.wrap_item(th.icon("local") if result and result["rc"] == 0 else th.icon("warn"), "", messages.text("cli_commit_tests", cfg, tests=tests), name_width=0, detail_color="cyan" if result and result["rc"] == 0 else "warn"),
        "",
        th.section(messages.text("cli_commit_files", cfg)),
    ]
    for path in paths:
        lines.extend(th.wrap_item(th.icon("local"), "", path, name_width=0, detail_color="cream"))
    if other:
        lines.append("")
        lines.extend(th.wrap(messages.text("cli_commit_other_changes", cfg, count=len(other)), indent=2, color="muted"))
    if tid:
        lines.extend(["", *th.summary_lines(messages.text("cli_commit_confirm_hint", cfg, task=tid), color="cream")])
    return "\n".join(lines)


def commit(store, tid: str, message: str | None, confirmed: bool, cfg=None) -> str:
    root, paths, meta, trailer = prepare(store, tid, cfg)
    if not confirmed:
        return details(root, paths, meta, tid=tid, cfg=cfg)
    if not isinstance(message, str) or not message.strip() or len(message) > 4000 or "\x00" in message:
        raise PolicyError(messages.text("cli_commit_err_message"))
    if any(line.lstrip().lower().startswith("co-authored-by:") for line in message.splitlines()):
        raise PolicyError(messages.text("cli_commit_err_coauthor"))
    git = workcopy._git_checked
    staged = git(root, "--literal-pathspecs", "diff", "--cached", "--name-only", "-z", "--", *paths).stdout
    if staged:
        raise PolicyError(messages.text("cli_commit_err_staged"))
    git(root, "--literal-pathspecs", "add", "--", *paths)
    try:
        with tempfile.TemporaryDirectory(prefix="chorastra-hooks-") as hooks:
            git(root, "--literal-pathspecs", "-c", f"core.hooksPath={hooks}", "commit", "--only",
                "-m", message.strip(), "-m", trailer, "--", *paths)
    except Exception:
        git(root, "--literal-pathspecs", "reset", "-q", "HEAD", "--", *paths)
        raise
    sha = git(root, "rev-parse", "HEAD").stdout.strip()
    store.set_meta(tid, "agent.commit", commit={"sha": sha, "archivos": paths})
    return messages.text("cli_commit_saved", sha=sha[:12])


def command(args) -> int:
    from .cli import ctx
    _, store, cfg = ctx()
    try:
        out = commit(store, args.task, args.mensaje, args.si, cfg=cfg)
        if args.si:
            th = term.current()
            print("\n".join([th.header(messages.text("cli_commit_title", cfg), args.task), "", *th.summary_lines(out, color="cyan")]))
        else:
            print(out)
    except (RuntimeError, OSError) as exc:
        raise PolicyError(str(exc)) from exc
    return 0


def register(subparsers, labels: dict[str, str] | None = None) -> None:
    import argparse
    if labels is None:
        labels = messages.catalog(messages.installation_language())
    parser = subparsers.add_parser("commit-task", help=labels["cli_help_commit_task"])
    parser.add_argument("task", metavar="TASK", help=labels["cli_help_common_task"])
    parser.add_argument("--message", dest="mensaje", metavar="MESSAGE", help=labels["cli_help_commit_message"])
    parser.add_argument("--mensaje", dest="mensaje", help=argparse.SUPPRESS)
    parser.add_argument("--yes", dest="si", action="store_true", help=labels["cli_help_commit_yes"])
    parser.add_argument("--si", dest="si", action="store_true", help=argparse.SUPPRESS)
    parser.set_defaults(fn=command)
