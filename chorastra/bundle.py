"""Sanitized full-project export and import bundles (.zip, 0 tokens, stdlib only).

Exports and imports a project's brief, instructions, knowledge files, active notes, chat history, and saved prompt templates.
Never includes credentials, API tokens, config.json, or personal filesystem paths.
"""
from __future__ import annotations

import io
import json
import os
import re
import tempfile
import time
import zipfile
from pathlib import Path

from . import adjuntos, ficha, memory, messages, proyectos, sessions, templates, term
from .policy import DATA_CLASSES, PolicyError, atomic_write_bytes, is_protected

_ALLOWED_EFFORTS = frozenset({"none", "low", "medium", "high", "xhigh", "max"})
_ALLOWED_VERDICTS = frozenset({"accepted", "rejected", "aceptada", "rechazada"})
_ALLOWED_REVIEWERS = frozenset({"human", "claude", "humano"})


def _clean_model_name(raw, home: Path, user_home: Path | None) -> str | None:
    if not isinstance(raw, str):
        return None
    trimmed = raw.strip()[:120]
    if not trimmed:
        return None
    clean, _, _ = sanitize_text(trimmed, home, user_home=user_home)
    return clean


def _clean_verdict(raw, home: Path, user_home: Path | None) -> dict | None:
    if not isinstance(raw, dict):
        return None
    out: dict = {}
    val = raw.get("value")
    if isinstance(val, str) and val in _ALLOWED_VERDICTS:
        out["value"] = val
    by = raw.get("by")
    if isinstance(by, str) and by in _ALLOWED_REVIEWERS:
        out["by"] = by
    note = raw.get("note")
    if isinstance(note, str) and note.strip():
        out["note"], _, _ = sanitize_text(note[:1000], home, user_home=user_home)
    ts = raw.get("ts")
    if isinstance(ts, (int, float)) and not isinstance(ts, bool):
        out["ts"] = float(ts)
    return out or None

BUNDLE_FORMAT = "chorastra-project-bundle"
SCHEMA_VERSION = 1
MAX_BUNDLE_BYTES = 5 * 1024 * 1024
MAX_UNCOMPRESSED_BYTES = 10 * 1024 * 1024
MAX_ENTRIES = 200

_EXTRA_SECRETS: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("Google API key", re.compile(r"AIza[0-9A-Za-z_-]{30,}")),
    ("Slack token", re.compile(r"xox[abprs]-[A-Za-z0-9-]{10,}")),
    ("Bearer token", re.compile(r"\bBearer\s+[A-Za-z0-9._~+/-]{20,}=*")),
    ("JWT token", re.compile(r"\beyJ[A-Za-z0-9_-]{15,}\.[A-Za-z0-9_-]{15,}\.[A-Za-z0-9_-]{15,}\b")),
    ("npm token", re.compile(r"\bnpm_[A-Za-z0-9]{20,}\b")),
    ("HuggingFace token", re.compile(r"\bhf_[A-Za-z0-9]{20,}\b")),
    (
        "secret assignment",
        re.compile(
            r"(?i)(\b(?:api[_-]?key|access[_-]?token|refresh[_-]?token|client[_-]?secret|secret[_-]?key|password|passwd)"
            r"\s*[:=]\s*['\"]?)([^\s'\",;]{8,})(['\"]?)"
        ),
    ),
)

_GENERIC_PERSONAL_PATHS: tuple[re.Pattern[str], ...] = (
    re.compile(r"[A-Za-z]:\\Users\\[^\\/:*?\"<>|\s'\"]+"),
    re.compile(r"[A-Za-z]:/Users/[^/:*?\"<>|\s'\"]+"),
    re.compile(r"/[a-z]/Users/[^/:*?\"<>|\s'\"]+"),
    re.compile(r"/Users/[A-Za-z0-9._-]+(?=/|$|[\s'\":;,)\]])"),
    re.compile(r"/home/[A-Za-z0-9._-]+(?=/|$|[\s'\":;,)\]])"),
)


def _path_variants(p: Path) -> list[str]:
    # Windows paths can enter prompts using a short directory alias.
    variants = set()
    for raw in {str(p.absolute()), str(p.resolve())}:
        variants.update((raw, raw.replace("\\", "/")))
        if len(raw) >= 2 and raw[1] == ":":
            variants.add("/" + raw[0].lower() + raw[2:].replace("\\", "/"))
    return sorted((value for value in variants if len(value) >= 4), key=len, reverse=True)


