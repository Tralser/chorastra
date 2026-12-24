"""Working copy of an agent and review of its changes. Local git and Python only: 0 tokens.

Git worktree if the folder is a repository; otherwise, a copy with its own base commit. Applying to the real folder
does not use `git apply` (it fails with core.autocrlf and CRLF files): each file is reconstructed from the base and
its line ending is preserved; if the original changed since the base, that file is not touched.
"""
from __future__ import annotations

import fnmatch
import hashlib
import json
import os
import re
import secrets
import shutil
import stat
import subprocess
import sys
import time
from pathlib import Path, PurePosixPath, PureWindowsPath

from . import messages
from .policy import (PolicyError, atomic_write_bytes, atomic_write_text, crosses_link, harden_posix, is_link,
                     is_protected, state_home)

IGNORE_DIRS = frozenset({
    ".git", ".state", "node_modules", "__pycache__", ".venv", "venv", "dist", "build",
})
MAX_FILES = 5000
MAX_BYTES = 100 * 1024 * 1024
_HUNK_RE = re.compile(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$")
_SAFE_ID_RE = re.compile(r"^[A-Za-z0-9._-]{1,64}$")
_HEX64_RE = re.compile(r"^[0-9a-f]{64}$")


def _run_git(cwd: Path, *args: str, text: bool = True) -> subprocess.CompletedProcess:
    from .adapters import git_exe
    kwargs: dict = {
        "cwd": cwd,
        "check": False,
    }
    if text:
        kwargs.update(text=True, encoding="utf-8", errors="replace")
    return subprocess.run([git_exe(), *args], capture_output=True, **kwargs)


def _git_checked(cwd: Path, *args: str, text: bool = True) -> subprocess.CompletedProcess:
    for pause in (0.05, 0.1, 0.25, 0.5, 1, 2, 0):
        res = _run_git(cwd, *args, text=text)
        err = res.stderr if isinstance(res.stderr, str) else res.stderr.decode("utf-8", errors="replace")
        if res.returncode == 0 or "index.lock" not in err:
            break
        time.sleep(pause)            # another Git command is using the same copy: wait for its turn
    if res.returncode != 0:
        raise RuntimeError(messages.text("err_git", command=' '.join(args), code=res.returncode, detail=err.strip()))
    return res


def _parse_dirty(status_out: str) -> list[str]:
    dirty: list[str] = []
    for line in status_out.splitlines():
        if len(line) <= 3:
            continue
        path = line[3:]
        if " -> " in path:
            path = path.split(" -> ", 1)[1]
        dirty.append(path.strip('"'))
    return dirty


def _scan_non_git(folder: Path) -> tuple[list[Path], list[Path]]:
    """Walks the folder without copying and checks file count and size limits."""
    dirs_to_make: list[Path] = []
    files_to_copy: list[Path] = []
    total_bytes = 0
    for root, dirs, files in os.walk(folder, followlinks=False):
        dirs[:] = sorted(d for d in dirs if d not in IGNORE_DIRS)
        rel_root = Path(root).relative_to(folder)
        if rel_root != Path("."):
            dirs_to_make.append(rel_root)
        for name in sorted(files):
            src = Path(root) / name
            try:
                st = src.lstat()
            except OSError:
                continue
            if stat.S_ISLNK(st.st_mode):
                continue
            total_bytes += st.st_size
            files_to_copy.append(rel_root / name)
            if len(files_to_copy) > MAX_FILES:
                raise PolicyError(messages.text("err_folder_files", limit=MAX_FILES))
            if total_bytes > MAX_BYTES:
                raise PolicyError(messages.text("err_folder_size", limit=MAX_BYTES // (1024 * 1024)))
    return dirs_to_make, files_to_copy


def _copy_files(folder: Path, work: Path, dirs_to_make: list[Path], files_to_copy: list[Path]) -> None:
    work.mkdir(parents=True, exist_ok=True)
    for rel_dir in dirs_to_make:
        (work / rel_dir).mkdir(parents=True, exist_ok=True)
    for rel_file in files_to_copy:
        dst = work / rel_file
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(folder / rel_file, dst)


def prepare(folder: Path, home: Path, wid: str) -> dict:
    """Prepares a Git worktree or an isolated copy with a base commit for the agent."""
    folder_p = Path(folder)
    if not folder_p.exists() or not folder_p.is_dir():
        raise PolicyError(messages.text("err_folder", path=folder))
    folder_res = folder_p.resolve()
    home_res = Path(home).resolve()
    if is_protected(folder_p) or is_protected(folder_res):
        raise PolicyError(messages.text("err_folder_policy", path=folder))
    if folder_res.is_relative_to(home_res):
        raise PolicyError(messages.text("err_folder_in_home", data_folder=home_res, path=folder))

    work_root = (home_res / "work").resolve()
    work = (work_root / wid).resolve()
    if not work.is_relative_to(work_root) or work == work_root:
        raise PolicyError(messages.text("err_copy_id", id=wid))
    work_root.mkdir(parents=True, exist_ok=True)

    probe = _run_git(folder_res, "rev-parse", "--show-toplevel")
    if probe.returncode == 0 and probe.stdout.strip():
        top = Path(probe.stdout.strip()).resolve()
        if is_protected(top):
            raise PolicyError(messages.text("err_repo_protected", path=top))
        rel_p = folder_res.relative_to(top)
        rel = "" if rel_p == Path(".") else rel_p.as_posix()
        if _run_git(top, "rev-parse", "--verify", "-q", "HEAD").returncode != 0:
            raise PolicyError(messages.text("err_repo_no_commits", path=top))
        _git_checked(top, "worktree", "add", "--detach", str(work), "HEAD")
        base = _git_checked(top, "rev-parse", "HEAD").stdout.strip()
        status = _git_checked(top, "-c", "core.quotepath=false", "status", "--porcelain").stdout
        dirty = _parse_dirty(status)
        cwd = (work / rel) if rel else work
        return {
            "work": str(work),
            "cwd": str(cwd),
            "folder": str(top),
            "rel": rel,
            "mode": "worktree",
            "base": base,
            "dirty": dirty,
        }

    dirs_to_make, files_to_copy = _scan_non_git(folder_res)
    _copy_files(folder_res, work, dirs_to_make, files_to_copy)
    _git_checked(work, "init", "-q")
    _git_checked(work, "add", "-A")
    _git_checked(
        work,
        "-c", "user.name=chorastra",
        "-c", "user.email=chorastra@localhost",
        "-c", "commit.gpgsign=false",
        "commit", "-q", "-m", "base", "--allow-empty",
    )
    base = _git_checked(work, "rev-parse", "HEAD").stdout.strip()
    return {
        "work": str(work),
        "cwd": str(work),
        "folder": str(folder_res),
        "rel": "",
        "mode": "copy",
        "base": base,
        "dirty": [],
    }


_ESCAPES = {"a": "\a", "b": "\b", "t": "\t", "n": "\n", "v": "\v", "f": "\f", "r": "\r"}


def _plain_name(text: str) -> str:
    """A name as it is on disk: git ends the ones with spaces with a tab and quotes the ones with odd characters."""
    text = text.removesuffix("\t")
    if len(text) < 2 or not (text.startswith('"') and text.endswith('"')):
        return text
    return re.sub(r"\\([0-7]{3}|.)", lambda m: chr(int(m[1], 8)) if len(m[1]) == 3 else _ESCAPES.get(m[1], m[1]), text[1:-1])


def _path_from_diff_header(line: str) -> str:
    """Without renames both halves name the same file."""
    rest = line[len("diff --git "):]
    return _plain_name(rest[len(rest) // 2 + 1:]).removeprefix("b/")


def _parse_diff(diff_text: str) -> list[dict]:
    files: list[dict] = []
    cur: dict | None = None
    cur_hunk: dict | None = None

    for line in diff_text.split("\n"):        # not splitlines(): it would split on \x0c, \r, or \u2028 inside content
        if line.startswith("diff --git "):
            cur = {
                "path": _path_from_diff_header(line),
                "status": "modified",
                "binary": False,
                "symlink": False,
                "plus": 0,
                "minus": 0,
                "hunks": [],
            }
            files.append(cur)
            cur_hunk = None
            continue
        if cur is None:
            continue
        if line.startswith("new file mode "):
            cur["status"] = "added"
            if line.split()[-1] == "120000":
                cur["symlink"] = True
        elif line.startswith("deleted file mode "):
            cur["status"] = "deleted"
            if line.split()[-1] == "120000":
                cur["symlink"] = True
        elif line.startswith(("old mode ", "new mode ")) and line.split()[-1] == "120000":
            cur["symlink"] = True
        elif line.startswith("index ") and line.endswith(" 120000"):
            cur["symlink"] = True
        elif line.startswith("Binary files ") and line.endswith(" differ"):
            cur["binary"] = True
            if line.startswith("Binary files /dev/null and "):
                cur["status"] = "added"
            elif " and /dev/null differ" in line:
                cur["status"] = "deleted"
        elif line == "GIT binary patch":
            cur["binary"] = True
        elif cur_hunk is None and line.startswith("--- "):
            p = _plain_name(line[4:])
            if p == "/dev/null":
                cur["status"] = "added"
            elif p.startswith("a/") and cur["status"] == "deleted":
                cur["path"] = p[2:]
        elif cur_hunk is None and line.startswith("+++ "):
            p = _plain_name(line[4:])
            if p == "/dev/null":
                cur["status"] = "deleted"
            elif p.startswith("b/"):
                cur["path"] = p[2:]
        elif line.startswith("@@ "):
            m = _HUNK_RE.match(line)
            if m:
                cur_hunk = {
                    "id": len(cur["hunks"]),
                    "old_start": int(m.group(1)),
                    "old_count": int(m.group(2)) if m.group(2) is not None else 1,
                    "new_start": int(m.group(3)),
                    "new_count": int(m.group(4)) if m.group(4) is not None else 1,
                    "header": line,
                    "lines": [],
                }
                cur["hunks"].append(cur_hunk)
        elif cur_hunk is not None:
            if line.startswith("+"):
                cur_hunk["lines"].append(["+", line[1:]])
                cur["plus"] += 1
            elif line.startswith("-"):
                cur_hunk["lines"].append(["-", line[1:]])
                cur["minus"] += 1
            elif line.startswith(" "):
                cur_hunk["lines"].append([" ", line[1:]])
            elif line.startswith("\\"):
                cur_hunk["lines"].append(["\\", line])

    files.sort(key=lambda item: item["path"])
    return files


def _raw_diff(info: dict) -> bytes:
    work = Path(info["work"])
    base = info["base"]
    _git_checked(work, "add", "-A", text=False)
    res = _git_checked(
        work,
        # The settings of the user must not change the form of what is read here.
        "-c", "core.quotepath=false", "-c", "diff.suppressBlankEmpty=false",
        "diff", "--cached", "--no-renames", "--no-color", "--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/", "-U3", base,
        text=False,
    )
    return res.stdout


def changes(info: dict) -> list[dict]:
    """Returns the sorted list of changes in the working copy relative to the base."""
    raw = _raw_diff(info)
    return _parse_diff(raw.decode("utf-8", errors="replace"))


def render(files: list[dict], cfg=None, *, theme=None) -> str:
    """Formats a summary and the full diff for the terminal using chorastra.term (no raw ANSI)."""
    from . import term
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    if not files:
        return th.style(t("workcopy_no_changes"), "muted")

    status_keys = {
        "added": "cli_diff_status_added",
        "deleted": "cli_diff_status_deleted",
        "modified": "cli_diff_status_modified",
    }
    minus_sym = th.sym("minus")
    out: list[str] = [th.section(t("cli_changes_files_section"))]
    tot_plus = sum(f["plus"] for f in files)
    tot_minus = sum(f["minus"] for f in files)
    for f in files:
        st_raw = f["status"]
        st_lbl = t(status_keys[st_raw]) if st_raw in status_keys else st_raw
        tag = f" ({st_lbl})" if st_raw != "modified" else ""
        sym_tag = t("workcopy_symlink_tag") if f.get("symlink") else ""
        bin_tag = t("workcopy_binary_tag") if f["binary"] else ""
        counts = f"+{f['plus']} {minus_sym}{f['minus']}"
        icon = th.icon("warn") if st_raw == "deleted" or f.get("symlink") else th.icon("local")
        out.extend(th.wrap_item(icon, counts, f"{f['path']}{tag}{sym_tag}{bin_tag}", name_width=10, name_color="cyan", detail_color="cream"))
    out.append("")
    out.extend(th.summary_lines(t("workcopy_total", plus=tot_plus, minus=tot_minus, count=len(files)), color="brass_bright"))

    for f in files:
        st_raw = f["status"]
        st_lbl = t(status_keys[st_raw]) if st_raw in status_keys else st_raw
        out.append("")
        out.append(th.section(f"{f['path']} ({st_lbl})"))
        if f["binary"]:
            out.extend(th.wrap(t("workcopy_binary_file").strip(), indent=4, color="muted"))
            continue
        for h in f["hunks"]:
            out.extend(th.diff_hunk(h["id"], h["header"], h["lines"]))
    return "\n".join(out)


def _normalize_eol(data: bytes) -> bytes:
    return data.replace(b"\r\n", b"\n")


def _check_no_symlink_components(root: Path, rel_path: str) -> None:
    if crosses_link(root, rel_path):
        raise PolicyError(messages.text("sec_symlink_rejected", path=rel_path))


def _validate_target(folder_root: Path, rel_path: str) -> tuple[str, Path]:
    if not rel_path or rel_path.startswith(("/", "\\")):
        raise PolicyError(messages.text("err_selection_path", path=rel_path))
    if PureWindowsPath(rel_path).is_absolute() or PurePosixPath(rel_path).is_absolute():
        raise PolicyError(messages.text("err_selection_absolute", path=rel_path))
    if PureWindowsPath(rel_path).drive:
        raise PolicyError(messages.text("err_selection_drive", path=rel_path))
    parts = Path(rel_path).parts
    if ".." in parts:
        raise PolicyError(messages.text("err_selection_parent", path=rel_path))
    if any(part.rstrip(" .").casefold() in (".git", ".state") for part in parts):
        raise PolicyError(messages.text("sec_reserved_path_rejected", path=rel_path))
    _check_no_symlink_components(folder_root, rel_path)
    target = (folder_root / rel_path).resolve()
    if not target.is_relative_to(folder_root) or target == folder_root:
        raise PolicyError(messages.text("err_target_outside", path=rel_path))
    if is_protected(target):
        raise PolicyError(messages.text("err_target_protected", path=rel_path))
    return Path(rel_path).as_posix(), target


def _hunk_new_lines(hunk: dict) -> list[str]:
    lines = hunk["lines"]
    new_lines: list[str] = []
    for i, (op, text) in enumerate(lines):
        if op not in (" ", "+"):
            continue
        no_nl = i + 1 < len(lines) and lines[i + 1][0] == "\\"
        text = text[:-1] if text.endswith("\r") else text      # repo storing CRLF: normalize and restore at the end
        new_lines.append(text if no_nl else text + "\n")
    return new_lines


def _apply_hunks(base_norm: bytes, chosen: list[dict], rel_path: str) -> bytes:
    base_text = base_norm.decode("utf-8", errors="surrogateescape")
    parts = base_text.split("\n")                        # only \n separates lines, as in git
    base_lines = [p + "\n" for p in parts[:-1]] + ([parts[-1]] if parts[-1] else [])
    cursor = 0
    out_lines: list[str] = []
    for h in sorted(chosen, key=lambda x: (x["old_start"], x["id"])):
        start_idx = h["old_start"] if h["old_count"] == 0 else h["old_start"] - 1
        end_idx = start_idx + h["old_count"]
        if start_idx < cursor:
            raise PolicyError(messages.text("err_hunks_overlap", path=rel_path))
        out_lines.extend(base_lines[cursor:start_idx])
        out_lines.extend(_hunk_new_lines(h))
        cursor = end_idx
    out_lines.extend(base_lines[cursor:])
    return "".join(out_lines).encode("utf-8", errors="surrogateescape")


def _sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _checkpoints_root(home: Path) -> Path:
    return (Path(home).resolve() / "checkpoints").resolve()


def new_checkpoint_dir(home: Path, tid: str) -> tuple[str, Path]:
    """Return a unique checkpoint id (`<tid>/<stamp>`) and path strictly inside `<home>/checkpoints`."""
    if not isinstance(tid, str) or not _SAFE_ID_RE.fullmatch(tid) or tid in (".", ".."):
        raise PolicyError(messages.text("undo_err_bad_checkpoint"))
    cp_id = f"{time.strftime('%Y%m%dT%H%M%S')}-{secrets.token_hex(3)}"
    cp_root = _checkpoints_root(home)
    cp_dir = (cp_root / tid / cp_id).resolve()
    if not cp_dir.is_relative_to(cp_root) or cp_dir == cp_root:
        raise PolicyError(messages.text("undo_err_bad_checkpoint"))
    return f"{tid}/{cp_id}", cp_dir


def _resolve_checkpoint(home: Path, cp_rel: str) -> Path:
    if not isinstance(cp_rel, str) or "\\" in cp_rel or cp_rel.startswith("/"):
        raise PolicyError(messages.text("undo_err_bad_checkpoint"))
    parts = cp_rel.split("/")
    if len(parts) != 2 or any(not _SAFE_ID_RE.fullmatch(p) or p in (".", "..") for p in parts):
        raise PolicyError(messages.text("undo_err_bad_checkpoint"))
    cp_root = _checkpoints_root(home)
    if is_link(cp_root):
        raise PolicyError(messages.text("undo_err_bad_checkpoint"))
    _check_no_symlink_components(cp_root, cp_rel)
    cp_dir = (cp_root / parts[0] / parts[1]).resolve()
    if not cp_dir.is_relative_to(cp_root) or cp_dir == cp_root or not cp_dir.is_dir():
        raise PolicyError(messages.text("undo_err_missing_checkpoint"))
    manifest_path = cp_dir / "manifest.json"
    if is_link(manifest_path) or not manifest_path.is_file():
        raise PolicyError(messages.text("undo_err_missing_checkpoint"))
    return cp_dir


def _write_checkpoint_blob(blobs_dir: Path, data: bytes) -> tuple[str, str]:
    digest = _sha256(data)
    blobs_dir.mkdir(parents=True, exist_ok=True)
    harden_posix(blobs_dir, 0o700)
    blob_path = blobs_dir / digest
    if not blob_path.exists():
        atomic_write_bytes(blob_path, data, prefix=".blob.", mode=0o600)
    return digest, f"blobs/{digest}"


def _read_checkpoint_blob(cp_dir: Path, blob_rel: str | None) -> bytes | None:
    if not isinstance(blob_rel, str) or not blob_rel.startswith("blobs/"):
        return None
    digest = blob_rel[len("blobs/"):]
    if not _HEX64_RE.fullmatch(digest):
        return None
    _check_no_symlink_components(cp_dir, blob_rel)
    blob_path = (cp_dir / blob_rel).resolve()
    if not blob_path.is_relative_to(cp_dir.resolve()) or not blob_path.is_file():
        return None
    raw = blob_path.read_bytes()
    return raw if _sha256(raw) == digest else None


def _write_manifest(cp_dir: Path, manifest: dict) -> None:
    payload = json.dumps(manifest, indent=2, ensure_ascii=False) + "\n"
    atomic_write_text(cp_dir / "manifest.json", payload, prefix=".manifest.", mode=0o600)


def _missing_parent_dirs(target: Path, folder_root: Path) -> list[str]:
    missing: list[str] = []
    cur = target.parent
    while cur != folder_root and cur.is_relative_to(folder_root):
        if not cur.exists():
            missing.append(cur.relative_to(folder_root).as_posix())
        cur = cur.parent
    return missing


def apply(info: dict, selection: dict[str, list[int] | None], *, checkpoint_dir: Path | None = None) -> dict:
    """Applies the selected files or hunks to the real folder without using git apply.

    Every file is checked before the first one is written: a rejected selection leaves the folder as it was.
    """
    folder_root = Path(info["folder"]).resolve()
    work = Path(info["work"])
    base = info["base"]

    validated: dict[str, tuple[Path, list[int] | None]] = {}
    for raw_path, sel in selection.items():
        norm_rel, target = _validate_target(folder_root, raw_path)
        _, chosen_before = validated.get(norm_rel, (target, []))      # `a/b` and `a\\b` are one file
        whole = sel is None or chosen_before is None
        validated[norm_rel] = target, None if whole else [*chosen_before, *sel]

    diff_files = _parse_diff(_raw_diff(info).decode("utf-8", errors="surrogateescape"))
    by_path = {f["path"]: f for f in diff_files}

    applied: list[str] = []
    full_applied: list[str] = []
    partial_files: list[str] = []
    conflicts: list[dict[str, str]] = []
    total_plus = 0
    total_minus = 0
    cp_entries: list[dict] = []
    created_dirs: set[str] = set()
    cp_blobs = (checkpoint_dir / "blobs") if checkpoint_dir is not None else None

    def _record_checkpoint(rel_path: str, existed_before: bool, before_bytes: bytes | None,
                           after_exists: bool, after_bytes: bytes | None, new_dirs: list[str]) -> None:
        if checkpoint_dir is None or cp_blobs is None:
            return
        if not cp_entries:
            checkpoint_dir.parent.mkdir(parents=True, exist_ok=True)
            harden_posix(checkpoint_dir.parent.parent, 0o700)
            harden_posix(checkpoint_dir.parent, 0o700)
            checkpoint_dir.mkdir(parents=True, exist_ok=True)
            harden_posix(checkpoint_dir, 0o700)
        before_sha: str | None = None
        before_blob: str | None = None
        if existed_before and before_bytes is not None:
            before_sha, before_blob = _write_checkpoint_blob(cp_blobs, before_bytes)
        after_sha = _sha256(after_bytes) if (after_exists and after_bytes is not None) else None
        cp_entries.append({
            "path": rel_path,
            "existed_before": existed_before,
            "before_sha256": before_sha,
            "before_blob": before_blob,
            "after_exists": after_exists,
            "after_sha256": after_sha,
        })
        created_dirs.update(new_dirs)

    ready: list[tuple[str, Path, dict, bytes | None, bytes | None, list[dict] | None]] = []
    for rel_path, (target, sel) in validated.items():
        f = by_path.get(rel_path)
        if f is None:
            conflicts.append({"path": rel_path, "reason": messages.text("conflict_unchanged")})
            continue
        if f.get("symlink"):
            raise PolicyError(messages.text("sec_symlink_rejected", path=rel_path))
        if f["status"] != "deleted":
            _check_no_symlink_components(work, rel_path)
            if not (work / rel_path).resolve().is_relative_to(work.resolve()):
                raise PolicyError(messages.text("sec_symlink_rejected", path=rel_path))
            ls_res = _run_git(work, "--literal-pathspecs", "ls-files", "-s", "--", rel_path)
            if ls_res.returncode == 0 and ls_res.stdout.strip():
                mode = ls_res.stdout.strip().split()[0]
                if mode in ("120000", "160000"):
                    raise PolicyError(messages.text("sec_symlink_rejected", path=rel_path))

        if f["status"] == "added":
            base_bytes = b""
        else:
            show_res = _run_git(work, "cat-file", "blob", f"{base}:{rel_path}", text=False)
            if show_res.returncode != 0:
                conflicts.append({"path": rel_path, "reason": messages.text("conflict_base")})
                continue
            base_bytes = show_res.stdout

        orig_exists = target.exists() or target.is_symlink()
        orig_bytes = target.read_bytes() if target.is_file() else None

        if f["status"] == "added":
            if orig_exists:
                conflicts.append({"path": rel_path, "reason": messages.text("conflict_exists")})
                continue
        else:
            if not orig_exists or orig_bytes is None:
                conflicts.append({"path": rel_path, "reason": messages.text("conflict_missing")})
                continue
            if _normalize_eol(orig_bytes) != _normalize_eol(base_bytes):
                conflicts.append({"path": rel_path, "reason": messages.text("conflict_changed")})
                continue

        if f["status"] == "deleted":
            sel = None                                    # a deletion is applied in full: never leaves an empty file
        if f["binary"] and sel is not None:
            conflicts.append({"path": rel_path, "reason": messages.text("conflict_binary")})
            continue

        use_crlf = (not f["binary"]) and (
            (orig_bytes is not None and b"\r\n" in orig_bytes) or (b"\r\n" in base_bytes)
        )

        if sel is None:
            _check_no_symlink_components(folder_root, rel_path)
            out_bytes = None
            if f["status"] != "deleted":
                # Read the staged blob from Git rather than following a filesystem entry in work.
                out_bytes = _git_checked(work, "cat-file", "blob", f":0:{rel_path}", text=False).stdout
                if not f["binary"]:                       # line endings are decided by the original, not the agent
                    out_bytes = _normalize_eol(out_bytes)
                    if use_crlf:
                        out_bytes = out_bytes.replace(b"\n", b"\r\n")
            ready.append((rel_path, target, f, orig_bytes, out_bytes, None))
            continue

        sel_ids = set(sel)
        chosen = [h for h in f["hunks"] if h["id"] in sel_ids]
        if not chosen:
            continue
        out_bytes = _apply_hunks(_normalize_eol(base_bytes), chosen, rel_path)
        if use_crlf:
            out_bytes = out_bytes.replace(b"\n", b"\r\n")
        ready.append((rel_path, target, f, orig_bytes, out_bytes, chosen))

    for rel_path, target, f, orig_bytes, out_bytes, chosen in ready:
        try:
            new_dirs = _missing_parent_dirs(target, folder_root) if out_bytes is not None else []
            _record_checkpoint(rel_path, orig_bytes is not None, orig_bytes, out_bytes is not None, out_bytes, new_dirs)
            if out_bytes is None:
                target.unlink()
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(out_bytes)
        except OSError:                                   # in use or read-only: the others can still be undone
            conflicts.append({"path": rel_path, "reason": messages.text("conflict_write")})
            continue
        applied.append(rel_path)
        if chosen is None or len(chosen) == len(f["hunks"]):
            full_applied.append(rel_path)
        else:
            partial_files.append(rel_path)
        if chosen is None:
            total_plus += f["plus"]
            total_minus += f["minus"]
            continue
        total_plus += sum(1 for h in chosen for op, _ in h["lines"] if op == "+")
        total_minus += sum(1 for h in chosen for op, _ in h["lines"] if op == "-")

    is_partial = bool(conflicts) or bool(partial_files) or set(full_applied) != set(by_path)
    result = {
        "applied": applied,
        "full_applied": full_applied,
        "partial_files": partial_files,
        "partial": is_partial,
        "conflicts": conflicts,
        "plus": total_plus,
        "minus": total_minus,
    }
    if checkpoint_dir is not None and cp_entries:
        _write_manifest(checkpoint_dir, {
            "version": 1,
            "task": checkpoint_dir.parent.name,
            "folder": str(folder_root),
            "mode": info.get("mode", ""),
            "applied_at": time.time(),
            "undone": False,
            "entries": cp_entries,
            "created_dirs": sorted(created_dirs, key=lambda p: (-p.count("/"), p)),
        })
        if applied:
            result["checkpoint"] = f"{checkpoint_dir.parent.name}/{checkpoint_dir.name}"
    return result


def _load_manifest(home: Path, cp_rel: str) -> tuple[Path, dict]:
    cp_dir = _resolve_checkpoint(home, cp_rel)
    try:
        manifest = json.loads((cp_dir / "manifest.json").read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        raise PolicyError(messages.text("undo_err_bad_checkpoint")) from exc
    if not isinstance(manifest, dict) or not isinstance(manifest.get("entries"), list):
        raise PolicyError(messages.text("undo_err_bad_checkpoint"))
    return cp_dir, manifest


def _classify_undo_entry(folder_root: Path, cp_dir: Path, entry: dict) -> dict:
    if not isinstance(entry, dict) or not isinstance(entry.get("path"), str):
        raise PolicyError(messages.text("undo_err_bad_checkpoint"))
    rel_path, target = _validate_target(folder_root, entry["path"])
    existed_before = bool(entry.get("existed_before"))
    after_exists = bool(entry.get("after_exists"))
    before_sha = entry.get("before_sha256")
    after_sha = entry.get("after_sha256")
    before_blob = entry.get("before_blob")

    if target.is_dir():
        return {"path": rel_path, "action": "conflict", "reason": "replaced_with_dir"}
    cur_exists = target.exists()
    cur_sha = _sha256(target.read_bytes()) if cur_exists else None

    if existed_before and after_exists:
        if cur_exists and cur_sha == after_sha:
            if _read_checkpoint_blob(cp_dir, before_blob) is None:
                return {"path": rel_path, "action": "conflict", "reason": "missing_backup"}
            return {"path": rel_path, "action": "restore", "reason": ""}
        if cur_exists and cur_sha == before_sha:
            return {"path": rel_path, "action": "noop", "reason": "already_reverted"}
        return {"path": rel_path, "action": "conflict", "reason": "deleted_by_user" if not cur_exists else "modified_by_user"}

    if not existed_before and after_exists:
        if cur_exists and cur_sha == after_sha:
            return {"path": rel_path, "action": "delete", "reason": ""}
        if not cur_exists:
            return {"path": rel_path, "action": "noop", "reason": "already_reverted"}
        return {"path": rel_path, "action": "conflict", "reason": "modified_by_user"}

    if existed_before and not after_exists:
        if not cur_exists:
            if _read_checkpoint_blob(cp_dir, before_blob) is None:
                return {"path": rel_path, "action": "conflict", "reason": "missing_backup"}
            return {"path": rel_path, "action": "recreate", "reason": ""}
        if cur_sha == before_sha:
            return {"path": rel_path, "action": "noop", "reason": "already_reverted"}
        return {"path": rel_path, "action": "conflict", "reason": "recreated_by_user"}

    return {"path": rel_path, "action": "noop", "reason": "already_reverted"}


def preview_undo(info: dict, home: Path, cp_rel: str) -> dict:
    """Inspect a saved checkpoint against the real folder without modifying any files."""
    cp_dir, manifest = _load_manifest(home, cp_rel)
    folder_root = Path(info["folder"]).resolve()
    manifest_folder = Path(str(manifest.get("folder") or "")).resolve()
    if manifest_folder != folder_root or is_protected(folder_root):
        raise PolicyError(messages.text("undo_err_bad_checkpoint"))
    items = [_classify_undo_entry(folder_root, cp_dir, entry) for entry in manifest["entries"]]
    return {
        "checkpoint": cp_rel,
        "task": manifest.get("task", ""),
        "folder": str(folder_root),
        "applied_at": manifest.get("applied_at"),
        "undone": bool(manifest.get("undone")),
        "items": items,
        "revertible": [item["path"] for item in items if item["action"] in ("restore", "recreate", "delete")],
        "conflicts": [{"path": item["path"], "reason": item["reason"]} for item in items if item["action"] == "conflict"],
        "noop": [item["path"] for item in items if item["action"] == "noop"],
    }


def undo_apply(info: dict, home: Path, cp_rel: str) -> dict:
    """Revert files applied in `cp_rel` while leaving user-modified or recreated files untouched."""
    cp_dir, manifest = _load_manifest(home, cp_rel)
    folder_root = Path(info["folder"]).resolve()
    manifest_folder = Path(str(manifest.get("folder") or "")).resolve()
    if manifest_folder != folder_root or is_protected(folder_root):
        raise PolicyError(messages.text("undo_err_bad_checkpoint"))

    reverted: list[str] = []
    conflicts: list[dict[str, str]] = []
    skipped: list[str] = []
    for entry in manifest["entries"]:
        item = _classify_undo_entry(folder_root, cp_dir, entry)
        rel_path = item["path"]
        action = item["action"]
        if action == "conflict":
            conflicts.append({"path": rel_path, "reason": item["reason"]})
            continue
        if action == "noop":
            skipped.append(rel_path)
            continue
        _, target = _validate_target(folder_root, rel_path)
        _check_no_symlink_components(folder_root, rel_path)
        try:
            if action == "delete":
                target.unlink()
            else:
                raw = _read_checkpoint_blob(cp_dir, entry.get("before_blob"))
                if raw is None:
                    conflicts.append({"path": rel_path, "reason": "missing_backup"})
                    continue
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(raw)
        except OSError:
            conflicts.append({"path": rel_path, "reason": "write_failed"})
            continue
        reverted.append(rel_path)

    for rel_dir in manifest.get("created_dirs") or []:
        if not isinstance(rel_dir, str) or not rel_dir:
            continue
        try:
            _, dir_path = _validate_target(folder_root, rel_dir)
            if dir_path.is_dir():
                dir_path.rmdir()
        except (PolicyError, OSError):
            continue

    now = time.time()
    prev_reverted = manifest.get("reverted") if isinstance(manifest.get("reverted"), list) else []
    all_reverted = sorted(set(prev_reverted) | set(reverted))
    done = len(conflicts) == 0
    manifest.update(
        undone=done,
        reverted=all_reverted,
        conflicts=conflicts,
        undone_at=now,
    )
    _write_manifest(cp_dir, manifest)
    return {
        "checkpoint": cp_rel,
        "undone": done,
        "partial": bool(all_reverted and conflicts),
        "reverted": reverted,
        "conflicts": conflicts,
        "skipped": skipped,
        "ts": now,
    }


def normalize_patterns(patterns) -> list[str]:
    """Normalize glob patterns for relative POSIX path matching (0 tokens)."""
    if not patterns:
        return []
    out: list[str] = []
    for raw in patterns:
        if not isinstance(raw, str) or "\x00" in raw:
            raise PolicyError(messages.text("scope_err_invalid_pattern", pattern=repr(raw)))
        pat = raw.strip().replace("\\", "/")
        while pat.startswith("./"):
            pat = pat[2:]
        if not pat or pat.startswith("/") or ".." in PurePosixPath(pat).parts:
            raise PolicyError(messages.text("scope_err_invalid_pattern", pattern=raw))
        if pat not in out:
            out.append(pat)
    return out


def _strip_dot_slash(text: str) -> str:
    norm = text.replace("\\", "/")
    while norm.startswith("./"):
        norm = norm[2:]
    return norm


def _glob_match(rel_path: str, pattern: str) -> bool:
    norm_p = _strip_dot_slash(rel_path).lower()
    norm_pat = _strip_dot_slash(pattern).lower()
    if fnmatch.fnmatchcase(norm_p, norm_pat):
        return True
    if norm_pat.startswith("**/") and fnmatch.fnmatchcase(norm_p, norm_pat[3:]):
        return True
    if norm_pat.endswith("/**"):
        prefix = norm_pat[:-3]
        if norm_p == prefix or norm_p.startswith(prefix + "/"):
            return True
    return False


def check_scope(paths: list[str], allow: list[str] | None = None,
                deny: list[str] | None = None) -> list[dict[str, str]]:
    """Return paths blocked by deny patterns or outside allow patterns (deny wins)."""
    allow_list = normalize_patterns(allow)
    deny_list = normalize_patterns(deny)
    if not allow_list and not deny_list:
        return []
    violations: list[dict[str, str]] = []
    for rel_path in paths:
        norm_rel = rel_path.replace("\\", "/")
        while norm_rel.startswith("./"):
            norm_rel = norm_rel[2:]
        denied = next((pat for pat in deny_list if _glob_match(norm_rel, pat)), None)
        if denied is not None:
            violations.append({"path": rel_path, "reason": "denied_pattern", "pattern": denied})
            continue
        if allow_list and not any(_glob_match(norm_rel, pat) for pat in allow_list):
            violations.append({"path": rel_path, "reason": "outside_allowed", "pattern": ", ".join(allow_list)})
    return violations


def _rmtree_readonly(func, path, _exc_info) -> None:
    os.chmod(path, stat.S_IWRITE)
    func(path)


def _remove_tree(work: Path) -> None:
    """Delete a copy. On Windows a program that has just finished may hold its folder for a moment."""
    for pause in (0.05, 0.1, 0.25, 0.5, 1, 2) if os.name == "nt" else ():
        try:
            return shutil.rmtree(work, onerror=_rmtree_readonly)
        except FileNotFoundError:
            return
        except PermissionError:
            time.sleep(pause)
    shutil.rmtree(work, onerror=_rmtree_readonly)


def discard(info: dict, home: Path | None = None) -> None:
    """Removes the working copy (Git worktree or copied folder) only under <home>/work."""
    base_home = Path(home if home is not None else state_home()).resolve()
    work_root = (base_home / "work").resolve()
    work = Path(info["work"]).resolve()
    if not work.is_relative_to(work_root) or work == work_root:
        raise PolicyError(messages.text("sec_workcopy_outside_home", path=info["work"]))
    if info.get("mode") == "worktree" and Path(info["folder"]).is_dir():
        top = Path(info["folder"])
        res = _run_git(top, "worktree", "remove", "--force", str(work))
        if res.returncode != 0 or work.exists():
            if work.exists():
                _remove_tree(work)
            _run_git(top, "worktree", "prune")
        return
    if work.exists():
        _remove_tree(work)
