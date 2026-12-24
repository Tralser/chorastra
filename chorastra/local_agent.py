"""Local-model agent mode over an isolated working copy (0 commercial quota, no shell).

Uses structured file blocks (<<<FILE: rel/path>>> ... <<<END>>> and <<<DELETE: rel/path>>>)
parsed strictly in Python and written only inside the isolated working copy after target and
write-scope validation. Reuses Chorastra's existing verification, diff review, and undo stack.
"""
from __future__ import annotations

import os
import re
from pathlib import Path, PurePosixPath

from . import messages
from . import context as ctx_mod
from . import workcopy
from .policy import PolicyError, is_credential_path, is_link, is_protected

_MAX_LISTED_FILES = 120           # in the message; the ones that the task names are searched among all
_SMALL_REPO_MAX_FILES = 20
_MAX_CONTEXT_CHARS = 24000
_MAX_FULL_FILE_CHARS = 6000

_FILE_BLOCK_RE = re.compile(
    r"<<<FILE:\s*(?P<path>[^\r\n>]+?)\s*>>>\r?\n(?P<content>.*?)\r?\n<<<END>>>",
    re.DOTALL,
)
_PATCH_BLOCK_RE = re.compile(
    r"<<<PATCH:\s*(?P<path>[^\r\n>]+?)\s*>>>\r?\n<<<SEARCH>>>\r?\n(?P<search>.*?)\r?\n<<<REPLACE>>>\r?\n(?P<replace>.*?)\r?\n<<<END>>>",
    re.DOTALL,
)
# The conflict-marker style that coding models already know. The path is on a line above the block.
_CONFLICT_BLOCK_RE = re.compile(
    r"^<{5,9} ?SEARCH>*[ \t]*\r?\n(?P<search>.*?)^={5,9}[ \t]*\r?\n(?P<replace>.*?)^>{5,9} ?REPLACE",
    re.DOTALL | re.MULTILINE,
)
_PATH_LINE_RE = re.compile(r"(?:<+(?:PATCH|FILE): *)?(?P<path>[\w.@/\\-]*[\w-]\.\w+|[\w.@/\\-]*/[\w.-]+|\.?[A-Za-z][\w-]*)(?:>+|:)?")
_DELETE_BLOCK_RE = re.compile(
    r"<<<DELETE:\s*(?P<path>[^\r\n>]+?)\s*>>>",
)

# Measured on eight small edits: qwen3.5:9b went from 55 % to 92 % applied with this wording and format.
LOCAL_EDIT_RULE = """Answer only with edit blocks. The files you need are shown above, and Chorastra applies your blocks \
to them, so you need no tools or file access.
To change part of a file, write its path and copy the exact current lines into SEARCH:

example.py
<<<<<<< SEARCH
total = 1
=======
total = 2
>>>>>>> REPLACE

Use a separate block for each place you change, and copy enough lines to match only once.
To create a file, leave SEARCH empty.
To delete a file, write <<<DELETE: example.py>>>
Use the relative paths listed above. After the blocks, add a summary of one or two lines."""

# Direct edits with a paid client: one call with the files attached instead of a tool loop that resends everything.
# Measured on small edits: Claude 26.7K -> 2.3K input tokens per task, Gemini 65.6K -> 14.6K, all of them correct.
DIRECT_FILE_CHARS = 30_000
DIRECT_CONTEXT_CHARS = 60_000
DIRECT_RULE = ("This call has no tools: do not run commands, read files or test anything. "
               "If the task needs a file whose contents are not shown, answer only with NEED: and its path.")

LOCAL_PLAN_RULE = (
    "Do not output edit blocks. Return a concrete plan listing files and proposed changes."
)


def list_safe_files(cwd: Path, *, limit: int = workcopy.MAX_FILES) -> list[str]:
    """List relative POSIX paths inside `cwd`, skipping ignored dirs, symlinks, and credentials."""
    root = Path(cwd).resolve()
    out: list[str] = []
    for cur_root, dirs, files in os.walk(root, followlinks=False):
        dirs[:] = sorted(d for d in dirs if d not in workcopy.IGNORE_DIRS)
        for name in sorted(files):
            if name in workcopy.IGNORE_DIRS:                # a Git worktree has a `.git` file with an absolute path
                continue
            path = Path(cur_root) / name
            if is_link(path):
                continue
            if is_credential_path(path) or is_protected(path):
                continue
            rel = path.relative_to(root).as_posix()
            out.append(rel)
            if len(out) >= limit:
                return out
    return out


