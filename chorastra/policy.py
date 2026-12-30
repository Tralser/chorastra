"""Deterministic admission policy. Denies by default and requires exact JSON booleans."""
from __future__ import annotations

import hashlib
import json
import os
import re
import tempfile
import time
from functools import lru_cache
from pathlib import Path

from . import messages

_CREDENTIAL_PARTS = frozenset({
    ".ssh", ".aws", ".gnupg", ".azure", ".kube", ".docker", "secrets", "credentials", ".state",
})
_CREDENTIAL_NAME_RE = re.compile(
    r"(^\.env|^id_(rsa|ed25519|ecdsa)|credential|secret|token|password|passwd|"
    r"\.pem$|\.key$|auth\.json$|\.netrc$|\.npmrc$|\.pypirc$)",
    re.IGNORECASE,
)


def clock_shift() -> float:
    """How far the tests move the clock of this program from the one that dates files and processes."""
    return float(os.environ.get("CHORASTRA_CLOCK_SHIFT") or 0)


def is_credential_path(path: Path) -> bool:
    """Return True if a path (resolved) looks like a credential directory, .state, or secret file."""
    resolved = path.resolve()
    parts = {part.casefold() for part in _own_parts(resolved)}
    return bool(parts & _CREDENTIAL_PARTS) or bool(_CREDENTIAL_NAME_RE.search(resolved.name))


def _own_parts(path: Path) -> tuple[str, ...]:
    """The parts of a path that tell what it is. The copy of an agent, `work/<task>`, is inside the data folder, which can
    be `.state`: that place says nothing about the files of the project."""
    copies = configured_state().resolve() / "work"
    return path.relative_to(copies).parts[1:] if copies in path.parents else path.parts


def is_attachment(path: Path) -> bool:
    """A file the user attached in the app: `adjuntos/<fingerprint>/<name>` of the data folder, which can be `.state`."""
    folder = path.parent
    return folder.parent == configured_state().resolve() / "adjuntos" and bool(re.fullmatch(r"[0-9a-f]{16}", folder.name))


def is_link(path: Path) -> bool:
    """A symbolic link or, on Windows, a junction: both can lead outside the folder that holds them."""
    return path.is_symlink() or path.is_junction()


def crosses_link(root: Path, rel: str | Path) -> bool:
    """Whether any segment of `rel` below `root` is a link, checked before the path is resolved."""
    cur = root
    for part in Path(rel).parts:
        cur = cur / part
        if is_link(cur):
            return True
    return False


def harden_posix(path: Path, mode: int) -> None:
    """Apply restrictive file/directory permissions on POSIX hosts; no-op on Windows."""
    if os.name == "nt":
        return
    try:
        os.chmod(path, mode)
    except OSError:
        pass


def replace_file(source: str | Path, target: str | Path) -> None:
    """Put a finished file in its place. On Windows an antivirus or an indexer may hold a new file for a moment."""
    for pause in (0.01, 0.03, 0.1, 0.3, 0.6) if os.name == "nt" else ():
        try:
            return os.replace(source, target)
        except PermissionError:
            time.sleep(pause)
    os.replace(source, target)


def atomic_write_bytes(target: Path, data: bytes, *, prefix: str = ".tmp.", mode: int | None = None) -> None:
    """Atomically write bytes to target using fsync and os.replace, cleaning up on failure."""
    dst = Path(target)
    dst.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=prefix, suffix=".tmp", dir=str(dst.parent))
    try:
        with os.fdopen(fd, "wb") as fh:
            fh.write(data)
            fh.flush()
            os.fsync(fh.fileno())
        replace_file(tmp_name, dst)
        if mode is not None:
            harden_posix(dst, mode)
    except Exception:
        try:
            os.unlink(tmp_name)
        except OSError:
            pass
        raise


def atomic_write_text(target: Path, text: str, *, prefix: str = ".tmp.", mode: int | None = None) -> None:
    """Atomically write UTF-8 text to target using fsync and os.replace."""
    atomic_write_bytes(target, text.encode("utf-8"), prefix=prefix, mode=mode)

DATA_CLASSES = ("public", "synthetic", "personal", "work")
DEFAULT_CONFIG = {
    "allow_commercial": False,       # global switch; must be literal true
    "auto_commercial": False,        # automatic router never chooses cloud without this
    "context_char_budget": 60000,
    "quota_reserve_pct": 5,          # below this observed %, a commercial provider stays in reserve
    "timeout_s": 600,
    "local_models": [],
    "providers": {
        "codex":    {"enabled": True,  "data": ["public", "synthetic", "personal"]},
        "agy":      {"enabled": True,  "data": ["public", "synthetic", "personal"]},
        "agy-claude": {"enabled": True, "data": ["public", "synthetic", "personal"], "auto": False},
        "claude":   {"enabled": True,  "data": ["public", "synthetic", "personal"]},
        # Third-party free cloud: disabled until its quality is measured against qwen-4b.
    },
}
# Excluded from auto mode even if config.json omits it (no measured advantage or high fixed cost); still usable with -p.
AUTO_OFF = frozenset({"qwen-iq4", "gpt-oss", "agy-claude"})


