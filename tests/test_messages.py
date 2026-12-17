"""Check catalogue parity and guard the migrated Planetarium shell."""
import re
import ast
import json
import tempfile
import threading
import unittest
import urllib.request
from html.parser import HTMLParser
from pathlib import Path
from unittest.mock import patch

from synodia import cli, messages, provider_setup, ui
from synodia.policy import load_config


class ShellText(HTMLParser):
    """Locate text and accessible labels in static markup, excluding scripts and styles."""

    def __init__(self):
        super().__init__()
        self.ignored = False
        self.labels = []

    def handle_starttag(self, tag, attrs):
        if tag in ("style", "script"):
            self.ignored = True
        self.labels.extend(value for name, value in attrs if name in ("title", "aria-label", "placeholder") and value)

    def handle_endtag(self, tag):
        if tag in ("style", "script"):
            self.ignored = False

    def handle_data(self, data):
        if not self.ignored and data.strip():
            self.labels.append(data.strip())


class TestMessages(unittest.TestCase):
    def test_static_shells_use_catalogue_for_visible_strings(self):
        template = ui.PAGE.read_text(encoding="utf-8")
        parser = ShellText()
        parser.feed(template)
        exceptions = {"Synodia", "Alt N", "Ctrl K"}  # Brand and keyboard shortcut notation.
        strings = {value for value in parser.labels if re.search(r"[A-Za-zÀ-ÿ]", value)}
        keys = messages.catalog("en").keys()
        approved = exceptions | {"{{" + key + "}}" for key in keys}
        self.assertEqual(strings - approved, set())
        classic = ShellText()
        classic.feed(ui.CLASSIC.read_text(encoding="utf-8"))
        self.assertEqual({value for value in classic.labels if re.search(r"[A-Za-zÀ-ÿ]", value)}
                         - approved - {"synodia"}, set())
        self.assertEqual(keys, messages.catalog("es").keys())
        scripts = "\n".join(path.read_text(encoding="utf-8") for path in (ui.V2_JS, ui.REVIEW_JS, ui.MD_JS))
        self.assertEqual(set(re.findall(r'(?:uiText|reviewText|mdText)\("([a-z_]+)"', scripts)) - keys, set())
        self.assertIn("New chat", messages.page(template, "en"))
        self.assertIn("Chat nuevo", messages.page(template, "es"))

    def test_core_parser_help_uses_catalogue(self):
        tree = ast.parse(Path(cli.__file__).read_text(encoding="utf-8"))
        main = next(node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == "main")
        catalogue = messages.catalog("en")
        for keyword in (node for node in ast.walk(main) if isinstance(node, ast.keyword) and node.arg == "help"):
            self.assertIsInstance(keyword.value, ast.Subscript)
            self.assertIn(keyword.value.slice.value, catalogue)

    def test_system_language_and_explicit_setting(self):
        with patch("synodia.messages.locale.getlocale", return_value=("Spanish_Chile", "UTF-8")):
            self.assertEqual(messages.language({}), "es")
            self.assertEqual(messages.language({"language": "en"}), "en")
        with patch("synodia.messages.locale.getlocale", return_value=(None, None)):
            self.assertEqual(messages.language({}), "en")
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            provider_setup.configure_language(home, "es")
            self.assertEqual(messages.language(load_config(home)), "es")

    def test_settings_language_changes_the_served_shell_and_catalogue(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            provider_setup.configure_language(home, "en")
            server, _ = ui.make_server(0, home)
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            base = f"http://127.0.0.1:{server.server_address[1]}"
            try:
                with urllib.request.urlopen(base + "/", timeout=3) as response:
                    self.assertIn(b'<html lang="en">', response.read())
                request = urllib.request.Request(
                    base + "/api/provider-setup",
                    json.dumps({"action": "language", "language": "es"}).encode(),
                    {"Content-Type": "application/json", "X-Synodia-Token": server.token},
                )
                with urllib.request.urlopen(request, timeout=3) as response:
                    self.assertEqual(response.status, 200)
                with urllib.request.urlopen(base + "/", timeout=3) as response:
                    page = response.read()
                    self.assertIn(b'<html lang="es">', page)
                    self.assertIn(b"Chat nuevo", page)
                with urllib.request.urlopen(base + "/messages.js", timeout=3) as response:
                    self.assertIn(b'"language": "es"', response.read())
            finally:
                server.shutdown()
                server.server_close()
                thread.join()