def _find_named_files(task: str, listed: list[str]) -> list[str]:
    """Return safe relative paths explicitly named in `task` (exact path or unique basename)."""
    task_norm = (task or "").replace("\\", "/")
    if not task_norm or not listed:
        return []
    matched: list[str] = []
    seen: set[str] = set()
    for rel in listed:
        pat = re.compile(rf"(?<![\w./-]){re.escape(rel)}(?![\w/-])", re.IGNORECASE)
        if pat.search(task_norm) and rel not in seen:
            matched.append(rel)
            seen.add(rel)
    by_name: dict[str, list[str]] = {}
    for rel in listed:
        by_name.setdefault(rel.rsplit("/", 1)[-1], []).append(rel)
    for name, paths in by_name.items():
        if len(paths) != 1 or paths[0] in seen:
            continue
        pat = re.compile(rf"(?<![\w./-]){re.escape(name)}(?![\w/-])", re.IGNORECASE)
        if pat.search(task_norm):
            matched.append(paths[0])
            seen.add(paths[0])
    return matched


def _is_safe_regular_file(path: Path) -> bool:
    if not path.is_file() or path.is_symlink():
        return False
    if hasattr(path, "is_junction") and path.is_junction():
        return False
    return not is_credential_path(path) and not is_protected(path)


def _relevant_lines(root: Path, task: str, budget: int) -> dict[str, list[tuple[int, int]]]:
    """The lines of each file that have to do with the task, found without a model."""
    from .cli_common import find_terms
    try:
        terms = find_terms("auto", task, root, quiet=True)
    except PolicyError:                                 # nothing in the task leads to a file
        return {}
    out: dict[str, list[tuple[int, int]]] = {}
    for item in ctx_mod.select(root, terms, budget)["chosen"]:
        rel, _, lines = item["spec"].rpartition(":")
        start, end = map(int, lines.split("-"))
        out.setdefault(rel, []).append((start, end))
    return out


def _excerpt(content: str, ranges: list[tuple[int, int]], limit: int) -> str:
    """Those lines of a long file, as many ranges as fit."""
    lines, out, used = content.splitlines(), [], 0
    for start, end in ranges:
        part = f"[lines {start}-{end}]\n" + "\n".join(lines[start - 1:end])
        if used + len(part) + 1 <= limit:
            out.append(part)
            used += len(part) + 1
    return "\n".join([*out, "# ... [excerpt trimmed to save tokens]"]) if out else ""


def build_local_prompt_info(
    cwd: Path,
    task: str,
    *,
    writes: bool,
    memory_ctx: str = "",
    max_context_chars: int = _MAX_CONTEXT_CHARS,
    max_file_chars: int = _MAX_FULL_FILE_CHARS,
) -> tuple[str, list[str]]:
    """Build a compact prompt and return `(prompt, full_files)` for a local model.

    Always attaches files explicitly named in `task`. For small folders
    (`<= _SMALL_REPO_MAX_FILES` safe files), attaches all safe files that fit in
    the context budget; larger files are trimmed and excluded from `full_files`.
    """
    root = Path(cwd).resolve()
    listed = list_safe_files(root)
    named = _find_named_files(task, listed)
    is_small = len(listed) <= _SMALL_REPO_MAX_FILES
    relevant = None if is_small else _relevant_lines(root, task, max_context_chars)
    known = set(listed)
    candidates = [rel for rel in dict.fromkeys([*named, *(listed if is_small else relevant)]) if rel in known]

    chunks: list[str] = []
    full_files: list[str] = []
    used = 0
    for rel in candidates:
        fpath = root / rel
        if not _is_safe_regular_file(fpath):
            continue
        try:
            raw = fpath.read_bytes()
        except OSError:
            continue
        if b"\x00" in raw[:4096]:
            continue
        content = raw.decode("utf-8", errors="replace").replace("\r\n", "\n")
        is_full = True
        if len(content) > max_file_chars:
            is_full = False
            if relevant is None:
                relevant = _relevant_lines(root, task, max_context_chars)
            excerpt = _excerpt(content, relevant.get(rel, []), max_file_chars)
            content = excerpt or content[:max_file_chars].rstrip() + "\n# ... [file trimmed to save tokens]"
        block = f"--- {rel} ---\n{content}"
        if used + len(block) > max_context_chars and chunks:
            if rel in named:
                remaining = max_context_chars - used
                if remaining > len(f"--- {rel} ---\n") + 200:
                    trimmed_len = remaining - len(f"--- {rel} ---\n") - 60
                    block = f"--- {rel} ---\n{content[:trimmed_len].rstrip()}\n# ... [file trimmed to save tokens]"
                    chunks.append(block)
                    used += len(block)
                    continue
            continue
        chunks.append(block)
        used += len(block)
        if is_full:
            full_files.append(rel)

    excerpts_text = "\n\n".join(chunks)

    parts: list[str] = []
    if memory_ctx:
        parts.append(f"## Project memory\n{memory_ctx}")
    if listed:
        parts.append("## Working copy files\n" + "\n".join(listed[:_MAX_LISTED_FILES]))
    if excerpts_text:
        parts.append(f"## Current file contents\n{excerpts_text}")
    parts.append(f"## Task\n{task}")
    parts.append(LOCAL_EDIT_RULE if writes else LOCAL_PLAN_RULE)
    return "\n\n".join(parts), full_files


