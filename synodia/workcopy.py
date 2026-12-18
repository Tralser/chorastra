"""Working copy of an agent and review of its changes. Local git and Python only: 0 tokens.

Git worktree if the folder is a repository; otherwise, a copy with its own base commit. Applying to the real folder
does not use `git apply` (it fails with core.autocrlf and CRLF files): each file is reconstructed from the base and
its line ending is preserved; if the original changed since the base, that file is not touched.
"""
from __future__ import annotations

import os
import re
import shutil
import stat
import subprocess
import sys
from pathlib import Path, PurePosixPath, PureWindowsPath

from . import messages
from .policy import PolicyError, is_protected, state_home

IGNORE_DIRS = frozenset({
    ".git", ".state", "node_modules", "__pycache__", ".venv", "venv", "dist", "build",
})
MAX_FILES = 5000
MAX_BYTES = 100 * 1024 * 1024
_HUNK_RE = re.compile(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$")


def _run_git(cwd: Path, *args: str, text: bool = True) -> subprocess.CompletedProcess:
    kwargs: dict = {
        "cwd": cwd,
        "check": False,
    }
    if text:
        kwargs.update(text=True, encoding="utf-8", errors="replace")
    return subprocess.run(["git", *args], capture_output=True, **kwargs)


def _git_checked(cwd: Path, *args: str, text: bool = True) -> subprocess.CompletedProcess:
    res = _run_git(cwd, *args, text=text)
    if res.returncode != 0:
        err = res.stderr if isinstance(res.stderr, str) else res.stderr.decode("utf-8", errors="replace")
        raise RuntimeError(f"git {' '.join(args)} falló ({res.returncode}): {err.strip()}")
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
                raise PolicyError(f"La carpeta supera el límite de {MAX_FILES} archivos sin Git.")
            if total_bytes > MAX_BYTES:
                raise PolicyError(f"La carpeta supera el límite de {MAX_BYTES // (1024 * 1024)} MB sin Git.")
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
        raise PolicyError(f"No es una carpeta válida: {folder}")
    folder_res = folder_p.resolve()
    home_res = Path(home).resolve()
    if is_protected(folder_p) or is_protected(folder_res):
        raise PolicyError(f"Carpeta protegida por política: {folder}")
    if folder_res.is_relative_to(home_res):
        raise PolicyError(f"La carpeta no puede estar dentro de home ({home_res}): {folder}")

    work_root = (home_res / "work").resolve()
    work = (work_root / wid).resolve()
    if not work.is_relative_to(work_root) or work == work_root:
        raise PolicyError(f"Identificador de copia inválido: {wid!r}")
    work_root.mkdir(parents=True, exist_ok=True)

    probe = _run_git(folder_res, "rev-parse", "--show-toplevel")
    if probe.returncode == 0 and probe.stdout.strip():
        top = Path(probe.stdout.strip()).resolve()
        if is_protected(top):
            raise PolicyError(f"Raíz del repositorio protegida por política: {top}")
        rel_p = folder_res.relative_to(top)
        rel = "" if rel_p == Path(".") else rel_p.as_posix()
        if _run_git(top, "rev-parse", "--verify", "-q", "HEAD").returncode != 0:
            raise PolicyError(f"El repositorio {top} no tiene commits: haz un primer commit antes de usar un agente.")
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
        "-c", "user.name=synodia",
        "-c", "user.email=synodia@localhost",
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


def _path_from_diff_header(line: str) -> str:
    rest = line[len("diff --git "):]
    mid = len(rest) // 2
    if (
        len(rest) >= 7
        and rest[mid] == " "
        and rest.startswith("a/")
        and rest[mid + 1:].startswith("b/")
        and rest[2:mid] == rest[mid + 3:]
    ):
        return rest[2:mid]
    parts = rest.split(" b/", 1)
    if len(parts) == 2 and parts[0].startswith("a/"):
        return parts[1].strip('"')
    return rest.strip('"')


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
            p = line[4:].strip('"')
            if p == "/dev/null":
                cur["status"] = "added"
            elif p.startswith("a/") and cur["status"] == "deleted":
                cur["path"] = p[2:]
        elif cur_hunk is None and line.startswith("+++ "):
            p = line[4:].strip('"')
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
        "-c", "core.quotepath=false",
        "diff", "--cached", "--no-renames", "--no-color", "-U3", base,
        text=False,
    )
    return res.stdout


