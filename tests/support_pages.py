"""The pages and scripts of the app, as they have to be served from the files of the repository."""
from __future__ import annotations

import html
import json
import re
from pathlib import Path

FILES = Path(__file__).resolve().parents[1] / "rust" / "assets"
OTHERS = {"/v2.js": "ui_v2.js", "/favicon.svg": "ui_favicon.svg", "/review.js": "ui_review.js", "/palette.js": "ui_palette.js", "/md.js": "ui_md.js"}
SCRIPTS = tuple(f"ui_{name}.js" for name in ("core", "sky", "score", "chat", "modes", "panels", "project", "settings", "templates", "model_preferences",
                                               "compaction", "duel", "later", "drafts", "today"))
PAGE, CLASSIC, REVIEW_JS, PALETTE_JS, MD_JS = (FILES / name for name in ("ui_v2.html", "ui_page.html", "ui_review.js", "ui_palette.js", "ui_md.js"))
V2_SCRIPTS = tuple(FILES / name for name in ("ui_sky.js", *(name for name in SCRIPTS if name != "ui_sky.js"), "ui_v2.js"))       # in the order in which the page loads them
ROUTES = {"/": "ui_v2.html", "/clasica": "ui_page.html", "/messages.js": None, **OTHERS, **{f"/{name}": name for name in SCRIPTS}}


def texts(language: str) -> dict[str, str]:
    return json.loads((FILES / f"messages_{language}.json").read_text(encoding="utf-8"))


def page(template: str, language: str) -> str:
    known = {**texts(language), "document_language": language}
    return re.sub(r"\{\{([a-z0-9_]+)\}\}", lambda found: html.escape(known[found[1]], quote=True), template)


def browser_script(language: str) -> str:
    """The texts and what the page does with them, taken from the source of the program."""
    source = (FILES.parent / "src" / "server" / "pages.rs").read_text(encoding="utf-8")
    known = json.dumps({"language": language, "messages": texts(language)})
    render = "".join(re.findall(r'"(.*)"', re.search(r"const RENDER: &str = concat!\((.*?)\n    \);", source, re.S)[1]))
    return f"globalThis.chorastraLocale = {known};\n{render}\n"


def without_the_files(route: str, language: str, answer: tuple) -> tuple:
    """The answer without what comes whole from a file, which is compared with that file. So a change in a page needs no new answers."""
    status, body, headers = answer
    headers = {name: value for name, value in headers.items() if name != "content-length"}
    if route == "/messages.js":
        head, _, rest = body.decode("utf-8").partition(";\n")
        if json.loads(head.removeprefix("globalThis.chorastraLocale = ")) == {"language": language, "messages": texts(language)}:
            return status, rest, headers
        return status, body, headers
    file = (FILES / ROUTES[route]).read_bytes()
    if file.startswith(b"<!") and route != "/favicon.svg":
        file = page(file.decode("utf-8"), language).replace("\r\n", "\n").encode()
    nonce = re.search(r"'nonce-([\w-]+)'", headers.get("content-security-policy", ""))
    if nonce:
        body = body.replace(f' nonce="{nonce[1]}"'.encode(), b"", 1)
        headers["content-security-policy"] = headers["content-security-policy"].replace(nonce[1], "<nonce>")
    return status, "<the file>" if body == file else body, headers