def build_direct_prompt(cwd: Path, task: str, *, writes: bool = True, memory_ctx: str = "",
                        max_chars: int | None = None) -> tuple[str, list[str]] | None:
    """Prompt and complete files for a direct edit or plan, or None when the client has to explore the folder itself.

    It needs every file the task names in full or, when it names none, a small folder shown whole, in a message that the
    client takes."""
    root = Path(cwd).resolve()
    listed = list_safe_files(root)
    wanted = _find_named_files(task, listed) or (listed if len(listed) <= _SMALL_REPO_MAX_FILES else [])
    wanted = [rel for rel in wanted if not _is_binary(root / rel)]
    if not wanted:
        return None
    prompt, full = build_local_prompt_info(root, task, writes=writes, memory_ctx=memory_ctx,
                                           max_context_chars=DIRECT_CONTEXT_CHARS, max_file_chars=DIRECT_FILE_CHARS)
    prompt += f"\n{DIRECT_RULE}"
    fits = max_chars is None or len(prompt) <= max_chars
    return (prompt, full) if fits and set(wanted) <= set(full) else None


def _is_binary(path: Path) -> bool:
    try:
        with path.open("rb") as fh:
            return b"\x00" in fh.read(4096)
    except OSError:
        return False


def _path_above(text: str) -> str:
    """Return the path written on the last line before a block, ignoring code fences and Markdown marks."""
    for line in reversed(text.splitlines()):
        clean = line.strip().strip("`*#- ")
        if not clean or (line.strip().startswith("```") and "." not in clean):       # a fence may name the file
            continue
        match = _PATH_LINE_RE.fullmatch(clean)
        return match.group("path") if match else ""
    return ""


def parse_edit_blocks(text: str) -> list[dict[str, str]]:
    """Parse structured <<<PATCH:...>>>, <<<FILE:...>>>, and <<<DELETE:...>>> blocks from model output."""
    raw = text or ""
    blocks: list[tuple[int, dict[str, str]]] = []
    for match in _PATCH_BLOCK_RE.finditer(raw):
        rel = match.group("path").strip()
        search = match.group("search").replace("\r\n", "\n")
        replace = match.group("replace").replace("\r\n", "\n")
        blocks.append((match.start(), {"op": "patch", "path": rel, "search": search, "replace": replace}))
    for match in _FILE_BLOCK_RE.finditer(raw):
        rel = match.group("path").strip()
        content = match.group("content").replace("\r\n", "\n")
        if not content.endswith("\n"):
            content += "\n"
        blocks.append((match.start(), {"op": "write", "path": rel, "content": content}))
    current = ""
    end = 0
    for match in _CONFLICT_BLOCK_RE.finditer(raw):
        current = _path_above(raw[end:match.start()]) or current
        end = match.end()
        if not current:
            continue
        search = match.group("search").replace("\r\n", "\n")
        replace = match.group("replace").replace("\r\n", "\n")
        if search.strip():
            block = {"op": "patch", "path": current, "search": search.removesuffix("\n"),
                     "replace": replace.removesuffix("\n")}
        else:                                                   # nothing to search for: the whole file
            block = {"op": "write", "path": current, "content": replace}
        blocks.append((match.start(), block))
    for match in _DELETE_BLOCK_RE.finditer(raw):
        rel = match.group("path").strip()
        blocks.append((match.start(), {"op": "delete", "path": rel}))
    blocks.sort(key=lambda pair: pair[0])
    return [b for _, b in blocks]