def contains_secret(text: str) -> bool:
    """Return True if text matches any known secret/credential pattern."""
    for _, pat in adjuntos._PATRONES_SECRETO:
        if pat.search(text):
            return True
    for _, pat in _EXTRA_SECRETS:
        if pat.search(text):
            return True
    return False


def sanitize_text(
    text: str,
    home: Path,
    *,
    user_home: Path | None = None,
) -> tuple[str, int, int]:
    """Scrub secrets/tokens and personal paths from text. Returns (clean_text, secrets_count, paths_count)."""
    if not text:
        return "", 0, 0
    out = text
    secrets_n = 0
    paths_n = 0

    # 1. Scrub secrets/tokens first
    for _, pat in adjuntos._PATRONES_SECRETO:
        out, n = pat.subn("[REDACTED]", out)
        secrets_n += n
    for name, pat in _EXTRA_SECRETS:
        if name == "secret assignment":
            out, n = pat.subn(r"\1[REDACTED]\3", out)
        else:
            out, n = pat.subn("[REDACTED]", out)
        secrets_n += n

    # 2. Scrub explicit CHORASTRA_HOME and user home variants (case-insensitive on Windows paths)
    for variant in _path_variants(home):
        pat = re.compile(re.escape(variant), re.IGNORECASE)
        out, n = pat.subn("<CHORASTRA_HOME>", out)
        paths_n += n
    u_home = user_home or Path.home()
    for variant in _path_variants(u_home):
        pat = re.compile(re.escape(variant), re.IGNORECASE)
        out, n = pat.subn("<HOME>", out)
        paths_n += n

    # 3. Scrub generic OS user home paths (Windows/macOS/Linux)
    for pat in _GENERIC_PERSONAL_PATHS:
        out, n = pat.subn("<HOME>", out)
        paths_n += n

    return out, secrets_n, paths_n


def _collect_chats(store, project: str, home: Path, user_home: Path | None) -> tuple[list[dict], int, int, int, int]:
    """Export sanitized chat sessions, turns, and safe attempt data for `project`."""
    meta_map = proyectos.meta_sesiones(store)
    rows = store.query(
        "SELECT DISTINCT json_extract(meta, '$.session') AS session "
        "FROM tasks WHERE json_extract(meta, '$.project') = ? "
        "AND json_extract(meta, '$.session') IS NOT NULL ORDER BY session",
        (project,),
    )
    sess_names = [r["session"] for r in rows if isinstance(r["session"], str) and r["session"]]
    sessions_out: list[dict] = []
    total_turns = 0
    total_answers = 0
    secrets_n = 0
    paths_n = 0

    for sname in sess_names:
        m = meta_map.get((project, sname)) or {}
        title_raw = m.get("title") or ""
        title_clean, s1, p1 = sanitize_text(title_raw, home, user_home=user_home)
        secrets_n += s1
        paths_n += p1

        t_rows = sessions.turns(store, project, sname)
        turns_out: list[dict] = []
        for t in t_rows:
            tmeta = json.loads(t.get("meta") or "{}")
            obj_clean, s2, p2 = sanitize_text(t.get("objective") or "", home, user_home=user_home)
            secrets_n += s2
            paths_n += p2
            atts = store.query(
                "SELECT id, provider, model, simulated, status, duration_s, usage, output, started_at, ended_at "
                "FROM attempts WHERE task_id = ? ORDER BY started_at, id",
                (t["id"],),
            )
            att_verdicts = tmeta.get("attempt_verdicts") or {}
            atts_out: list[dict] = []
            for a in atts:
                out_clean, s3, p3 = sanitize_text(a.get("output") or "", home, user_home=user_home)
                secrets_n += s3
                paths_n += p3
                raw_u = json.loads(a.get("usage") or "{}")
                safe_usage = {
                    k: raw_u[k]
                    for k in ("input_total", "input_cached", "output", "reasoning")
                    if raw_u.get(k) is not None
                }
                av = att_verdicts.get(a["id"])
                atts_out.append({
                    "provider": a["provider"],
                    "model": a.get("model"),
                    "simulated": bool(a.get("simulated")),
                    "status": a["status"],
                    "duration_s": a.get("duration_s"),
                    "started_at": a.get("started_at"),
                    "ended_at": a.get("ended_at"),
                    "output": out_clean,
                    "usage": safe_usage,
                    "verdict": av if isinstance(av, dict) else None,
                })
                if a["status"] == "succeeded" and out_clean:
                    total_answers += 1

            safe_meta = {
                k: tmeta[k]
                for k in ("data", "effort", "verdict", "verdict_by", "automatic_audit")
                if tmeta.get(k) is not None
            }
            turns_out.append({
                "kind": t["kind"],
                "objective": obj_clean,
                "status": t["status"],
                "created_at": t["created_at"],
                "updated_at": t.get("updated_at") or t["created_at"],
                "meta": safe_meta,
                "attempts": atts_out,
            })
            total_turns += 1

        sessions_out.append({
            "session": sname,
            "title": title_clean or None,
            "pinned": bool(m.get("pinned", False)),
            "state": m.get("estado"),
            "turns": turns_out,
        })
    return sessions_out, total_turns, total_answers, secrets_n, paths_n


