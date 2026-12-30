"""The pages and scripts of the app, as they have to be served from the files of the repository."""
from __future__ import annotations

import html
import json
import re
from pathlib import Path

FILES = Path(__file__).resolve().parents[1] / "chorastra"
OTHERS = {"/v2.js": "ui_v2.js", "/favicon.svg": "ui_favicon.svg", "/review.js": "ui_review.js", "/palette.js": "ui_palette.js", "/md.js": "ui_md.js"}
SCRIPTS = tuple(f"ui_{name}.js" for name in ("core", "sky", "score", "chat", "modes", "panels", "project", "settings", "templates", "model_preferences",
                                               "compaction", "duel", "later", "drafts", "today"))
ROUTES = {"/": "ui_v2.html", "/clasica": "ui_page.html", "/messages.js": None, **OTHERS, **{f"/{name}": name for name in SCRIPTS}}


def texts(language: str) -> dict[str, str]:
    return json.loads((FILES / f"messages_{language}.json").read_text(encoding="utf-8"))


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
        known = {**texts(language), "document_language": language}
        file = re.sub(r"\{\{([a-z0-9_]+)\}\}", lambda found: html.escape(known[found[1]], quote=True), file.decode("utf-8")).replace("\r\n", "\n").encode()
    nonce = re.search(r"'nonce-([\w-]+)'", headers.get("content-security-policy", ""))
    if nonce:
        body = body.replace(f' nonce="{nonce[1]}"'.encode(), b"", 1)
        headers["content-security-policy"] = headers["content-security-policy"].replace(nonce[1], "<nonce>")
    return status, "<the file>" if body == file else body, headers
