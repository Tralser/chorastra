"""Validated loopback model profiles, multi-engine discovery, and CLI profile management."""
from __future__ import annotations

import json
import os
import re
import shutil
import tempfile
import threading
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.parse import urlsplit, urlunsplit

from . import messages
from .httpcall import LOOPBACK, NoRedirect
from .policy import PolicyError, load_config, owner_restrictions

OLLAMA_URL = "http://127.0.0.1:11434"
LMSTUDIO_URL = "http://127.0.0.1:1234"
LLAMACPP_URL = "http://127.0.0.1:8081"
LOCAL_ENGINES = (
    ("ollama", "Ollama", OLLAMA_URL, "ollama"),
    ("lmstudio", "LM Studio", LMSTUDIO_URL, "openai"),
    ("llamacpp", "llama.cpp", LLAMACPP_URL, "openai"),
)
ENGINE_LABELS = {engine: label for engine, label, _, _ in LOCAL_ENGINES}
ENDPOINTS = {"ollama": "/api/chat", "openai": "/v1/chat/completions"}
RESERVED = {"codex", "claude", "agy", "agy-claude", "auto"}
_SAVE_LOCK = threading.Lock()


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


def _base_url(parts) -> str:
    return urlunsplit((parts.scheme, parts.netloc, "", "", ""))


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


def discover_ollama(url: str = OLLAMA_URL, *, timeout: float = 3.0) -> list[str]:
    base = _loopback(url)
    tags = urlunsplit((base.scheme, base.netloc, "/api/tags", "", ""))
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    try:
        with opener.open(tags, timeout=timeout) as response:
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


def discover_openai(url: str, *, timeout: float = 2.5) -> list[str]:
    """Query an OpenAI-compatible loopback server (LM Studio, llama.cpp) at /v1/models."""
    base = _loopback(url)
    endpoint = urlunsplit((base.scheme, base.netloc, "/v1/models", "", ""))
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    try:
        with opener.open(endpoint, timeout=timeout) as response:
            data = json.loads(response.read(2_000_000))
        if not isinstance(data, dict):
            raise ValueError("expected a JSON object")
        items = data.get("data")
        if not isinstance(items, list):
            items = data.get("models")
        if not isinstance(items, list):
            raise ValueError("expected a list of models")
    except (OSError, ValueError, KeyError, TypeError) as e:
        raise PolicyError(f"Local OpenAI-compatible server did not return a model list: {e}") from e
    excluded = owner_restrictions("excluded_local_models")
    names = set()
    for item in items:
        if not isinstance(item, dict):
            continue
        mid = item.get("id") or item.get("name") or item.get("model")
        if isinstance(mid, str) and mid.strip():
            names.add(mid.strip())
    return sorted(name for name in names if name.casefold() not in excluded)


def _infer_engine(parts, style: str) -> tuple[str, str]:
    if parts.port == 11434 or style == "ollama":
        return "ollama", "Ollama"
    if parts.port == 1234:
        return "lmstudio", "LM Studio"
    if parts.port == 8081:
        return "llamacpp", "llama.cpp"
    return "local", "Local"


def discover_url(url: str, *, timeout: float = 2.5, cfg: dict | None = None) -> list[dict]:
    """Discover models on a specific loopback URL, trying Ollama or OpenAI-compatible endpoints."""
    parts = _loopback(url)
    base = _base_url(parts)
    prefer_ollama = parts.port == 11434 or parts.path.startswith("/api")
    order = (("ollama", discover_ollama), ("openai", discover_openai)) if prefer_ollama else (("openai", discover_openai), ("ollama", discover_ollama))
    last_err = None
    for style, fn in order:
        try:
            models = fn(base, timeout=timeout)
            engine, label = _infer_engine(parts, style)
            return [{"engine": engine, "label": label, "style": style, "url": base, "model": m} for m in models]
        except PolicyError as exc:
            last_err = exc
    raise PolicyError(messages.text("cli_local_models_err_unreachable_url", cfg, url=base, error=last_err))


def _probe_engine(engine: str, label: str, url: str, style: str, timeout: float) -> list[dict]:
    try:
        models = discover_ollama(url, timeout=timeout) if style == "ollama" else discover_openai(url, timeout=timeout)
    except PolicyError:
        return []
    return [{"engine": engine, "label": label, "style": style, "url": url, "model": m} for m in models]