EXPORT_OPTIONAL_PARTS = frozenset({"knowledge", "notes", "chats", "templates", "preferences"})


def prepare_export(
    home: Path,
    store,
    project: str,
    *,
    cfg: dict | None = None,
    user_home: Path | None = None,
    exclude: set[str] | frozenset[str] | None = None,
) -> tuple[dict, dict[str, bytes]]:
    """Build both the human-readable preview and sanitized file payloads without writing to disk (0 tokens)."""
    proyectos._validar_nombre(project, "Project")
    excl = {p for p in (exclude or ()) if p in EXPORT_OPTIONAL_PARTS}
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    secrets_n = 0
    paths_n = 0
    files: dict[str, bytes] = {}

    # 1. Living brief
    brief_raw = ficha.leer(home, project)
    brief_clean, s, p = sanitize_text(brief_raw, home, user_home=user_home)
    secrets_n += s
    paths_n += p
    if brief_clean:
        files["brief.md"] = brief_clean.encode("utf-8")

    # 2. Project instructions
    inst_raw = proyectos.leer_instrucciones(home, project)
    inst_clean, s, p = sanitize_text(inst_raw, home, user_home=user_home)
    secrets_n += s
    paths_n += p
    if inst_clean:
        files["instructions.md"] = inst_clean.encode("utf-8")

    # 3. Knowledge files (strictly filtered against credential filenames & secret contents)
    k_included: list[dict] = []
    k_excluded: list[dict] = []
    k_dir = proyectos.carpeta(home, project) / "conocimiento"
    if ("knowledge" not in excl and k_dir.is_dir() and k_dir.resolve().is_relative_to(home.resolve())
            and not any(path.is_symlink() or path.is_junction() for path in (k_dir, k_dir.parent, k_dir.parent.parent))):
        for entry in sorted(k_dir.iterdir(), key=lambda x: x.name):
            if entry.is_symlink() or entry.is_junction() or not entry.is_file() or entry.name.startswith("."):
                continue
            if proyectos._CREDENCIAL_NOMBRE.search(entry.name):
                k_excluded.append({"name": entry.name, "reason": t("cli_bundle_excl_credential")})
                continue
            if entry.suffix.lower() not in proyectos.EXTENSIONES_CONOCIMIENTO:
                k_excluded.append({"name": entry.name, "reason": t("cli_bundle_excl_invalid")})
                continue
            raw = entry.read_bytes()
            if not raw or len(raw) > proyectos.MAX_CONOCIMIENTO_BYTES or b"\x00" in raw:
                k_excluded.append({"name": entry.name, "reason": t("cli_bundle_excl_invalid")})
                continue
            try:
                text = raw.decode("utf-8")
            except UnicodeDecodeError:
                k_excluded.append({"name": entry.name, "reason": t("cli_bundle_excl_invalid")})
                continue
            if contains_secret(text):
                k_excluded.append({"name": entry.name, "reason": t("cli_bundle_excl_secret")})
                secrets_n += 1
                continue
            clean_text, s, p = sanitize_text(text, home, user_home=user_home)
            secrets_n += s
            paths_n += p
            payload = clean_text.encode("utf-8")
            files[f"knowledge/{entry.name}"] = payload
            k_included.append({"name": entry.name, "bytes": len(payload)})

    # 4. Active project notes
    note_rows = [] if "notes" in excl else store.query(
        "SELECT kind, text, created_at FROM notes WHERE project = ? AND state = 'active' AND closed_at IS NULL ORDER BY id",
        (project,),
    )
    notes_out: list[dict] = []
    notes_by_kind: dict[str, int] = {}
    for nr in note_rows:
        ntxt, s, p = sanitize_text(nr["text"] or "", home, user_home=user_home)
        secrets_n += s
        paths_n += p
        notes_out.append({"kind": nr["kind"], "text": ntxt, "created_at": nr["created_at"]})
        notes_by_kind[nr["kind"]] = notes_by_kind.get(nr["kind"], 0) + 1
    if notes_out:
        files["notes.json"] = (json.dumps(notes_out, indent=2, ensure_ascii=False) + "\n").encode("utf-8")

    # 5. Chat history
    if "chats" in excl:
        chats_out, total_turns, total_answers = [], 0, 0
    else:
        chats_out, total_turns, total_answers, s, p = _collect_chats(store, project, home, user_home)
        secrets_n += s
        paths_n += p
    if chats_out:
        files["chats.json"] = (json.dumps(chats_out, indent=2, ensure_ascii=False) + "\n").encode("utf-8")

    # Optional in version 1 so older bundles still import.
    templates_out = []
    if "templates" not in excl:
        for entry in templates.list_templates(store, project, cfg):
            clean = {}
            for key in ("name", "body"):
                clean[key], s, p = sanitize_text(entry[key], home, user_home=user_home)
                secrets_n += s
                paths_n += p
            templates_out.append(clean)
    if templates_out:
        files["templates.json"] = (json.dumps(templates_out, indent=2, ensure_ascii=False) + "\n").encode("utf-8")

    # Optional model preferences per mode (validated on import).
    from . import model_preferences as _mp
    prefs_out = {} if "preferences" in excl else _mp.get(store, project)
    if prefs_out:
        files["model_preferences.json"] = (json.dumps(prefs_out, indent=2, ensure_ascii=False) + "\n").encode("utf-8")

    empty = not (brief_clean or inst_clean or k_included or notes_out or chats_out or templates_out or prefs_out)
    preview = {
        "project": project,
        "schema_version": SCHEMA_VERSION,
        "brief": {"present": bool(brief_clean), "chars": len(brief_clean)},
        "instructions": {"present": bool(inst_clean), "chars": len(inst_clean)},
        "knowledge": k_included,
        "excluded_knowledge": k_excluded,
        "notes": {"count": len(notes_out), "by_kind": notes_by_kind},
        "chats": {"sessions": len(chats_out), "turns": total_turns, "answers": total_answers},
        "templates": len(templates_out),
        "preferences": len(prefs_out),
        "redactions": {"secrets": secrets_n, "paths": paths_n},
        "empty": empty,
    }
    manifest = {
        "format": BUNDLE_FORMAT,
        "schema_version": SCHEMA_VERSION,
        "project": project,
        "exported_at": round(time.time(), 3),
        "counts": {
            "brief_chars": len(brief_clean),
            "instructions_chars": len(inst_clean),
            "knowledge_files": len(k_included),
            "notes": len(notes_out),
            "templates": len(templates_out),
            "sessions": len(chats_out),
            "turns": total_turns,
        },
    }
    files["manifest.json"] = (json.dumps(manifest, indent=2, ensure_ascii=False) + "\n").encode("utf-8")
    return preview, files


