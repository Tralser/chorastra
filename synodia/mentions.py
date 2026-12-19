"""Deterministic local context mentions (`@diff`, `@staged`, `@file`, `@map`).

All resolution runs strictly locally with zero tokens, respects `workcopy._validate_target`,
`policy.is_credential_path`, `policy.is_protected`, and `bundle.contains_secret`, and never
truncates context silently.
"""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

from .adapters import git_exe
from . import messages
from .policy import MAX_FILE_BYTES, PolicyError, is_credential_path, is_protected

MENTION_RE = re.compile(r"(?:(?<=^)|(?<=\s))@(diff|staged|map|file)(?::([^\s,;()\[\]{}\"']+))?")
_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)
_RANGE_RE = re.compile(r"^(.+):(\d+)-(\d+)$")
_EXCLUDED_DIR_PARTS = frozenset({".git", ".state", "node_modules", "__pycache__"})


def parse_mentions(text: str) -> list[dict]:
    """Extract unique `@diff`, `@staged`, `@file:...`, and `@map[:...]` mentions in order."""
    if not text:
        return []
    seen: set[str] = set()
    found: list[dict] = []
    for m in MENTION_RE.finditer(text):
        kind = m.group(1)
        arg = m.group(2)
        if kind in ("diff", "staged") and arg is not None:
            continue
        if kind == "file" and not arg:
            continue
        raw = m.group(0)
        if raw in seen:
            continue
        seen.add(raw)
        found.append({"raw": raw, "kind": kind, "arg": arg})
    return found