def in_auto(cfg: dict, name: str) -> bool:
    """Can the router pick this provider automatically? `providers.<n>.auto` (bool) wins; if absent, AUTO_OFF."""
    auto = (cfg.get("providers", {}).get(name) or {}).get("auto")
    return auto if type(auto) is bool else name not in AUTO_OFF


PROTECTED_SEQUENCES = (("windows", "system32"), ("windows", "syswow64"))
MAX_FILE_BYTES = 2_000_000


def checkout_root() -> Path | None:
    """Return the source checkout that contains this package, if there is one."""
    root = Path(__file__).resolve().parent.parent
    return root if (root / ".git").exists() and (root / "pyproject.toml").is_file() else None


def default_state() -> Path:
    """Keep source state alongside the checkout and installed state in user storage."""
    checkout = checkout_root()
    if checkout is not None:
        return checkout / ".state"

    if os.name == "nt":
        configured = Path(os.environ.get("LOCALAPPDATA", ""))
        base = configured if configured.is_absolute() else Path.home() / "AppData" / "Local"
        return base / "Chorastra"
    configured = Path(os.environ.get("XDG_DATA_HOME", ""))
    base = configured if configured.is_absolute() else Path.home() / ".local" / "share"
    return base / "chorastra"


def configured_state() -> Path:
    """Resolve the active data directory without creating it."""
    explicit = os.environ.get("CHORASTRA_HOME")
    return Path(explicit) if explicit else default_state()


def database_path(home: Path) -> Path:
    """Return the database path for the selected state directory."""
    return home / "chorastra.db"


@lru_cache(maxsize=32)
def _owner_rules(path: Path, mtime: int, size: int) -> dict:
    try:
        rules = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(rules, dict):
            raise ValueError("expected a JSON object")
        for key in ("components", "excluded_local_models"):
            entries = rules.get(key, [])
            if not isinstance(entries, list) or any(not isinstance(x, str) or not x for x in entries):
                raise ValueError(f"{key} must be a list of nonempty strings")
        return rules
    except (OSError, ValueError) as e:
        raise PolicyError(messages.text("err_protection_file", path=path, detail=e)) from e


def owner_restrictions(key: str) -> set[str]:
    """Combine installation restrictions with additional restrictions from a custom state directory."""
    base = default_state()
    home = configured_state()
    result = set()
    for path in {p.resolve() / "protected_paths.json" for p in (base, home)}:
        try:
            st = path.stat()
        except FileNotFoundError:
            continue
        except OSError as e:
            raise PolicyError(messages.text("err_protection_read", path=path, detail=e)) from e
        result.update(value.casefold() for value in _owner_rules(path, st.st_mtime_ns, st.st_size).get(key, ()))
    return result


def is_protected(p: Path) -> bool:
    parts = [x.casefold() for x in p.parts]
    if owner_restrictions("components").intersection(parts):
        return True
    return any(parts[i:i + len(seq)] == list(seq) for seq in PROTECTED_SEQUENCES for i in range(len(parts)))


class PolicyError(ValueError):
    pass


def load_config(home: Path) -> dict:
    p = home / "config.json"
    if not p.exists():
        p.write_text(json.dumps(DEFAULT_CONFIG, indent=2, ensure_ascii=False), encoding="utf-8")
    try:
        cfg = json.loads(p.read_text(encoding="utf-8"))
    except json.JSONDecodeError as e:
        raise PolicyError(messages.text("policy_err_config_json", error=e)) from e
    if not isinstance(cfg, dict):
        raise PolicyError(messages.text("policy_err_config_providers"))
    # Fill omitted top-level keys with safe defaults without ever weakening explicit type checks.
    defaults = json.loads(json.dumps(DEFAULT_CONFIG))
    for key, val in defaults.items():
        if key not in cfg:
            cfg[key] = val
    if not isinstance(cfg.get("providers"), dict):
        raise PolicyError(messages.text("policy_err_config_providers", cfg))
    for key in ("allow_commercial", "auto_commercial"):
        if type(cfg.get(key)) is not bool:
            raise PolicyError(messages.text("policy_err_config_bool", cfg, setting=key, value=repr(cfg.get(key))))
    cfg.setdefault("quota_reserve_pct", 5)
    # Default model by work type ("*" = any). -m always wins. Without an entry, the
    # client chooses (recorded as client choice).
    cfg.setdefault("model_defaults", {
        "claude":     {"*": "sonnet"},              # without this, the client defaulted to Opus (highest quota cost)
        "agy":        {"*": "gemini-4-hydrogen"},   # model agy picked by default; level = effort
        "agy-claude": {"*": "claude-sonnet-5-5"},
    })
    if type(cfg["quota_reserve_pct"]) not in (int, float) or not 0 <= cfg["quota_reserve_pct"] <= 100:
        raise PolicyError(messages.text("policy_err_config_reserve", cfg))
    for key in ("context_char_budget", "timeout_s"):
        if type(cfg.get(key)) not in (int, float) or cfg[key] <= 0:
            raise PolicyError(messages.text("policy_err_config_positive", cfg, setting=key))
    for name, prov in cfg["providers"].items():
        if not isinstance(prov, dict) or type(prov.get("enabled")) is not bool:
            raise PolicyError(messages.text("policy_err_provider_bool", cfg, name=name, field="enabled"))
        if "auto" in prov and type(prov["auto"]) is not bool:
            raise PolicyError(messages.text("policy_err_provider_bool", cfg, name=name, field="auto"))
        data = prov.get("data")
        if not isinstance(data, list) or any(d not in DATA_CLASSES for d in data):
            raise PolicyError(messages.text("policy_err_provider_data", cfg, name=name, classes=DATA_CLASSES))
    from .local_models import profiles
    for model in profiles(cfg):
        cfg["providers"].setdefault(model["name"], {"enabled": True, "data": list(DATA_CLASSES)})
    return cfg


