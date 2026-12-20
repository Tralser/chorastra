"""Install Chorastra with pip in an isolated environment and exercise the installed app."""
from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import venv

ROOT = Path(__file__).resolve().parents[1]
PACKAGE_ASSETS = {".html", ".js", ".json", ".svg"}
VERIFY_APP = """
import http.client
import json
import os
from pathlib import Path
import sys
import threading

from chorastra import ui
from chorastra.policy import default_state
from chorastra.store import default_db

package = Path(ui.__file__).parent
expected = json.loads(sys.argv[1])
assert package.is_relative_to(sys.prefix), package
assert all((package / name).is_file() for name in expected)
home = Path(sys.argv[2])
assert default_state() == home
assert default_db() == home / "chorastra.db"
assert not (package.parent / ".state").exists()
key, fallback = (
    ("LOCALAPPDATA", Path.home() / "AppData" / "Local" / "Chorastra") if os.name == "nt"
    else ("XDG_DATA_HOME", Path.home() / ".local" / "share" / "chorastra")
)
previous = os.environ.pop(key)
assert default_state() == fallback
os.environ[key] = previous

server, _ = ui.make_server(0, home)
thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.02}, daemon=True)
thread.start()
connection = http.client.HTTPConnection("127.0.0.1", server.server_address[1], timeout=5)
try:
    for route in ("/", "/clasica", "/messages.js", *ui.STATIC_ASSETS):
        connection.request("GET", route)
        response = connection.getresponse()
        content = response.read()
        assert response.status == 200 and content, (route, response.status)
finally:
    connection.close()
    server.shutdown()
    server.server_close()
    thread.join()
"""
READ_SHORTCUT = """
$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:TEST_SHORTCUT)
@{Target=$s.TargetPath; Arguments=$s.Arguments; Folder=$s.WorkingDirectory; Icon=$s.IconLocation} |
    ConvertTo-Json
"""


def smoke_install(source: str) -> None:
    expected_assets = sorted(path.name for path in (ROOT / "chorastra").iterdir()
                             if path.suffix in PACKAGE_ASSETS and path.is_file())
    with tempfile.TemporaryDirectory(prefix="chorastra-install-") as tmp:
        folder = Path(tmp).resolve()
        installation = folder / "venv"
        venv.EnvBuilder(with_pip=True).create(installation)
        windows = os.name == "nt"
        scripts = installation / ("Scripts" if windows else "bin")
        python = scripts / ("python.exe" if windows else "python")
        chorastra = scripts / ("chorastra.exe" if windows else "chorastra")
        env = {**os.environ, "PYTHONUTF8": "1",
               "LOCALAPPDATA": str(folder / "user-data"), "XDG_DATA_HOME": str(folder / "user-data")}
        env["GIT_TERMINAL_PROMPT"] = "0"
        env.pop("CHORASTRA_HOME", None)
        env.pop("SYNODIA_HOME", None)
        env.pop("PYTHONPATH", None)
        home = folder / "user-data" / ("Chorastra" if windows else "chorastra")

        def run(*args, **kw):
            try:
                return subprocess.run(args, cwd=folder, env=env, text=True, encoding="utf-8",
                                      check=True, timeout=120, **kw)
            except subprocess.CalledProcessError as error:
                if error.stderr:
                    print(error.stderr, file=sys.stderr)
                raise

        if Path(source).is_dir():
            checkout = Path(source)
            build = folder / "source"
            build.mkdir()
            for name in ("pyproject.toml", "README.md", "LICENSE"):
                shutil.copy2(checkout / name, build)
            shutil.copytree(checkout / "chorastra", build / "chorastra", ignore=shutil.ignore_patterns("__pycache__"))
            shutil.copytree(checkout / "synodia", build / "synodia", ignore=shutil.ignore_patterns("__pycache__"))
            source = str(build)
        run(python, "-m", "pip", "--disable-pip-version-check", "install", "--no-deps", source)
        run(chorastra, "--version")
        run(chorastra, "settings", "language", "en")
        legacy = scripts / ("synodia.exe" if windows else "synodia")
        legacy_version = run(legacy, "--version", capture_output=True)
        assert legacy_version.stdout.startswith("chorastra "), legacy_version.stdout
        assert "deprecated" in legacy_version.stderr, legacy_version.stderr
        run(chorastra, "ask", "Installation smoke test", "-p", "fake", "--json", capture_output=True)
        run(chorastra, "handoff", "--write", capture_output=True)
        assert (home / "RELEVO.md").is_file()
        assert (home / "config.json").is_file()
        assert (home / "chorastra.db").is_file()
        run(python, "-B", "-c", VERIFY_APP, json.dumps(expected_assets), str(home))

        if windows:
            desktop = folder / "desktop"
            desktop.mkdir()
            link = desktop / "Chorastra.lnk"
            powershell = ["powershell", "-NoProfile", "-NonInteractive", "-Command"]
            run(chorastra, "app", "--shortcut", desktop)
            env["TEST_SHORTCUT"] = str(link)
            info = json.loads(run(*powershell, READ_SHORTCUT, capture_output=True).stdout)
            assert Path(info["Target"]) == scripts / "pythonw.exe", info
            assert info["Arguments"] == "-B -m chorastra app", info
            assert Path(info["Folder"]) == home, info
            assert Path(info["Icon"].rsplit(",", 1)[0]) == home / "chorastra.ico", info
            assert (home / "chorastra.ico").read_bytes().startswith(b"\x00\x00\x01\x00")

    print(f"Verified {len(expected_assets)} packaged assets, a fake CLI query and per-user state.")


if __name__ == "__main__":
    smoke_install(sys.argv[1] if len(sys.argv) > 1 else os.environ.get("INSTALL_SOURCE", str(ROOT)))
