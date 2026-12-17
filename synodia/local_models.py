"""Validated loopback model profiles and zero-token Ollama discovery."""
from __future__ import annotations

import json
import re
import urllib.request
from urllib.parse import urlsplit, urlunsplit

from .httpcall import LOOPBACK, NoRedirect
from .policy import PolicyError, owner_restrictions

OLLAMA_URL = "http://127.0.0.1:11434"
ENDPOINTS = {"ollama": "/api/chat", "openai": "/v1/chat/completions"}
RESERVED = {"codex", "claude", "agy", "agy-claude", "auto"}


def _loopback(url: str):
    if not isinstance(url, str) or any(ch.isspace() for ch in url):
        raise PolicyError("The local model URL must be an HTTP loopback address.")
    try:
        parts = urlsplit(url)
        if (parts.scheme != "http" or parts.hostname not in LOOPBACK or parts.port == 8080
                or parts.username is not None or parts.password is not None or parts.query or parts.fragment):
            raise ValueError
    except ValueError as exc:
        raise PolicyError("Use an HTTP loopback URL without credentials, query parameters, fragments, or port 8080.") from exc
    return parts


def profiles(cfg: dict) -> list[dict]:
    """Keep explicitly configured legacy Ollama URLs and model IDs readable."""
    raw = cfg.get("local_models")
    if raw is None and "local_models" not in cfg:
        model = cfg.get("ollama_model")
        raw = ([{"name": "ollama", "url": cfg.get("ollama_url", OLLAMA_URL), "model": model,
                 "style": "ollama", "vision": True}] if model else [])
    if not isinstance(raw, list):
        raise PolicyError("local_models must be a list.")
    used = set()
    result = []
    for entry in raw:
        if not isinstance(entry, dict):
            raise PolicyError("Each local model profile must be an object.")
        name, model, style = (entry.get(key) for key in ("name", "model", "style"))
        if (not isinstance(name, str) or not re.fullmatch(r"[a-z0-9-]{1,20}", name)
                or name in RESERVED or name in used or name.startswith("fake")):
            raise PolicyError("Local profile names must be unique and cannot replace built-in providers.")
        if not isinstance(model, str) or not model.strip() or "\x00" in model:
            raise PolicyError(f"Local model {name} needs a nonempty model ID.")
        if not isinstance(style, str) or style not in ENDPOINTS or type(entry.get("vision")) is not bool:
            raise PolicyError(f"Local model {name} needs style ollama or openai and a JSON boolean vision setting.")
        url = _loopback(entry.get("url"))
        path = url.path.rstrip("/")
        if not path or (style == "openai" and path == "/v1"):
            path = ENDPOINTS[style]
        used.add(name)
        result.append({"name": name, "url": urlunsplit((url.scheme, url.netloc, path, "", "")),
                       "model": model.strip(), "style": style, "vision": entry["vision"]})
    return result


def discover_ollama(url: str = OLLAMA_URL) -> list[str]:
    base = _loopback(url)
    tags = urlunsplit((base.scheme, base.netloc, "/api/tags", "", ""))
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    try:
        with opener.open(tags, timeout=3) as response:
            data = json.loads(response.read(2_000_000))
        models = data["models"]
        if not isinstance(models, list):
            raise ValueError("expected a list of models")
    except (OSError, ValueError, KeyError, TypeError) as e:
        raise PolicyError(f"Ollama did not return a model list: {e}") from e
    excluded = owner_restrictions("excluded_local_models")
    names = {item.get("name") or item.get("model") for item in models
             if isinstance(item, dict) and isinstance(item.get("name") or item.get("model"), str)}
    return sorted(name for name in names if name and name.casefold() not in excluded)