def preview_export(
    home: Path, store, project: str, *, cfg: dict | None = None, user_home: Path | None = None,
    exclude: set[str] | frozenset[str] | None = None,
) -> dict:
    """Return a zero-write preview of what would be included in a project export bundle."""
    preview, _ = prepare_export(home, store, project, cfg=cfg, user_home=user_home, exclude=exclude)
    return preview


def build_bundle_bytes(
    home: Path,
    store,
    project: str,
    *,
    cfg: dict | None = None,
    user_home: Path | None = None,
    exclude: set[str] | frozenset[str] | None = None,
) -> tuple[dict, bytes]:
    """Create the sanitized ZIP archive in memory and return (preview, zip_bytes)."""
    preview, files = prepare_export(home, store, project, cfg=cfg, user_home=user_home, exclude=exclude)
    if preview["empty"]:
        raise PolicyError(messages.text("cli_bundle_err_empty_project", cfg, project=project))
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for arcname in sorted(files):
            zf.writestr(arcname, files[arcname])
    return preview, buf.getvalue()


def export_bundle_file(
    home: Path,
    store,
    project: str,
    dest: str | Path,
    *,
    cfg: dict | None = None,
    user_home: Path | None = None,
) -> tuple[dict, Path, int]:
    """Write a sanitized project bundle atomically without overwriting existing files."""
    target = Path(dest)
    if target.exists():
        raise PolicyError(messages.text("cli_bundle_err_exists", cfg, path=target))
    preview, raw = build_bundle_bytes(home, store, project, cfg=cfg, user_home=user_home)
    atomic_write_bytes(target, raw, prefix=".chorastra-bundle-")
    return preview, target, len(raw)