def check_vision(adapter, images: int, cfg: dict | None = None) -> None:
    """Contract rule, also enforced for simulated adapters: images only go to a vision-capable adapter."""
    if images and not getattr(adapter, "vision", False):
        raise PolicyError(messages.text("policy_err_no_vision", cfg, provider=adapter.name))


def admit(cfg: dict, adapter, data_class: str, images: int = 0, *, allow_disabled_commercial: bool = False):
    """Raise PolicyError if the attempt is not authorized. No implicit exceptions.
    `images` is the number of attached images: only a vision-capable adapter may receive them."""
    if data_class not in DATA_CLASSES:
        raise PolicyError(messages.text("policy_err_unknown_data", cfg, data=repr(data_class)))
    check_vision(adapter, images, cfg)
    prov = cfg.get("providers", {}).get(adapter.name)
    if prov is None or prov.get("enabled") is not True:
        raise PolicyError(messages.text("policy_err_provider_disabled", cfg, provider=adapter.name))
    if adapter.commercial and cfg.get("allow_commercial") is not True and not allow_disabled_commercial:
        raise PolicyError(messages.text("policy_err_commercial_disabled", cfg, provider=adapter.name))
    if getattr(adapter, "cloud_free", False) and data_class not in ("public", "synthetic"):
        raise PolicyError(messages.text("policy_err_cloud_free_data", cfg, provider=adapter.name))
    if not isinstance(prov.get("data"), list) or data_class not in prov["data"]:
        raise PolicyError(messages.text("policy_err_data_not_allowed", cfg, provider=adapter.name, data=data_class))


def build_context(files: list[str], budget: int) -> tuple[str, list[dict]]:
    """Attach files (optionally `path:start-end`) with path, hash, and line range. Never truncates silently:
    if the total exceeds the budget, rejects the request and asks to split or select a narrower range."""
    parts, refs, total = [], [], 0
    for spec in files:
        path, rng = spec, None
        if ":" in spec[2:]:
            head, tail = spec.rsplit(":", 1)
            nums = tail.split("-", 1)
            if len(nums) == 2 and all(x.isascii() and x.isdigit() for x in nums):
                path, rng = head, (int(nums[0]), int(nums[1]))
        raw_p = Path(path)
        p = raw_p.resolve()
        if is_protected(raw_p) or is_protected(p):
            raise PolicyError(messages.text("err_path_protected", path=p))
        if _CREDENTIAL_NAME_RE.search(p.name) if is_attachment(p) else is_credential_path(p):
            raise PolicyError(messages.text("sec_credential_file_rejected", name=p.name))
        if not p.is_file():
            raise PolicyError(messages.text("err_not_file", path=p))
        if p.stat().st_size > MAX_FILE_BYTES:
            raise PolicyError(messages.text("err_file_big", name=p.name, limit=MAX_FILE_BYTES))
        raw = p.read_bytes()
        sha = hashlib.sha256(raw).hexdigest()[:16]
        try:
            lines = raw.decode("utf-8").splitlines()
        except UnicodeDecodeError:
            raise PolicyError(messages.text("err_not_utf8", name=p.name))
        a, b = rng if rng else (1, len(lines))
        if not (1 <= a <= b <= max(len(lines), 1)):
            raise PolicyError(messages.text("err_range", start=a, end=b, name=p.name, lines=len(lines)))
        body = "\n".join(lines[a - 1:b])
        from .bundle import contains_secret
        if contains_secret(body):
            raise PolicyError(messages.text("sec_secret_content_rejected", name=p.name))
        block = f"--- {p.name} (lines {a}-{b}, sha256:{sha}) ---\n{body}"
        total += len(block) + 2
        if total > budget:
            raise PolicyError(messages.text("err_context_budget", limit=budget, name=p.name))
        refs.append({"path": str(p), "sha256_16": sha, "lines": [a, b], "chars": len(body)})
        parts.append(block)
    return "\n\n".join(parts), refs


def prompt_sha(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()[:16]


def state_home() -> Path:
    h = configured_state()
    h.mkdir(parents=True, exist_ok=True, mode=0o700)
    harden_posix(h, 0o700)
    return h
