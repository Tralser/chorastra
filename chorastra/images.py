"""Images attached to a query. Validated by content (not by extension), recorded by path and hash, and
never copied to the database: the adapter reads them again on send and verifies that the hash has not changed."""
from __future__ import annotations

import base64
import hashlib
from pathlib import Path

from . import messages
from .policy import PolicyError, is_protected

MAX_IMAGES = 4
MAX_IMAGE_BYTES = 5_000_000      # per-image limit of the Claude API; Ollama and Strata accept more
TOKENS_PER_IMAGE_MAX = 1600      # Claude's cap after resizing (~1.15 MP / 750); only for estimation


def sniff(raw: bytes) -> str | None:
    """MIME type from the leading bytes: png, jpeg, or webp. Any other format is rejected."""
    if raw.startswith(b"\x89PNG\r\n\x1a\n"):
        return "image/png"
    if raw.startswith(b"\xff\xd8\xff"):
        return "image/jpeg"
    if raw[:4] == b"RIFF" and raw[8:12] == b"WEBP":
        return "image/webp"
    return None


def load_images(paths: list[str], max_count: int = MAX_IMAGES, max_bytes: int = MAX_IMAGE_BYTES) -> list[dict]:
    """Validates and describes the images: [{path, name, mime, bytes, sha256_16}]. Does not store their content."""
    if len(paths) > max_count:
        raise PolicyError(messages.text("err_image_count", limit=max_count, count=len(paths)))
    refs, seen = [], set()
    for spec in paths:
        p = Path(spec).resolve()
        if is_protected(p):
            raise PolicyError(messages.text("err_path_protected", path=p))
        if not p.is_file():
            raise PolicyError(messages.text("err_not_file", path=p))
        size = p.stat().st_size
        if size > max_bytes:
            raise PolicyError(messages.text("err_image_size", name=p.name, size=size, limit=max_bytes))
        raw = p.read_bytes()
        mime = sniff(raw)
        if not mime:
            raise PolicyError(messages.text("err_image_format", name=p.name))
        sha = hashlib.sha256(raw).hexdigest()[:16]
        if sha in seen:
            raise PolicyError(messages.text("err_image_repeated", name=p.name))
        seen.add(sha)
        refs.append({"path": str(p), "name": p.name, "mime": mime, "bytes": len(raw), "sha256_16": sha})
    return refs


def read_image(ref: dict) -> bytes:
    """Bytes of a registered image. ValueError if it changed or disappeared since its hash was recorded."""
    try:
        raw = Path(ref["path"]).read_bytes()
    except OSError as e:
        raise ValueError(messages.text("err_image_read", name=ref.get('name'), detail=e))
    if hashlib.sha256(raw).hexdigest()[:16] != ref["sha256_16"]:
        raise ValueError(messages.text("err_image_changed", name=ref.get('name')))
    return raw


def b64(ref: dict) -> str:
    return base64.b64encode(read_image(ref)).decode("ascii")


def prompt_note(refs: list[dict]) -> str:
    """Line naming the images in the prompt: the model knows what it receives and the prompt hash includes them."""
    return "\n\nAttached images ({}): {}".format(
        len(refs), ", ".join(f"{r['name']} (sha256:{r['sha256_16']})" for r in refs))
