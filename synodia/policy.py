"""Política de admisión determinista. Deniega por defecto y exige booleanos JSON exactos."""
from __future__ import annotations

import hashlib
import json
import os
from functools import lru_cache
from pathlib import Path

DATA_CLASSES = ("public", "synthetic", "personal", "work")
DEFAULT_CONFIG = {
    "allow_commercial": False,       # interruptor global; debe ser true literal
    "auto_commercial": False,        # el enrutador automático nunca elige nube sin esto
    "context_char_budget": 60000,
    "quota_reserve_pct": 5,          # bajo este % observado, un proveedor comercial queda en reserva
    "timeout_s": 600,
    "local_models": [],
    "providers": {
        "codex":    {"enabled": True,  "data": ["public", "synthetic", "personal"]},
        "agy":      {"enabled": True,  "data": ["public", "synthetic", "personal"]},
        "agy-claude": {"enabled": True, "data": ["public", "synthetic", "personal"], "auto": False},
        "claude":   {"enabled": True,  "data": ["public", "synthetic", "personal"]},
        # Nube gratuita de terceros: apagada hasta medir su calidad frente a qwen-4b (D27).
    },
}
# D27: fuera del modo auto aunque config.json no lo diga (sin ventaja medida o fijo caro); siguen con -p.
AUTO_OFF = frozenset({"qwen-iq4", "gpt-oss", "agy-claude"})


def in_auto(cfg: dict, name: str) -> bool:
    """¿Puede el enrutador elegirlo solo? `providers.<n>.auto` (booleano) manda; si falta, AUTO_OFF."""
    auto = (cfg.get("providers", {}).get(name) or {}).get("auto")
    return auto if type(auto) is bool else name not in AUTO_OFF


PROTECTED_SEQUENCES = (("windows", "system32"), ("windows", "syswow64"))
MAX_FILE_BYTES = 2_000_000


def default_state() -> Path:
    return Path(__file__).resolve().parent.parent / ".state"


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
        raise PolicyError(f"Invalid local protection file {path}: {e}") from e


def owner_restrictions(key: str) -> set[str]:
    """Combine installation restrictions with additional restrictions from a custom state directory."""
    base = default_state()
    home = Path(os.environ.get("SYNODIA_HOME") or base)
    result = set()
    for path in {p.resolve() / "protected_paths.json" for p in (base, home)}:
        try:
            st = path.stat()
        except FileNotFoundError:
            continue
        except OSError as e:
            raise PolicyError(f"Cannot read local protection file {path}: {e}") from e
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
    cfg = json.loads(p.read_text(encoding="utf-8"))
    if not isinstance(cfg, dict) or not isinstance(cfg.get("providers"), dict):
        raise PolicyError("config.json debe ser un objeto con 'providers' como objeto")
    for key in ("allow_commercial", "auto_commercial"):
        if type(cfg.get(key)) is not bool:
            raise PolicyError(f"config.{key} debe ser true o false (JSON), no {cfg.get(key)!r}")
    cfg.setdefault("quota_reserve_pct", 5)
    # D20: modelo por defecto según tipo de trabajo ("*" = cualquiera). -m siempre manda. Sin entrada, el
    # cliente elige (y queda registrado como "elección del cliente").
    cfg.setdefault("model_defaults", {
        "claude":     {"*": "sonnet"},              # sin esto, el cliente usaba Opus (el más caro en cuota)
        "agy":        {"*": "gemini-4-hydrogen"},   # el que agy elegía solo; nivel = esfuerzo
        "agy-claude": {"*": "claude-sonnet-5-5"},
    })
    if type(cfg["quota_reserve_pct"]) not in (int, float) or not 0 <= cfg["quota_reserve_pct"] <= 100:
        raise PolicyError("config.quota_reserve_pct debe ser un número entre 0 y 100")
    for key in ("context_char_budget", "timeout_s"):
        if type(cfg.get(key)) not in (int, float) or cfg[key] <= 0:
            raise PolicyError(f"config.{key} debe ser un número positivo")
    for name, prov in cfg["providers"].items():
        if not isinstance(prov, dict) or type(prov.get("enabled")) is not bool:
            raise PolicyError(f"providers.{name}.enabled debe ser booleano JSON")
        if "auto" in prov and type(prov["auto"]) is not bool:
            raise PolicyError(f"providers.{name}.auto debe ser booleano JSON")
        data = prov.get("data")
        if not isinstance(data, list) or any(d not in DATA_CLASSES for d in data):
            raise PolicyError(f"providers.{name}.data debe ser una lista de {DATA_CLASSES}")
    from .local_models import profiles
    for model in profiles(cfg):
        cfg["providers"].setdefault(model["name"], {"enabled": True, "data": list(DATA_CLASSES)})
    return cfg