def discover_all(*, engines=None, timeout: float = 1.5) -> list[dict]:
    """Probe Ollama, LM Studio, and llama.cpp in parallel on loopback (0 tokens)."""
    targets = tuple(engines) if engines is not None else LOCAL_ENGINES
    if not targets:
        return []
    results: list[dict] = []
    with ThreadPoolExecutor(max_workers=len(targets)) as pool:
        futures = [pool.submit(_probe_engine, eng, label, url, style, timeout) for eng, label, url, style in targets]
        for fut in futures:
            results.extend(fut.result())
    return results


def default_profile_name(model: str, engine: str, existing: set[str]) -> str:
    """Pick a clean profile name matching [a-z0-9-]{1,20} (engine name first if unused)."""
    if (engine in ("ollama", "lmstudio", "llamacpp")
            and engine not in existing and engine not in RESERVED):
        return engine
    slug = re.sub(r"[^a-z0-9]+", "-", model.lower()).strip("-")
    if not slug or slug.startswith("fake") or slug in RESERVED:
        slug = f"m-{slug}" if slug else "local"
    base = slug[:20].rstrip("-") or "local"
    if base not in existing and base not in RESERVED and not base.startswith("fake"):
        return base
    for n in range(2, 1000):
        suffix = f"-{n}"
        cand = (base[: 20 - len(suffix)].rstrip("-") or "m") + suffix
        if cand not in existing and cand not in RESERVED and not cand.startswith("fake"):
            return cand
    raise PolicyError("Could not generate a unique local profile name.")


def _save_local_models(home: Path, entries: list[dict]) -> list[dict]:
    """Validate and atomically update only `local_models` in config.json after backup."""
    validated = profiles({"local_models": entries})
    with _SAVE_LOCK:
        load_config(home)
        path = home / "config.json"
        raw = json.loads(path.read_text(encoding="utf-8"))
        raw["local_models"] = entries
        storage = path.parent / "backups"
        storage.mkdir(exist_ok=True)
        fd, backup = tempfile.mkstemp(dir=storage, prefix="local-models-", suffix=".json")
        os.close(fd)
        shutil.copyfile(path, backup)
        with tempfile.NamedTemporaryFile("w", encoding="utf-8", dir=path.parent, delete=False) as fh:
            json.dump(raw, fh, indent=2, ensure_ascii=False)
            fh.write("\n")
        os.replace(fh.name, path)
    return validated


def add_profile(
    home: Path,
    model: str,
    *,
    name: str | None = None,
    url: str | None = None,
    style: str | None = None,
    vision: bool = False,
    cfg: dict | None = None,
    discovered: list[dict] | None = None,
) -> dict:
    """Add a local model profile atomically, auto-matching running Ollama/LM Studio/llama.cpp when url is omitted."""
    cfg = cfg if cfg is not None else load_config(home)
    model_id = (model or "").strip()
    if not model_id or "\x00" in model_id:
        raise PolicyError(messages.text("cli_local_models_err_need_model", cfg))
    if model_id.casefold() in owner_restrictions("excluded_local_models"):
        raise PolicyError(messages.text("cli_local_models_err_excluded", cfg, model=model_id))

    if url:
        parts = _loopback(url)
        resolved_style = style or ("ollama" if (parts.port == 11434 or parts.path.startswith("/api")) else "openai")
        engine, _ = _infer_engine(parts, resolved_style)
        resolved_url = _base_url(parts) if not parts.path.rstrip("/") else url
    else:
        found = discovered if discovered is not None else discover_all()
        match = next(
            (item for item in found if item["model"] == model_id and (not style or item["style"] == style)),
            None,
        )
        if not match:
            raise PolicyError(messages.text("cli_local_models_err_not_detected", cfg, model=model_id))
        engine, resolved_url, resolved_style = match["engine"], match["url"], match["style"]

    entries = profiles(cfg)
    existing_names = {entry["name"] for entry in entries}
    if name:
        prof_name = name.strip()
        if prof_name in existing_names:
            raise PolicyError(messages.text("cli_local_models_err_exists", cfg, name=prof_name))
    else:
        prof_name = default_profile_name(model_id, engine, existing_names)

    entries.append({
        "name": prof_name,
        "url": resolved_url,
        "model": model_id,
        "style": resolved_style,
        "vision": bool(vision),
    })
    validated = _save_local_models(home, entries)
    return next(entry for entry in validated if entry["name"] == prof_name)