def _run_git(repo: Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [git_exe(), "-C", str(repo), "--no-pager", *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        stdin=subprocess.DEVNULL,
        creationflags=_NO_WINDOW,
        timeout=15,
    )


def _check_secret(text: str, raw: str, cfg) -> str | None:
    from .bundle import contains_secret
    if text and contains_secret(text):
        return messages.text("mention_err_secret", cfg, raw=raw)
    return None


def _resolve_diff(repo: Path, kind: str, raw: str, cfg) -> tuple[str, str | None]:
    args = ["diff", "--staged", "--no-color"] if kind == "staged" else ["diff", "--no-color"]
    try:
        res = _run_git(repo, *args)
    except (OSError, subprocess.SubprocessError):
        return "", messages.text("mention_err_git", cfg, raw=raw)
    if res.returncode != 0:
        return "", messages.text("mention_err_git", cfg, raw=raw)
    body = res.stdout.strip()
    if not body:
        return "", None
    sec_err = _check_secret(body, raw, cfg)
    if sec_err:
        return "", sec_err
    header = f"--- {raw} ---"
    return f"{header}\n{body}", None


def _resolve_map(repo: Path, arg: str | None, raw: str, cfg) -> tuple[str, str | None]:
    from .structure import build_map
    from .workcopy import _check_no_symlink_components, _validate_target

    repo_res = repo.resolve()
    target = repo_res
    if arg:
        norm, target = _validate_target(repo_res, arg)
        _check_no_symlink_components(repo_res, norm)
        if not target.is_dir():
            return "", f"{raw}: {target.name}"
    if is_protected(target):
        return "", f"{raw}: protected"
    try:
        text = build_map(target).strip()
    except (OSError, subprocess.SubprocessError):
        return "", messages.text("mention_err_git", cfg, raw=raw)
    return (f"--- {raw} ---\n{text}" if text else ""), None


def _resolve_file(repo: Path, arg: str, raw: str, cfg) -> tuple[str, str | None, str | None]:
    from .workcopy import _validate_target

    repo_res = repo.resolve()
    path_part = arg
    rng: tuple[int, int] | None = None
    rm = _RANGE_RE.match(arg)
    if rm:
        path_part = rm.group(1)
        rng = (int(rm.group(2)), int(rm.group(3)))
    norm_rel, target = _validate_target(repo_res, path_part)
    if is_credential_path(target):
        return "", None, messages.text("sec_credential_file_rejected", cfg, name=target.name)
    if not target.is_file():
        return "", None, f"{raw}: missing"
    if target.stat().st_size > MAX_FILE_BYTES:
        return "", None, f"{raw}: exceeds {MAX_FILE_BYTES} bytes"
    data = target.read_bytes()
    sha = hashlib.sha256(data).hexdigest()[:16]
    try:
        lines = data.decode("utf-8").splitlines()
    except UnicodeDecodeError:
        return "", None, f"{raw}: not UTF-8"
    a, b = rng if rng else (1, max(len(lines), 1))
    if rng and not (1 <= a <= b <= max(len(lines), 1)):
        return "", None, messages.text("mention_err_range", cfg, raw=raw)
    body = "\n".join(lines[a - 1 : b]) if lines else ""
    sec_err = _check_secret(body, raw, cfg)
    if sec_err:
        return "", None, sec_err
    header = f"--- {norm_rel} (lines {a}-{b}, sha256:{sha}) ---"
    return f"{header}\n{body}", norm_rel, None


def resolve_mentions(
    text: str,
    repo: Path | None,
    budget: int,
    cfg=None,
    *,
    strict: bool = False,
) -> dict:
    """Resolve `@diff`, `@staged`, `@file`, and `@map` mentions locally with zero tokens.

    With `strict=True` (used by CLI execution), errors or budget overflow raise `PolicyError`.
    With `strict=False` (used by live preview), errors are reported per item so the UI stays responsive.
    """
    parsed = parse_mentions(text)
    if not parsed:
        return {"items": [], "text": "", "total_chars": 0, "total_tokens": 0}

    repo_ok = repo is not None and Path(repo).is_dir() and not is_protected(Path(repo).resolve())
    repo_p = Path(repo).resolve() if repo_ok else None

    items: list[dict] = []
    blocks: list[str] = []
    total_chars = 0

    for entry in parsed:
        raw = entry["raw"]
        kind = entry["kind"]
        arg = entry["arg"]
        rel_path: str | None = None
        block = ""
        err: str | None = None
        if not repo_ok or repo_p is None:
            err = messages.text("mention_err_no_repo", cfg, raw=raw)
        else:
            try:
                if kind in ("diff", "staged"):
                    block, err = _resolve_diff(repo_p, kind, raw, cfg)
                elif kind == "map":
                    block, err = _resolve_map(repo_p, arg, raw, cfg)
                else:
                    block, rel_path, err = _resolve_file(repo_p, arg, raw, cfg)
            except PolicyError as exc:
                err = str(exc)
        if err and strict:
            raise PolicyError(err)
        chars = len(block)
        total_chars += chars
        if block:
            blocks.append(block)
        items.append({
            "raw": raw,
            "kind": kind,
            "path": rel_path,
            "chars": chars,
            "tokens": chars // 4,
            "empty": not block and not err,
            "error": err,
        })

    if total_chars > budget and strict:
        raise PolicyError(messages.text("mention_err_budget", cfg, budget=budget))

    joined = "\n\n".join(blocks)
    return {
        "items": items,
        "text": joined,
        "total_chars": len(joined),
        "total_tokens": len(joined) // 4,
        "over_budget": total_chars > budget,
    }


def list_mention_candidates(repo: Path | None, query: str = "", cfg=None, *, limit: int = 15) -> list[dict]:
    """Return autocomplete candidates for `@diff`, `@staged`, `@map`, and tracked `@file:` paths."""
    q = (query or "").strip().lstrip("@").lower()
    base = [
        {"value": "@diff", "kind": "diff", "label": "@diff", "desc": messages.text("mention_desc_diff", cfg)},
        {"value": "@staged", "kind": "staged", "label": "@staged", "desc": messages.text("mention_desc_staged", cfg)},
        {"value": "@map", "kind": "map", "label": "@map", "desc": messages.text("mention_desc_map", cfg)},
    ]
    out = [item for item in base if not q or q in item["value"].lower() or item["kind"].startswith(q)]

    want_files = (not q) or q.startswith("file") or ("/" in q) or ("." in q) or len(out) < limit
    if not want_files or repo is None or not Path(repo).is_dir():
        return out[:limit]

    repo_res = Path(repo).resolve()
    if is_protected(repo_res):
        return out[:limit]

    file_q = q[5:] if q.startswith("file:") else ("" if q == "file" else q)
    try:
        res = _run_git(repo_res, "ls-files")
    except (OSError, subprocess.SubprocessError):
        return out[:limit]
    if res.returncode != 0:
        return out[:limit]

    file_desc = messages.text("mention_desc_file", cfg)
    for rel in res.stdout.splitlines():
        if len(out) >= limit:
            break
        rel = rel.strip()
        if not rel or (file_q and file_q not in rel.lower()):
            continue
        parts = Path(rel).parts
        if any(part.rstrip(" .").casefold() in _EXCLUDED_DIR_PARTS for part in parts):
            continue
        full = repo_res / rel
        if full.is_symlink() or is_protected(full) or is_credential_path(full):
            continue
        out.append({
            "value": f"@file:{rel}",
            "kind": "file",
            "label": f"@file:{rel}",
            "desc": file_desc,
        })
    return out[:limit]
