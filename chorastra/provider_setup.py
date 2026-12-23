"""Provider readiness and explicit, local setup changes."""
from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import threading
from concurrent.futures import ThreadPoolExecutor

from . import access, adapters, messages, orchestration
from .local_models import LLAMACPP_URL, LMSTUDIO_URL, OLLAMA_URL, discover_ollama, discover_openai, profiles
from .models import windows
from .policy import PolicyError, load_config, replace_file
from .router import local_up

CLIENTS = {
    "codex": (("login", "status"), "codex login", "https://developers.openai.com/codex/cli/"),
    "claude": (("auth", "status"), "claude auth login", "https://code.claude.com/docs/en/setup"),
    "agy": (("login", "--status"), "agy login", "https://antigravity.google/docs/install/"),
}
_SAVE_LOCK = threading.Lock()


def _without_plan(answer) -> bool:
    """A Claude account with no subscription. API and cloud accounts are billed elsewhere and stay usable."""
    try:
        data = json.loads(answer or "")
    except ValueError:
        return False
    return (isinstance(data, dict) and data.get("authMethod") == "claude.ai" and "subscriptionType" in data
            and data["subscriptionType"] in (None, "", "free"))


def _client_status(name, args):
    """ready, signed_out, no_plan, missing or unknown. Only Claude's answer is read, for its plan, and never kept."""
    try:
        exe = adapters.native_exe(name)
    except ValueError:
        return "missing"
    try:
        result = subprocess.run([exe, *args], stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE if name == "claude" else subprocess.DEVNULL,
                                stderr=subprocess.DEVNULL, timeout=5, env=adapters.clean_env(),
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    except (OSError, subprocess.TimeoutExpired):
        return "unknown"
    if name == "claude" and result.returncode == 0 and _without_plan(result.stdout):
        return "no_plan"
    return {0: "ready", 1: "signed_out"}.get(result.returncode, "unknown")


def _port_open(url: str, timeout: float = 0.15) -> bool:
    import socket
    from urllib.parse import urlsplit
    parts = urlsplit(url)
    host = parts.hostname or "127.0.0.1"
    port = parts.port or 80
    try:
        with socket.create_connection((host, port), timeout=timeout):
            return True
    except OSError:
        return False


def _safe_openai(url: str) -> list[str]:
    if not _port_open(url):
        return []
    try:
        return discover_openai(url, timeout=1.0)
    except PolicyError:
        return []


def inspect(store, cfg):
    registry = adapters.registry(cfg)
    with ThreadPoolExecutor(max_workers=len(CLIENTS) + 3) as pool:
        probes = {name: pool.submit(_client_status, name, args) for name, (args, _, _) in CLIENTS.items()}
        ollama_fut = pool.submit(_safe_ollama)
        lms_fut = pool.submit(_safe_openai, LMSTUDIO_URL)
        llama_fut = pool.submit(_safe_openai, LLAMACPP_URL)
        for name, probe in probes.items():
            access.remember(name, probe.result())
        paid = [{"name": name, "status": probes[name].result(), "login": login, "install": install,
                 "enabled": cfg["allow_commercial"] and cfg["providers"].get(name, {}).get("enabled") is True,
                 "windows": windows(store, name, registry[name].family)} for name, (_, login, install) in CLIENTS.items()]
        detected = ollama_fut.result()
        lms_models = lms_fut.result()
        llama_models = llama_fut.result()
    local = [{**entry, "ready": entry["name"] in registry and local_up(registry[entry["name"]])
              and cfg["providers"].get(entry["name"], {}).get("enabled") is True} for entry in profiles(cfg)]
    detected_local = [
        {"engine": "ollama", "label": "Ollama", "style": "ollama", "url": OLLAMA_URL, "model": m}
        for m in detected
    ] + [
        {"engine": "lmstudio", "label": "LM Studio", "style": "openai", "url": LMSTUDIO_URL, "model": m}
        for m in lms_models
    ] + [
        {"engine": "llamacpp", "label": "llama.cpp", "style": "openai", "url": LLAMACPP_URL, "model": m}
        for m in llama_models
    ]
    ready = [row["name"] for row in local if row["ready"]]
    ready += [row["name"] for row in paid if row["status"] == "ready" and row["enabled"]]
    return {"clients": paid, "local": local, "detected": detected, "detected_local": detected_local,
            "ready": ready, "allow_commercial": cfg["allow_commercial"]}


def _safe_ollama() -> list[str]:
    try:
        return discover_ollama()
    except PolicyError:
        return []


def _save(path, values):
    """Update a guarded local setting after preserving its previous version."""
    raw = json.loads(path.read_text(encoding="utf-8"))
    raw.update(values)
    storage = path.parent / "backups"
    storage.mkdir(exist_ok=True)
    fd, backup = tempfile.mkstemp(dir=storage, prefix="provider-setup-", suffix=".json")
    os.close(fd)
    shutil.copyfile(path, backup)
    with tempfile.NamedTemporaryFile("w", encoding="utf-8", dir=path.parent, delete=False) as f:
        json.dump(raw, f, indent=2, ensure_ascii=False)
        f.write("\n")
    replace_file(f.name, path)


def select_local(home, model):
    if not isinstance(model, str) or not model or model not in discover_ollama():
        raise PolicyError(messages.text("err_setup_model"))
    with _SAVE_LOCK:
        cfg = load_config(home)
        entries = profiles(cfg)
        existing = next((x for x in entries if x["style"] == "ollama" and x["model"] == model
                         and x["url"] == OLLAMA_URL + "/api/chat"), None)
        if existing:
            return existing["name"]
        name = "ollama-" + hashlib.sha256(model.encode()).hexdigest()[:10]
        entries.append({"name": name, "url": OLLAMA_URL, "model": model, "style": "ollama", "vision": False})
        profiles({"local_models": entries})
        _save(home / "config.json", {"local_models": entries})
        return name


def configure_paid(home, enabled):
    if type(enabled) is not bool:
        raise PolicyError(messages.text("err_setup_paid"))
    with _SAVE_LOCK:
        load_config(home)
        _save(home / "config.json", {"allow_commercial": enabled})


def configure_language(home, value):
    if value not in ("en", "es"):
        raise PolicyError(messages.text("err_setup_language"))
    with _SAVE_LOCK:
        load_config(home)
        _save(home / "config.json", {"language": value})


def select_orchestrator(home, status, project, name):
    if name not in status["ready"]:
        raise PolicyError(messages.text("err_setup_orchestrator"))
    return orchestration.set_(home, project, cadena=[name])