def remove_profile(home: Path, name: str, *, cfg: dict | None = None) -> dict:
    """Remove a configured local model profile atomically from config.json."""
    cfg = cfg if cfg is not None else load_config(home)
    target = (name or "").strip()
    entries = profiles(cfg)
    removed = next((entry for entry in entries if entry["name"] == target), None)
    if removed is None:
        raise PolicyError(messages.text("cli_local_models_err_not_found", cfg, name=target))
    remaining = [entry for entry in entries if entry["name"] != target]
    _save_local_models(home, remaining)
    return removed


def test_profile(cfg: dict, name: str, *, timeout: float = 20.0) -> dict:
    """Verify server reachability and run a tiny loopback round-trip against a configured local profile."""
    entries = profiles(cfg)
    profile = next((entry for entry in entries if entry["name"] == name), None)
    if profile is None:
        raise PolicyError(messages.text("cli_local_models_err_not_found", cfg, name=name))

    parts = _loopback(profile["url"])
    base = _base_url(parts)
    _, engine_label = _infer_engine(parts, profile["style"])
    probe_path = "/api/tags" if profile["style"] == "ollama" else "/v1/models"
    probe_url = urlunsplit((parts.scheme, parts.netloc, probe_path, "", ""))
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())

    t0 = time.monotonic()
    try:
        with opener.open(probe_url, timeout=min(2.5, timeout)) as resp:
            if resp.status != 200:
                raise OSError(f"HTTP {resp.status}")
            resp.read(2_000_000)
    except OSError:
        elapsed = round(time.monotonic() - t0, 2)
        return {
            "name": profile["name"],
            "model": profile["model"],
            "style": profile["style"],
            "url": profile["url"],
            "reachable": False,
            "ok": False,
            "elapsed_s": elapsed,
            "reply": "",
            "error": messages.text("cli_local_models_test_unreachable", cfg, url=base, engine=engine_label),
        }

    payload: dict = {
        "model": profile["model"],
        "messages": [{"role": "user", "content": "Reply with OK."}],
        "stream": False,
    }
    if profile["style"] == "ollama":
        payload["think"] = False
        payload["options"] = {"num_predict": 16}
    else:
        payload["max_tokens"] = 16

    req = urllib.request.Request(
        profile["url"],
        json.dumps(payload).encode("utf-8"),
        {"Content-Type": "application/json"},
    )
    try:
        with opener.open(req, timeout=timeout) as resp:
            data = json.loads(resp.read(1_000_000))
        if profile["style"] == "ollama":
            reply = str((data.get("message") or {}).get("content") or "").strip()
        else:
            choices = data.get("choices") or []
            reply = str(((choices[0].get("message") or {}).get("content") or "") if choices else "").strip()
        if not reply:
            raise ValueError("empty response")
        return {
            "name": profile["name"],
            "model": profile["model"],
            "style": profile["style"],
            "url": profile["url"],
            "reachable": True,
            "ok": True,
            "elapsed_s": round(time.monotonic() - t0, 2),
            "reply": " ".join(reply.split())[:80],
            "error": None,
        }
    except urllib.error.HTTPError as exc:
        body = exc.read(300).decode("utf-8", "replace").strip()
        return {
            "name": profile["name"],
            "model": profile["model"],
            "style": profile["style"],
            "url": profile["url"],
            "reachable": True,
            "ok": False,
            "elapsed_s": round(time.monotonic() - t0, 2),
            "reply": "",
            "error": f"HTTP {exc.code}: {body}" if body else f"HTTP {exc.code}",
        }
    except (OSError, ValueError, KeyError, IndexError, TypeError) as exc:
        return {
            "name": profile["name"],
            "model": profile["model"],
            "style": profile["style"],
            "url": profile["url"],
            "reachable": True,
            "ok": False,
            "elapsed_s": round(time.monotonic() - t0, 2),
            "reply": "",
            "error": str(exc),
        }
