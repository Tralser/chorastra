"""`chorastra app`: Edge --app window. Without real Edge, a simulated browser subprocess receives the same
arguments, uses the token against the server and exits; the server must shut down with it."""
import contextlib
import io
import json
import os
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import zlib
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from support_env import override_env

from chorastra import app  # noqa: E402

FAKE_BROWSER = r'''
import json, sys, urllib.request, urllib.error
from pathlib import Path
args = sys.argv[1:]
url = next(a for a in args if a.startswith("--app="))[6:]
profile = Path(next(a for a in args if a.startswith("--user-data-dir="))[16:])
base, code = url.split("#code=")
out = {"args": args}
ex = urllib.request.Request(
    base + "api/auth/exchange",
    data=json.dumps({"code": code}).encode("utf-8"),
    headers={"Content-Type": "application/json"},
)
token = json.load(urllib.request.urlopen(ex, timeout=10))["token"]
req = urllib.request.Request(base + "api/state", headers={"X-Chorastra-Token": token})
out["state_keys"] = sorted(json.load(urllib.request.urlopen(req, timeout=10)))
try:
    urllib.request.urlopen(base + "api/state", timeout=10)
    out["sin_token"] = 200
except urllib.error.HTTPError as e:
    out["sin_token"] = e.code
if "--handoff" in sys.argv[0:1] or (profile / "handoff").exists():
    (profile / "lockfile").write_text("")          # otra instancia sostiene la ventana
Path(sys.argv[0]).with_name("resultado.json").write_text(json.dumps(out))
'''