def _safe_arcname(name: str) -> bool:
    if not name or "\x00" in name or "\\" in name or name.startswith("/") or ":" in name:
        return False
    parts = name.split("/")
    return all(part not in ("", ".", "..") for part in parts)


def _read_zip_safely(raw: bytes, cfg: dict | None = None) -> dict[str, bytes]:
    if not isinstance(raw, bytes) or not raw:
        raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason="empty archive"))
    if len(raw) > MAX_BUNDLE_BYTES:
        raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason=f"exceeds {MAX_BUNDLE_BYTES} bytes"))
    try:
        zf = zipfile.ZipFile(io.BytesIO(raw), "r")
    except zipfile.BadZipFile as exc:
        raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason=str(exc))) from exc

    files: dict[str, bytes] = {}
    total_size = 0
    with zf:
        infos = zf.infolist()
        if len(infos) > MAX_ENTRIES:
            raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason="too many archive entries"))
        for info in infos:
            if info.is_dir():
                continue
            if not _safe_arcname(info.filename):
                raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason=f"unsafe path {info.filename!r}"))
            # Reject symlinks stored in zip external_attr
            if (info.external_attr >> 16) & 0o170000 == 0o120000:
                raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason="symlinks are not allowed"))
            if info.file_size > MAX_UNCOMPRESSED_BYTES:
                raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason="uncompressed size limit exceeded"))
            data = zf.read(info.filename)
            total_size += len(data)
            if total_size > MAX_UNCOMPRESSED_BYTES:
                raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason="uncompressed size limit exceeded"))
            files[info.filename] = data
    return files


def import_bundle(
    home: Path,
    store,
    source: bytes | str | Path,
    target_project: str | None = None,
    *,
    cfg: dict | None = None,
    user_home: Path | None = None,
) -> dict:
    """Validate and import a sanitized project bundle into `target_project` (or manifest project)."""
    if isinstance(source, (str, Path)):
        src_path = Path(source)
        if src_path.is_symlink() or is_protected(src_path) or is_protected(src_path.resolve()):
            raise PolicyError(messages.text("cli_bundle_unsafe_source", cfg))
        if not src_path.is_file():
            raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason=f"file not found: {src_path}"))
        if src_path.stat().st_size > MAX_BUNDLE_BYTES:
            raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason=f"exceeds {MAX_BUNDLE_BYTES} bytes"))
        raw = src_path.read_bytes()
    else:
        raw = source

    entries = _read_zip_safely(raw, cfg=cfg)
    if "manifest.json" not in entries:
        raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason="missing manifest.json"))
    try:
        manifest = json.loads(entries["manifest.json"].decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason=f"bad manifest: {exc}")) from exc
    if not isinstance(manifest, dict) or manifest.get("format") != BUNDLE_FORMAT or manifest.get("schema_version") != SCHEMA_VERSION:
        raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason="unsupported bundle format"))

    project = target_project or manifest.get("project")
    proyectos._validar_nombre(project, "Project")

    template_entries = _read_templates(entries, home, cfg, user_home)
    summary = {
        "project": project,
        "brief": False,
        "instructions": False,
        "knowledge_added": 0,
        "knowledge_skipped": 0,
        "notes_added": 0,
        "notes_skipped": 0,
        "sessions_imported": 0,
        "turns_added": 0,
        "turns_skipped": 0,
    }

    _import_project_documents(home, project, entries, summary, user_home)
    _import_knowledge(home, project, entries, summary, user_home)
    _import_notes(home, store, project, entries, summary, cfg, user_home)
    _import_chats(home, store, project, entries, summary, cfg, user_home)
    added = templates.import_entries(store, project, template_entries) if template_entries else 0
    summary.update(templates_added=added, templates_skipped=len(template_entries) - added)

    prefs_added = prefs_skipped = 0
    if "model_preferences.json" in entries:
        from . import model_preferences as _mp
        from .policy import load_config
        eff_cfg = cfg if cfg is not None else load_config(home)
        try:
            raw_prefs = json.loads(entries["model_preferences.json"].decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError):
            raw_prefs = None
        if isinstance(raw_prefs, dict):
            for mode_name, sel in raw_prefs.items():
                try:
                    _mp.update(store, eff_cfg, project, mode_name, sel)
                    prefs_added += 1
                except (PolicyError, ValueError):
                    prefs_skipped += 1
    summary.update(preferences_added=prefs_added, preferences_skipped=prefs_skipped)

    return summary