def changes(info: dict) -> list[dict]:
    """Returns the sorted list of changes in the working copy relative to the base."""
    raw = _raw_diff(info)
    return _parse_diff(raw.decode("utf-8", errors="replace"))


def render(files: list[dict], cfg=None, *, theme=None) -> str:
    """Formats a summary and the full diff for the terminal using synodia.term (no raw ANSI)."""
    from . import term
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    if not files:
        return th.style(t("workcopy_no_changes"), "muted")

    minus_sym = th.sym("minus")
    out: list[str] = [th.section(t("cli_changes_files_section"))]
    tot_plus = sum(f["plus"] for f in files)
    tot_minus = sum(f["minus"] for f in files)
    for f in files:
        tag = f" ({f['status']})" if f["status"] != "modified" else ""
        sym_tag = t("workcopy_symlink_tag") if f.get("symlink") else ""
        bin_tag = t("workcopy_binary_tag") if f["binary"] else ""
        counts = f"+{f['plus']} {minus_sym}{f['minus']}"
        icon = th.icon("warn") if f["status"] == "deleted" or f.get("symlink") else th.icon("local")
        out.extend(th.wrap_item(icon, counts, f"{f['path']}{tag}{sym_tag}{bin_tag}", name_width=10, name_color="cyan", detail_color="cream"))
    out.append("")
    out.extend(th.summary_lines(t("workcopy_total", plus=tot_plus, minus=tot_minus, count=len(files)), color="brass_bright"))

    for f in files:
        out.append("")
        out.append(th.section(f"{f['path']} ({f['status']})"))
        if f["binary"]:
            out.extend(th.wrap(t("workcopy_binary_file").strip(), indent=4, color="muted"))
            continue
        for h in f["hunks"]:
            hunk_head = f"[#{h['id']}] {h['header']}"
            out.append(f"  {th.style(hunk_head, 'cyan')}")
            for op, text in h["lines"]:
                if op == "+":
                    out.append(th.style(f"+{text}", "ok"))
                elif op == "-":
                    out.append(th.style(f"-{text}", "error"))
                elif op == "\\":
                    out.append(th.style(text, "muted"))
                else:
                    out.append(f" {text}")
    return "\n".join(out)


def _normalize_eol(data: bytes) -> bytes:
    return data.replace(b"\r\n", b"\n")


def _is_link(path: Path) -> bool:
    return path.is_symlink() or (hasattr(path, "is_junction") and path.is_junction())


def _check_no_symlink_components(root: Path, rel_path: str) -> None:
    cur = root
    for part in Path(rel_path).parts:
        cur = cur / part
        if _is_link(cur):
            raise PolicyError(messages.text("sec_symlink_rejected", path=rel_path))


def _validate_target(folder_root: Path, rel_path: str) -> tuple[str, Path]:
    if not rel_path or rel_path.startswith(("/", "\\")):
        raise PolicyError(f"Ruta inválida en selección: {rel_path!r}")
    if PureWindowsPath(rel_path).is_absolute() or PurePosixPath(rel_path).is_absolute():
        raise PolicyError(f"Ruta absoluta rechazada: {rel_path!r}")
    if PureWindowsPath(rel_path).drive:
        raise PolicyError(f"Ruta con unidad rechazada: {rel_path!r}")
    parts = Path(rel_path).parts
    if ".." in parts:
        raise PolicyError(f"Ruta con '..' rechazada: {rel_path!r}")
    if any(part.rstrip(" .").casefold() in (".git", ".state") for part in parts):
        raise PolicyError(messages.text("sec_reserved_path_rejected", path=rel_path))
    _check_no_symlink_components(folder_root, rel_path)
    target = (folder_root / rel_path).resolve()
    if not target.is_relative_to(folder_root) or target == folder_root:
        raise PolicyError(f"Ruta fuera de la carpeta de destino: {rel_path!r}")
    if is_protected(target):
        raise PolicyError(f"Ruta destino protegida por política: {rel_path!r}")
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
            raise PolicyError(f"Bloques solapados en {rel_path}")
        out_lines.extend(base_lines[cursor:start_idx])
        out_lines.extend(_hunk_new_lines(h))
        cursor = end_idx
    out_lines.extend(base_lines[cursor:])
    return "".join(out_lines).encode("utf-8", errors="surrogateescape")


