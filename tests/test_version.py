"""Verify version reporting for source checkouts, installs, and app settings."""
from contextlib import redirect_stdout
import http.client
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import tomllib
import unittest
from unittest.mock import patch

from chorastra import ui, version
from ui_js_harness import node_available, run_ui_v2_probe

ROOT = Path(__file__).resolve().parents[1]


def declared_version():
    with (ROOT / "pyproject.toml").open("rb") as stream:
        return tomllib.load(stream)["project"]["version"]


class TestVersion(unittest.TestCase):
    def test_cli_reads_checkout_version_without_creating_state(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / "state"
            result = subprocess.run(
                [sys.executable, "-B", "-m", "chorastra", "--version"],
                cwd=tmp,
                env={**os.environ, "PYTHONPATH": str(ROOT), "CHORASTRA_HOME": str(home)},
                capture_output=True,
                text=True,
                timeout=8,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.strip(), f"chorastra {declared_version()}")
            self.assertFalse(home.exists())

    def test_installed_metadata_is_used_without_pyproject(self):
        from chorastra import cli

        with tempfile.TemporaryDirectory() as tmp:
            install = Path(tmp)
            info = install / "chorastra-9.8.7.dist-info"
            info.mkdir()
            (info / "METADATA").write_text("Name: chorastra\nVersion: 9.8.7\n", encoding="utf-8")
            version.project_version.cache_clear()
            self.addCleanup(version.project_version.cache_clear)
            with (
                patch.object(version, "__file__", str(install / "chorastra" / "version.py")),
                patch.object(sys, "path", [str(install), *sys.path]),
                redirect_stdout(io.StringIO()) as output,
                self.assertRaises(SystemExit) as exit_status,
            ):
                cli.main(["--version"])
            self.assertEqual(exit_status.exception.code, 0)
            self.assertEqual(output.getvalue().strip(), "chorastra 9.8.7")

    def test_app_settings_endpoint_reports_the_project_version(self):
        with tempfile.TemporaryDirectory() as tmp:
            server, _ = ui.make_server(0, Path(tmp))
            port = server.server_address[1]
            thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.02}, daemon=True)
            thread.start()
            connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
            try:
                connection.request("GET", "/api/settings?project=general", headers={"X-Chorastra-Token": server.token})
                response = connection.getresponse()
                data = json.loads(response.read())
                self.assertEqual(response.status, 200, data)
                self.assertEqual(data["version"], declared_version())
            finally:
                connection.close()
                server.shutdown()
                server.server_close()
                thread.join()

    @unittest.skipUnless(node_available(), "Node.js is required for the UI probe")
    def test_planetarium_shows_the_version_from_settings(self):
        settings = {"version": declared_version(), "proveedores": [], "modos": [],
                    "permisos": {}, "orquestacion": {"cadena": [], "ejecutores": []}}
        result = run_ui_v2_probe(f"""
            view = {{ kind: "settings", project: "general" }};
            healthBusy = true;
            settingsCache.general = {json.dumps(settings)};
            const groups = settingsEl().querySelectorAll("div").filter(node => node.className === "set");
            const group = groups.find(group => group.children.some(item => item.textContent === uiText("settings_version")));
            const label = group.children.findIndex(item => item.textContent === uiText("settings_version"));
            console.log(JSON.stringify({{ version: group.children[label + 1].textContent }}));
        """)
        self.assertEqual(result["version"], declared_version())