def _read_templates(entries, home, cfg, user_home):
    if "templates.json" not in entries:
        return []
    try:
        data = json.loads(entries["templates.json"].decode("utf-8"))
    except (ValueError, RecursionError) as exc:
        raise PolicyError(messages.text("template_invalid_bundle", cfg)) from exc
    valid = templates.validate_import(data, cfg)
    cleaned = [
        {key: sanitize_text(value, home, user_home=user_home)[0] for key, value in entry.items()}
        for entry in valid
    ]
    return templates.validate_import(cleaned, cfg)


def _import_project_documents(home, project, entries, summary, user_home):
    if "brief.md" in entries:
        text = entries["brief.md"].decode("utf-8", errors="strict")[: ficha.MAX_CHARS]
        clean, _, _ = sanitize_text(text, home, user_home=user_home)
        if clean.strip():
            ficha.guardar(home, project, clean)
            summary["brief"] = True


    if "instructions.md" in entries:
        text = entries["instructions.md"].decode("utf-8", errors="strict")[: proyectos.MAX_INSTRUCCIONES_CHARS]
        clean, _, _ = sanitize_text(text, home, user_home=user_home)
        if clean:
            proyectos.guardar_instrucciones(home, project, clean)
            summary["instructions"] = True


def _import_knowledge(home, project, entries, summary, user_home):
    k_entries = [(k, v) for k, v in sorted(entries.items()) if k.startswith("knowledge/")]
    if k_entries:
        with tempfile.TemporaryDirectory() as tmp_dir:
            for arc, data in k_entries:
                fname = arc.split("/", 1)[1]
                if "/" in fname or proyectos._CREDENCIAL_NOMBRE.search(fname):
                    summary["knowledge_skipped"] += 1
                    continue
                if Path(fname).suffix.lower() not in proyectos.EXTENSIONES_CONOCIMIENTO:
                    summary["knowledge_skipped"] += 1
                    continue
                if not data or len(data) > proyectos.MAX_CONOCIMIENTO_BYTES or b"\x00" in data:
                    summary["knowledge_skipped"] += 1
                    continue
                try:
                    txt = data.decode("utf-8")
                except UnicodeDecodeError:
                    summary["knowledge_skipped"] += 1
                    continue
                if contains_secret(txt):
                    summary["knowledge_skipped"] += 1
                    continue
                clean_txt, _, _ = sanitize_text(txt, home, user_home=user_home)
                tmp_file = Path(tmp_dir) / fname
                tmp_file.write_text(clean_txt, encoding="utf-8")
                proyectos.agregar_conocimiento(home, project, tmp_file)
                summary["knowledge_added"] += 1


def _import_notes(home, store, project, entries, summary, cfg, user_home):
    if "notes.json" in entries:
        try:
            notes_data = json.loads(entries["notes.json"].decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason=f"bad notes.json: {exc}")) from exc
        if not isinstance(notes_data, list):
            raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason="notes.json must be a list"))
        existing_notes = {
            (r["kind"], r["text"])
            for r in store.query(
                "SELECT kind, text FROM notes WHERE project = ? AND state = 'active' AND closed_at IS NULL",
                (project,),
            )
        }
        for item in notes_data:
            if not isinstance(item, dict):
                continue
            kind = item.get("kind")
            raw_txt = item.get("text")
            if kind not in memory.KINDS or not isinstance(raw_txt, str) or not raw_txt.strip():
                summary["notes_skipped"] += 1
                continue
            clean_txt, _, _ = sanitize_text(raw_txt.strip(), home, user_home=user_home)
            if (kind, clean_txt) in existing_notes:
                summary["notes_skipped"] += 1
                continue
            store.add_note(kind, clean_txt, project=project)
            existing_notes.add((kind, clean_txt))
            summary["notes_added"] += 1