def _normalize_rel(rel: str) -> str:
    return PurePosixPath(str(rel).replace("\\", "/")).as_posix()


def _as_before(content: bytes, before: bytes) -> bytes:
    """Give a new content the ends of line that every line of the file had, so only what changed looks changed."""
    lines = before.count(b"\n")
    return content.replace(b"\n", b"\r\n") if lines and before.count(b"\r\n") == lines else content


def apply_edit_blocks(
    cwd: Path,
    blocks: list[dict[str, str]],
    *,
    allow: list[str] | None = None,
    deny: list[str] | None = None,
    full_files: list[str] | set[str] | None = None,
) -> dict[str, list]:
    """Validate and apply edit blocks strictly inside the isolated working copy `cwd`."""
    root = Path(cwd).resolve()
    written: list[str] = []
    deleted: list[str] = []
    blocked: list[dict[str, str]] = []
    unchanged: list[str] = []
    full_set = (
        {_normalize_rel(p) for p in full_files}
        if full_files is not None
        else None
    )
    created_now: set[str] = set()

    for block in blocks:
        op = block.get("op")
        raw_path = str(block.get("path") or "").strip()
        try:
            norm_rel, target = workcopy._validate_target(root, raw_path)
        except PolicyError as exc:
            blocked.append({"path": raw_path, "reason": str(exc)})
            continue
        if is_credential_path(target):
            blocked.append({"path": norm_rel, "reason": messages.text("edit_credential")})
            continue
        scope_hits = workcopy.check_scope([norm_rel], allow, deny)
        if scope_hits:
            blocked.append({"path": norm_rel, "reason": scope_hits[0]["reason"]})
            continue
        if op == "delete":
            if target.exists() and target.is_file():
                target.unlink()
                deleted.append(norm_rel)
        elif op == "patch":
            if not target.exists() or not target.is_file():
                blocked.append({"path": norm_rel, "reason": messages.text("edit_missing")})
                continue
            search = str(block.get("search") or "").encode("utf-8", "replace")
            replace = str(block.get("replace") or "").encode("utf-8", "replace")
            if not search:
                blocked.append({"path": norm_rel, "reason": messages.text("edit_empty")})
                continue
            before = target.read_bytes()           # as bytes: the rest of the file stays as it is in any encoding
            original = before.replace(b"\r\n", b"\n")
            count = original.count(search)
            if count == 0 and search.strip(b"\n"):          # models often add blank lines around the block
                search, replace = search.strip(b"\n"), replace.strip(b"\n")
                count = original.count(search)
            if count == 0:
                blocked.append({"path": norm_rel, "reason": messages.text("edit_not_found")})
                continue
            if count > 1:
                blocked.append({"path": norm_rel, "reason": messages.text("edit_repeated", count=count)})
                continue
            updated = original.replace(search, replace, 1)
            if updated == original:
                if norm_rel not in unchanged:
                    unchanged.append(norm_rel)
                continue
            target.write_bytes(_as_before(updated, before))
            written.append(norm_rel)
        elif op == "write":
            existed = target.exists() and target.is_file()
            if existed and full_set is not None and norm_rel not in full_set and norm_rel not in created_now:
                blocked.append({
                    "path": norm_rel,
                    "reason": messages.text("edit_not_full"),
                })
                continue
            new_bytes = str(block.get("content") or "").encode("utf-8", "replace")
            if existed:
                before = target.read_bytes()
                if before.replace(b"\r\n", b"\n") == new_bytes.replace(b"\r\n", b"\n"):
                    if norm_rel not in unchanged:
                        unchanged.append(norm_rel)
                    continue
                new_bytes = _as_before(new_bytes, before)
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(new_bytes)
            if not existed:
                created_now.add(norm_rel)
            written.append(norm_rel)
    return {"written": written, "deleted": deleted, "blocked": blocked, "unchanged": unchanged}
