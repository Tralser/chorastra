"""English and Spanish messages shared by the CLI and the app."""
import json
import html
import locale
import re
from functools import lru_cache
from pathlib import Path
from string import Formatter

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


class _SpanishFormatter(Formatter):
    def format_field(self, value, format_spec):
        result = super().format_field(value, format_spec)
        if isinstance(value, (int, float)) and "," in format_spec:
            return result.translate(str.maketrans(",.", ".,"))
        return result


_SPANISH_FORMATTER = _SpanishFormatter()


def text(key, config=None, home=None, **values):
    """Render a catalogued message for the given config or installation language."""
    code = language(config) if isinstance(config, dict) else installation_language(home)
    entries = catalog(code)
    if "count" in values:
        variant = f"{key}_{'one' if values['count'] == 1 else 'other'}"
        if variant in entries:
            key = variant
    template = entries[key]
    if not values:
        return template
    if code == "es":
        return _SPANISH_FORMATTER.format(template, **values)
    return template.format(**values)


def plural(key, count, config=None, home=None, **values):
    """Format singular or plural catalogue text for the supplied count."""
    return text(key, config, home, count=count, **values)


def installation_language(home=None):
    """Resolve the CLI language without creating or changing the installation config."""
    from .policy import configured_state
    home = Path(home) if home is not None else configured_state()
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
    render = (
        r"globalThis.chorastraLocale.text = (key, values = {}) => {"
        r"const messages = globalThis.chorastraLocale.messages;"
        r"const variant = key + (values.count === 1 ? '_one' : '_other');"
        r"const template = (Object.hasOwn(values, 'count') ? messages[variant] : undefined) ?? messages[key] ?? key;"
        r"return template.replace(/\{([a-z_]+)\}/g, "
        r"(marker, name) => Object.hasOwn(values, name) ? String(values[name]) : marker);};"
    )
    render += ("globalThis.chorastraLocale.plural = (key, count, values = {}) => "
               "globalThis.chorastraLocale.text(key, {...values, count});")
    return f"globalThis.chorastraLocale = {payload};\n{render}\n"