def _import_chats(home, store, project, entries, summary, cfg, user_home):
    if "chats.json" in entries:
        try:
            chats_data = json.loads(entries["chats.json"].decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason=f"bad chats.json: {exc}")) from exc
        if not isinstance(chats_data, list):
            raise PolicyError(messages.text("cli_bundle_err_zip", cfg, reason="chats.json must be a list"))

        existing_turns = {
            (r["session"], r["objective"], round(float(r["created_at"]), 1))
            for r in store.query(
                "SELECT json_extract(meta, '$.session') AS session, objective, created_at "
                "FROM tasks WHERE json_extract(meta, '$.project') = ? AND json_extract(meta, '$.session') IS NOT NULL",
                (project,),
            )
        }
        for s_item in chats_data:
            if not isinstance(s_item, dict):
                continue
            sname = s_item.get("session")
            if not isinstance(sname, str) or not sessions.valid(sname):
                continue
            summary["sessions_imported"] += 1
            title = s_item.get("title")
            if isinstance(title, str) and title.strip():
                clean_title, _, _ = sanitize_text(title.strip(), home, user_home=user_home)
                proyectos.renombrar(store, project, sname, clean_title)
            if s_item.get("pinned") is True:
                proyectos.fijar(store, project, sname, True)
            if s_item.get("state") in ("archivado", "eliminado"):
                proyectos.archivar(store, project, sname, s_item["state"])

            for t_item in s_item.get("turns") or []:
                if not isinstance(t_item, dict):
                    continue
                obj_raw = t_item.get("objective")
                if not isinstance(obj_raw, str):
                    continue
                obj_clean, _, _ = sanitize_text(obj_raw, home, user_home=user_home)
                created_at = float(t_item.get("created_at") or time.time())
                updated_at = float(t_item.get("updated_at") or created_at)
                dedup_key = (sname, obj_clean, round(created_at, 1))
                if dedup_key in existing_turns:
                    summary["turns_skipped"] += 1
                    continue

                raw_atts = [a for a in (t_item.get("attempts") or []) if isinstance(a, dict) and a.get("provider")]
                specs = [
                    {
                        "provider": str(a["provider"])[:20],
                        "model": _clean_model_name(a.get("model"), home, user_home),
                        "simulated": bool(a.get("simulated", False)),
                        "prompt_sha": None,
                        "prompt_chars": len(obj_clean),
                    }
                    for a in raw_atts
                ]
                raw_meta = t_item.get("meta") if isinstance(t_item.get("meta"), dict) else {}
                tmeta = {}
                if isinstance(raw_meta.get("data"), str) and raw_meta["data"] in DATA_CLASSES:
                    tmeta["data"] = raw_meta["data"]
                if isinstance(raw_meta.get("effort"), str) and raw_meta["effort"] in _ALLOWED_EFFORTS:
                    tmeta["effort"] = raw_meta["effort"]
                if isinstance(raw_meta.get("verdict"), str) and raw_meta["verdict"] in _ALLOWED_VERDICTS:
                    tmeta["verdict"] = raw_meta["verdict"]
                if isinstance(raw_meta.get("verdict_by"), str) and raw_meta["verdict_by"] in _ALLOWED_REVIEWERS:
                    tmeta["verdict_by"] = raw_meta["verdict_by"]
                if isinstance(raw_meta.get("automatic_audit"), bool):
                    tmeta["automatic_audit"] = raw_meta["automatic_audit"]
                tmeta["project"] = project
                tmeta["session"] = sname
                kind = t_item.get("kind") if t_item.get("kind") in ("ask", "council", "critique", "synthesize", "plan") else "ask"
                tid, aids = store.create_task(kind, obj_clean, specs, meta=tmeta)
                att_verdicts = {}
                with store.tx() as c:
                    for aid, a in zip(aids, raw_atts):
                        out_clean, _, _ = sanitize_text(str(a.get("output") or ""), home, user_home=user_home)
                        usage = a.get("usage") if isinstance(a.get("usage"), dict) else {}
                        safe_u = {k: usage[k] for k in ("input_total", "input_cached", "output", "reasoning") if isinstance(usage.get(k), (int, float)) and not isinstance(usage.get(k), bool)}
                        st_val = a.get("status") if a.get("status") in ("succeeded", "failed", "rate_limited", "timeout", "cancelled", "interrupted") else "succeeded"
                        c.execute(
                            "UPDATE attempts SET status=?, started_at=?, ended_at=?, duration_s=?, output=?, usage=? WHERE id=?",
                            (st_val, a.get("started_at") or created_at, a.get("ended_at") or updated_at,
                             a.get("duration_s"), out_clean, json.dumps(safe_u, ensure_ascii=False), aid),
                        )
                        clean_av = _clean_verdict(a.get("verdict"), home, user_home)
                        if clean_av is not None:
                            att_verdicts[aid] = clean_av
                    if att_verdicts:
                        tmeta["attempt_verdicts"] = att_verdicts
                    t_status = t_item.get("status") if t_item.get("status") in ("completed", "partial", "failed", "cancelled") else "completed"
                    c.execute(
                        "UPDATE tasks SET status=?, created_at=?, updated_at=?, meta=? WHERE id=?",
                        (t_status, created_at, updated_at, json.dumps(tmeta, ensure_ascii=False), tid),
                    )
                existing_turns.add(dedup_key)
                summary["turns_added"] += 1