def check_vision(adapter, images: int) -> None:
    """Regla de contrato, también para los simulados: las imágenes solo van a un adaptador con visión."""
    if images and not getattr(adapter, "vision", False):
        raise PolicyError(f"{adapter.name} no tiene visión: no recibe imágenes")


def admit(cfg: dict, adapter, data_class: str, images: int = 0):
    """Lanza PolicyError si el intento no está autorizado. No hay excepciones implícitas.
    `images` es el número de imágenes adjuntas: solo las recibe un adaptador con visión."""
    if data_class not in DATA_CLASSES:
        raise PolicyError(f"Clasificación de datos desconocida: {data_class!r}")
    check_vision(adapter, images)
    prov = cfg.get("providers", {}).get(adapter.name)
    if prov is None or prov.get("enabled") is not True:
        raise PolicyError(f"Proveedor {adapter.name} no habilitado en config.json")
    if adapter.commercial and cfg.get("allow_commercial") is not True:
        raise PolicyError(f"{adapter.name} es comercial y config.allow_commercial no es true")
    if getattr(adapter, "cloud_free", False) and data_class not in ("public", "synthetic"):
        raise PolicyError(f"{adapter.name} es nube gratuita de terceros: solo datos públicos o sintéticos")
    if not isinstance(prov.get("data"), list) or data_class not in prov["data"]:
        raise PolicyError(f"{adapter.name} no admite datos '{data_class}'")


def build_context(files: list[str], budget: int) -> tuple[str, list[dict]]:
    """Adjunta archivos (opcionalmente `ruta:ini-fin`) con ruta, hash y rango. Nunca trunca en silencio:
    si el total excede el presupuesto, se rechaza y se pide dividir o seleccionar mejor."""
    parts, refs, total = [], [], 0
    for spec in files:
        path, rng = spec, None
        if ":" in spec[2:]:
            head, tail = spec.rsplit(":", 1)
            nums = tail.split("-", 1)
            if len(nums) == 2 and all(x.isascii() and x.isdigit() for x in nums):
                path, rng = head, (int(nums[0]), int(nums[1]))
        p = Path(path).resolve()
        if is_protected(p):
            raise PolicyError(f"Ruta protegida: {p}")
        if not p.is_file():
            raise PolicyError(f"No es un archivo: {p}")
        if p.stat().st_size > MAX_FILE_BYTES:
            raise PolicyError(f"{p.name} supera {MAX_FILE_BYTES} bytes; adjunta un rango.")
        raw = p.read_bytes()
        sha = hashlib.sha256(raw).hexdigest()[:16]
        try:
            lines = raw.decode("utf-8").splitlines()
        except UnicodeDecodeError:
            raise PolicyError(f"{p.name} no es texto UTF-8; no se adjunta alterado.")
        a, b = rng if rng else (1, len(lines))
        if not (1 <= a <= b <= max(len(lines), 1)):
            raise PolicyError(f"Rango {a}-{b} inválido para {p.name} ({len(lines)} líneas).")
        body = "\n".join(lines[a - 1:b])
        block = f"--- {p.name} (líneas {a}-{b}, sha256:{sha}) ---\n{body}"
        total += len(block) + 2
        if total > budget:
            raise PolicyError(f"El contexto excede {budget} caracteres en {p.name}; selecciona rangos o divide.")
        refs.append({"path": str(p), "sha256_16": sha, "lines": [a, b], "chars": len(body)})
        parts.append(block)
    return "\n\n".join(parts), refs


def prompt_sha(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()[:16]


def state_home() -> Path:
    h = Path(os.environ.get("SYNODIA_HOME") or default_state())
    h.mkdir(parents=True, exist_ok=True)
    return h