class AppBase(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.home = self.dir / "home"
        self.home.mkdir()
        self.fake = self.dir / "fake_edge.py"
        self.fake.write_text(FAKE_BROWSER, encoding="utf-8")

    def tearDown(self):
        self.tmp.cleanup()

    def popen(self, argv, *, creationflags):
        """Like Edge, but runs the simulated browser executable with the exact arguments from edge_argv."""
        self.argv = argv
        return subprocess.Popen([sys.executable, str(self.fake), *argv[1:]], creationflags=creationflags)


class TestEdgeArgs(unittest.TestCase):
    def test_app_window_isolated_profile_and_size_only_first_time(self):
        argv = app.edge_argv(Path("msedge.exe"), "http://127.0.0.1:1/#t=x", Path("p"), first_run=True)
        self.assertEqual(argv[0], "msedge.exe")
        self.assertIn("--app=http://127.0.0.1:1/#t=x", argv)
        self.assertIn(f"--user-data-dir={Path('p')}", argv)
        self.assertIn("--no-first-run", argv)
        self.assertTrue(any(a.startswith("--window-size=") for a in argv))
        again = app.edge_argv(Path("msedge.exe"), "u", Path("p"), first_run=False)
        self.assertFalse(any(a.startswith("--window-size=") for a in again))   # Edge remembers the chosen size
        self.assertFalse(any("remote-debugging" in a for a in argv + again))    # nothing that opens an extra port

    def test_find_edge_in_standard_locations(self):
        with tempfile.TemporaryDirectory() as d:
            exe = Path(d) / app.EDGE_SUBPATH
            exe.parent.mkdir(parents=True)
            exe.write_bytes(b"")
            self.assertEqual(app.find_edge({"ProgramFiles(x86)": d}, which=lambda _: None), exe)
            self.assertIsNone(app.find_edge({}, which=lambda _: None))
            self.assertEqual(app.find_edge({}, which=lambda _: "C:/x/msedge.exe"), Path("C:/x/msedge.exe"))

    def test_find_browser_cross_platform_fallbacks(self):
        self.assertEqual(
            app.find_browser({}, which=lambda n: "/usr/bin/chromium" if n == "chromium" else None, platform="linux"),
            Path("/usr/bin/chromium"),
        )
        self.assertIsNone(app.find_browser({}, which=lambda _: None, platform="linux"))
        with tempfile.TemporaryDirectory() as d:
            chrome = Path(d) / "Google" / "Chrome" / "Application" / "chrome.exe"
            chrome.parent.mkdir(parents=True)
            chrome.write_bytes(b"")
            self.assertEqual(app.find_browser({"ProgramFiles": d}, which=lambda _: None, platform="win32"), chrome)
            mac_home = Path(d) / "machome"
            mac_home.mkdir()
            self.assertEqual(
                app.find_browser({}, which=lambda n: "/opt/homebrew/bin/brave-browser" if n == "brave-browser" else None,
                                 platform="darwin", home_dir=mac_home),
                Path("/opt/homebrew/bin/brave-browser"),
            )

    def test_cross_platform_launchers_and_desktop(self):
        with tempfile.TemporaryDirectory() as d:
            folder = Path(d) / "desk"
            folder.mkdir()
            home = Path(d) / "home"
            home.mkdir()
            linux_file = app.create_shortcut(folder, home, platform="linux")
            self.assertEqual(linux_file.name, "chorastra.desktop")
            txt = linux_file.read_text(encoding="utf-8")
            self.assertIn("[Desktop Entry]", txt)
            self.assertIn("Terminal=false", txt)
            self.assertTrue((home / "chorastra.png").is_file())
            with self.assertRaises(SystemExit):
                app.create_shortcut(folder, home, platform="linux")

            mac_file = app.create_shortcut(folder, home, platform="darwin")
            self.assertEqual(mac_file.name, "Chorastra.command")
            mtxt = mac_file.read_text(encoding="utf-8")
            self.assertTrue(mtxt.startswith("#!/bin/sh\n"))
            self.assertIn("-m chorastra app", mtxt)
            with self.assertRaises(SystemExit):
                app.create_shortcut(folder, home, platform="darwin")

            self.assertEqual(app.desktop({"XDG_DESKTOP_DIR": str(folder)}, platform="linux"), folder)
            self.assertEqual(app.desktop({}, platform="darwin", home_dir=home), home / "Desktop")


class TestRunApp(AppBase):
    def test_supervisor_replaces_server_without_changing_window_session(self):
        from chorastra.app_supervisor import spawn
        from chorastra.store import Store
        from chorastra.ui import ROOT
        import urllib.request

        store = Store(self.home / "chorastra.db")
        tid, _ = store.create_task("agent", "reinicio sintético", [],
                                   meta={"project": "general", "workcopy": {
                                       "work": str(self.home / "work" / "copia"), "folder": str(ROOT), "rel": ""},
                                         "applied": {"applied": ["chorastra/app.py"]},
                                         "pruebas": {"real": {"rc": 1}}})
        store.set_task_status(tid, "completed")
        srv, _ = spawn(0, self.home)
        thread = threading.Thread(target=srv.serve_forever, daemon=True)
        thread.start()
        port = srv.server_address[1]
        pid = srv.worker.proc.pid

        def request(path, data=None):
            req = urllib.request.Request(
                f"http://127.0.0.1:{port}{path}",
                data=json.dumps(data).encode() if data is not None else None,
                headers={"X-Chorastra-Token": srv.token, "Content-Type": "application/json"})
            with urllib.request.urlopen(req, timeout=20) as reply:
                return json.load(reply)
        try:
            self.assertIn("providers", request("/api/state"))
            attachment = urllib.request.Request(
                f"http://127.0.0.1:{port}/api/attach",
                data=b"Sample attachment content",
                headers={"X-Chorastra-Token": srv.token, "X-Nombre": "sample%20notes.md",
                         "Content-Type": "application/octet-stream"},
            )
            with urllib.request.urlopen(attachment, timeout=20) as reply:
                self.assertEqual(json.load(reply)["nombre"], "sample notes.md")
            self.assertFalse(request("/api/app-restart", {"task": tid, "confirm": True})["restart"])
            self.assertEqual(srv.worker.proc.pid, pid)
            result = request("/api/app-restart", {"task": tid, "confirm": True, "force": True})
            self.assertTrue(result["ready"], result)
            self.assertNotEqual(srv.worker.proc.pid, pid)
            self.assertIn("providers", request("/api/state"))
        finally:
            srv.shutdown()
            srv.worker.stop()
            srv.server_close()

    def test_window_uses_token_and_server_closes_with_it(self):
        code = app.run_app(port=0, home=self.home, edge=Path("msedge.exe"), popen=self.popen, say=lambda *_: None)
        self.assertEqual(code, 0)
        out = json.loads((self.dir / "resultado.json").read_text())
        self.assertIn("providers", out["state_keys"])
        self.assertEqual(out["sin_token"], 403)                   # same security as `chorastra ui`
        self.assertIn(f"--user-data-dir={self.home / 'app-edge'}", self.argv)
        port = int(next(a for a in self.argv if a.startswith("--app="))[6:].split(":")[2].split("/")[0])
        with self.assertRaises(OSError):                           # server shut down when the window closes
            socket.create_connection(("127.0.0.1", port), timeout=1).close()

    @unittest.skipUnless(os.name == "nt", "el lockfile de Edge solo se usa en Windows")
    def test_waits_while_another_edge_instance_holds_the_window(self):
        profile = self.home / "app-edge"
        profile.mkdir()
        (profile / "handoff").write_text("")
        lock = profile / "lockfile"
        released = []

        def release():
            while not lock.exists():
                time.sleep(0.02)
            time.sleep(0.4)
            released.append(time.monotonic())
            lock.unlink()
        t = threading.Thread(target=release)
        t.start()
        app.run_app(port=0, home=self.home, edge=Path("msedge.exe"), popen=self.popen, poll_s=0.05,
                    say=lambda *_: None)
        done = time.monotonic()
        t.join()
        self.assertTrue(released and done >= released[0])         # did not close while the window was still alive

    def test_refuses_forbidden_port_and_missing_edge(self):
        with self.assertRaises(SystemExit):
            app.run_app(port=8080, home=self.home, edge=Path("msedge.exe"), popen=self.popen)
        with mock.patch.object(app, "find_browser", return_value=None), self.assertRaises(SystemExit) as e:
            app.run_app(port=0, home=self.home)
        self.assertIn("chorastra ui --open", str(e.exception))

    def test_second_server_cannot_share_the_port(self):
        from chorastra.ui import make_server
        first, _ = make_server(0, self.home)
        try:
            with self.assertRaises(OSError):                       # Windows: without SO_EXCLUSIVEADDRUSE it shared the port
                make_server(first.server_address[1], self.home)[0].server_close()
        finally:
            first.server_close()

    def test_busy_port_explains_instead_of_crashing(self):
        s = socket.socket()
        s.bind(("127.0.0.1", 0))
        s.listen(1)
        try:
            from chorastra import messages
            with self.assertRaises(SystemExit) as e:
                app.run_app(port=s.getsockname()[1], home=self.home, edge=Path("msedge.exe"), popen=self.popen)
            self.assertIn(messages.text("app_err_port_busy", home=self.home, port=s.getsockname()[1], error="").split("(")[0], str(e.exception))
        finally:
            s.close()


def read_png(data: bytes):
    assert data[:8] == b"\x89PNG\r\n\x1a\n"
    w = int.from_bytes(data[16:20], "big")
    pos, idat = 8, b""
    while pos < len(data):
        n = int.from_bytes(data[pos:pos + 4], "big")
        if data[pos + 4:pos + 8] == b"IDAT":
            idat += data[pos + 8:pos + 8 + n]
        pos += 12 + n
    raw = zlib.decompress(idat)
    rows = [raw[y * (w * 4 + 1) + 1:(y + 1) * (w * 4 + 1)] for y in range(w)]
    return w, lambda x, y: tuple(rows[y][x * 4:x * 4 + 4])


class TestIcon(unittest.TestCase):
    def test_ico_has_orbit_logo_in_four_sizes(self):
        with tempfile.TemporaryDirectory() as d:
            data = app.write_icon(Path(d) / "s.ico").read_bytes()
        self.assertEqual(int.from_bytes(data[4:6], "little"), 4)
        sizes = []
        for i in range(4):
            e = data[6 + 16 * i:22 + 16 * i]
            size, off = int.from_bytes(e[8:12], "little"), int.from_bytes(e[12:16], "little")
            w, px = read_png(data[off:off + size])
            sizes.append(w)
            if w == 32:
                self.assertEqual(px(0, 0)[3], 0)                          # transparent rounded corner
                self.assertEqual(px(16, 16)[:3], app.CREAM)               # core
                self.assertEqual(px(24, 7)[:3], app.AMBER)               # moon
                self.assertEqual(px(27, 10)[:3], app.BG)                  # moon outline
                self.assertEqual(px(6, 16)[:3], app.CREAM)               # ring
                self.assertEqual(px(16, 3)[:3], app.BG)                   # background
        self.assertEqual(sizes, [256, 48, 32, 16])


@unittest.skipUnless(os.name == "nt", "acceso directo .lnk solo en Windows")
class TestShortcut(AppBase):
    def test_cli_creates_shortcut_that_launches_app_and_never_overwrites(self):
        from chorastra import messages
        from chorastra.cli import main
        with override_env("CHORASTRA_HOME", str(self.home)):
            with contextlib.redirect_stdout(io.StringIO()) as out:
                self.assertEqual(main(["app", "--acceso-directo", str(self.dir)]), 0)
            self.assertIn(messages.text("cli_shortcut_created", home=self.home, path="").split(":", 1)[0], out.getvalue())
            lnk = self.dir / "Chorastra.lnk"
            read = ("[Console]::OutputEncoding = [Text.UTF8Encoding]::new(); "
                    "$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:L); "
                    "@{t=$s.TargetPath; a=$s.Arguments; w=$s.WorkingDirectory; i=$s.IconLocation; d=$s.Description} | ConvertTo-Json")
            r = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", read],
                               env={**os.environ, "L": str(lnk)}, capture_output=True, encoding="utf-8", timeout=60)
            info = json.loads(r.stdout)
            self.assertEqual(info["a"], "-B -m chorastra app")
            self.assertEqual(info["d"], messages.text("classic_title", home=self.home))
            self.assertEqual(Path(info["w"]), ROOT)
            self.assertIn(Path(info["t"]).name.lower(), {"pythonw.exe", "python.exe"})
            self.assertTrue(info["i"].startswith(str(self.home / "chorastra.ico")))
            with mock.patch.object(app, "alert") as alert:
                self.assertEqual(main(["app", "--acceso-directo", str(self.dir)]), 1)
            self.assertIn(messages.text("app_err_shortcut_exists", home=self.home, path=lnk).split(".")[0], alert.call_args[0][0])


if __name__ == "__main__":
    unittest.main()