def render_preview(preview: dict, dest: str | Path | None, cfg: dict | None = None, *, theme: term.Theme | None = None) -> str:
    """Render Planetarium preview of everything that will enter the sanitized project bundle."""
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    lines = [th.header(t("cli_bundle_preview_title"), preview["project"]), ""]

    brief_val = t("cli_bundle_present_chars", chars=preview["brief"]["chars"]) if preview["brief"]["present"] else t("cli_bundle_absent")
    inst_val = t("cli_bundle_present_chars", chars=preview["instructions"]["chars"]) if preview["instructions"]["present"] else t("cli_bundle_absent")
    k_total_b = sum(item["bytes"] for item in preview["knowledge"])
    k_val = t("cli_bundle_knowledge_count", count=len(preview["knowledge"]), bytes=k_total_b) if preview["knowledge"] else t("cli_bundle_absent")
    n_val = t("cli_bundle_notes_count", count=preview["notes"]["count"]) if preview["notes"]["count"] else t("cli_bundle_absent")
    c = preview["chats"]
    c_val = t("cli_bundle_chats_count", sessions=c["sessions"], turns=c["turns"], answers=c["answers"]) if c["sessions"] else t("cli_bundle_absent")

    lines.extend(th.kv(t("cli_bundle_brief"), brief_val, label_width=16, value_color="cream" if preview["brief"]["present"] else "muted"))
    lines.extend(th.kv(t("cli_bundle_instructions"), inst_val, label_width=16, value_color="cream" if preview["instructions"]["present"] else "muted"))
    lines.extend(th.kv(t("cli_bundle_knowledge"), k_val, label_width=16, value_color="cream" if preview["knowledge"] else "muted"))
    for kf in preview["knowledge"]:
        lines.extend(th.wrap_item(th.icon("local"), kf["name"], f"{kf['bytes']} B", name_width=22, name_color="cyan", detail_color="muted"))
    lines.extend(th.kv(t("cli_bundle_notes"), n_val, label_width=16, value_color="cream" if preview["notes"]["count"] else "muted"))
    lines.extend(th.kv(t("cli_bundle_chats"), c_val, label_width=16, value_color="cream" if c["sessions"] else "muted"))

    lines.extend(th.kv(t("template_heading"), str(preview.get("templates", 0)), label_width=16, value_color="cream"))
    red = preview["redactions"]
    red_val = (
        t("cli_bundle_redactions_summary", secrets=red["secrets"], paths=red["paths"])
        if (red["secrets"] or red["paths"])
        else t("cli_bundle_redactions_clean")
    )
    lines.append("")
    lines.extend(th.kv(t("cli_bundle_redactions"), red_val, label_width=16, value_color="warn" if (red["secrets"] or red["paths"]) else "cyan"))

    if preview["excluded_knowledge"]:
        lines.extend(["", th.section(t("cli_bundle_excluded"))])
        for ex in preview["excluded_knowledge"]:
            lines.extend(th.wrap_item(th.icon("warn"), ex["name"], ex["reason"], name_width=22, name_color="warn", detail_color="muted"))

    if dest is not None:
        lines.extend(["", *th.summary_lines(t("cli_bundle_preview_hint", path=dest), color="muted")])
    return "\n".join(lines)