def apply(info: dict, selection: dict[str, list[int] | None]) -> dict:
    """Applies the selected files or hunks to the real folder without using git apply."""
    folder_root = Path(info["folder"]).resolve()
    work = Path(info["work"])
    base = info["base"]

    validated: list[tuple[str, Path, list[int] | None]] = []
    for raw_path, sel in selection.items():
        norm_rel, target = _validate_target(folder_root, raw_path)
        validated.append((norm_rel, target, sel))

    diff_files = _parse_diff(_raw_diff(info).decode("utf-8", errors="surrogateescape"))
    by_path = {f["path"]: f for f in diff_files}

    applied: list[str] = []
    conflicts: list[dict[str, str]] = []
    total_plus = 0
    total_minus = 0

    for rel_path, target, sel in validated:
        f = by_path.get(rel_path)
        if f is None:
            conflicts.append({"path": rel_path, "reason": "sin cambios en la copia"})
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
            show_res = _run_git(work, "show", f"{base}:{rel_path}", text=False)
            if show_res.returncode != 0:
                conflicts.append({"path": rel_path, "reason": "no se pudo leer la base en git"})
                continue
            base_bytes = show_res.stdout

        orig_exists = target.exists() or target.is_symlink()
        orig_bytes = target.read_bytes() if orig_exists else None

        if f["status"] == "added":
            if orig_exists:
                conflicts.append({"path": rel_path, "reason": "el archivo ya existe en el destino"})
                continue
        else:
            if not orig_exists or orig_bytes is None:
                conflicts.append({"path": rel_path, "reason": "el archivo ya no existe en el destino"})
                continue
            if _normalize_eol(orig_bytes) != _normalize_eol(base_bytes):
                conflicts.append({"path": rel_path, "reason": "el archivo original cambió desde la base"})
                continue

        if f["status"] == "deleted":
            sel = None                                    # a deletion is applied in full: never leaves an empty file
        if f["binary"] and sel is not None:
            conflicts.append({"path": rel_path, "reason": "archivo binario solo admite aplicación completa"})
            continue

        use_crlf = (not f["binary"]) and (
            (orig_bytes is not None and b"\r\n" in orig_bytes) or (b"\r\n" in base_bytes)
        )

        if sel is None:
            _check_no_symlink_components(folder_root, rel_path)
            if f["status"] == "deleted":
                target.unlink()
            else:
                # Read the staged blob from Git rather than following a filesystem entry in work.
                out_bytes = _git_checked(work, "show", f":{rel_path}", text=False).stdout
                if not f["binary"]:                       # line endings are decided by the original, not the agent
                    out_bytes = _normalize_eol(out_bytes)
                    if use_crlf:
                        out_bytes = out_bytes.replace(b"\n", b"\r\n")
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(out_bytes)
            applied.append(rel_path)
            total_plus += f["plus"]
            total_minus += f["minus"]
            continue

        sel_ids = set(sel)
        chosen = [h for h in f["hunks"] if h["id"] in sel_ids]
        if not chosen:
            continue
        out_bytes = _apply_hunks(_normalize_eol(base_bytes), chosen, rel_path)
        if use_crlf:
            out_bytes = out_bytes.replace(b"\n", b"\r\n")
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(out_bytes)
        applied.append(rel_path)
        total_plus += sum(1 for h in chosen for op, _ in h["lines"] if op == "+")
        total_minus += sum(1 for h in chosen for op, _ in h["lines"] if op == "-")

    return {
        "applied": applied,
        "conflicts": conflicts,
        "plus": total_plus,
        "minus": total_minus,
    }


def _rmtree_readonly(func, path, _exc_info) -> None:
    os.chmod(path, stat.S_IWRITE)
    func(path)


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
                shutil.rmtree(work, onerror=_rmtree_readonly)
            _run_git(top, "worktree", "prune")
        return
    if work.exists():
        shutil.rmtree(work, onerror=_rmtree_readonly)
