"""English and Spanish messages shared by the CLI and the app."""
import json
import html
import locale
import os
import re
from functools import lru_cache
from pathlib import Path

_PLACEHOLDER = re.compile(r"\{\{([a-z][a-z0-9_]*)\}\}")


def language(config):
    choice = config.get("language")
    if choice in ("en", "es"):
        return choice
    system_locale = (locale.getlocale()[0] or "").lower()
    return "es" if system_locale.startswith(("es", "spanish")) else "en"


@lru_cache(maxsize=2)
def catalog(code):
    code = code if code in ("en", "es") else "en"
    return json.loads(Path(__file__).with_name(f"messages_{code}.json").read_text(encoding="utf-8"))


def message(config, key):
    return catalog(language(config))[key]


def text(key, config=None, home=None, **values):
    """Render a catalogued message for the given config or installation language."""
    code = language(config) if isinstance(config, dict) else installation_language(home)
    template = catalog(code)[key]
    return template.format(**values) if values else template


def installation_language(home=None):
    """Resolve the CLI language without creating or changing the installation config."""
    from .policy import default_state
    home = Path(home if home is not None else os.environ.get("SYNODIA_HOME") or default_state())
    try:
        config = json.loads((home / "config.json").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        config = {}
    return language(config if isinstance(config, dict) else {})


def page(template, code):
    messages = {**catalog(code), "document_language": code}
    return _PLACEHOLDER.sub(lambda match: html.escape(messages[match[1]], quote=True), template)


def browser_script(code):
    payload = json.dumps({"language": code, "messages": catalog(code)}, ensure_ascii=True)
    render = (r"globalThis.synodiaLocale.text = (key, values = {}) => "
              r"(globalThis.synodiaLocale.messages[key] ?? key).replace(/\{([a-z_]+)\}/g, "
              r"(marker, name) => Object.hasOwn(values, name) ? String(values[name]) : marker);")
    return f"globalThis.synodiaLocale = {payload};\n{render}\n"
