"""`chorastra app`: the UI in its own window without browser chrome.

Uses Microsoft Edge's `--app` mode, which ships with Windows: no extra dependencies, no toolchain,
and the same loopback server and token as `chorastra ui`. Edge runs with its own profile in `<home>/app-edge`,
so the window is an isolated instance: it does not share tabs, extensions, or session with the user's Edge,
and its `lockfile` (removed by Edge on close) tells when the app has finished even if another instance
opened the window under the same profile (measured: a second launch returns control in 0.04 s).

A short-lived, single-use bootstrap code (`--app=…#code=`) is exchanged once for the session token in memory, so the
session token never appears on Edge's command line. The server shuts down when the window closes.
"""
from __future__ import annotations

import os
import shlex
import shutil
import struct
import subprocess
import sys
import threading
import time
import zlib
from pathlib import Path

from .policy import checkout_root, state_home

DEFAULT_PORT = 18800

WINDOW_SIZE = (1440, 900)
LOCK_POLL_S = 1.0          # one existence check per second while the window is open: negligible cost
EDGE_SUBPATH = Path("Microsoft") / "Edge" / "Application" / "msedge.exe"
WIN_BROWSER_SUBPATHS = (
    EDGE_SUBPATH,
    Path("Google") / "Chrome" / "Application" / "chrome.exe",
    Path("BraveSoftware") / "Brave-Browser" / "Application" / "brave.exe",
    Path("Chromium") / "Application" / "chrome.exe",
)
MAC_BROWSER_PATHS = (
    Path("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
    Path("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
    Path("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"),
    Path("/Applications/Chromium.app/Contents/MacOS/Chromium"),
)
POSIX_BROWSER_NAMES = (
    "microsoft-edge",
    "microsoft-edge-stable",
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "brave-browser",
    "brave",
)


def find_edge(env=None, which=shutil.which) -> Path | None:
    """Find msedge.exe on PATH or in standard Windows install locations."""
    env = os.environ if env is None else env
    hit = which("msedge")
    if hit:
        return Path(hit)
    for var in ("ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"):
        base = env.get(var)
        if base and (Path(base) / EDGE_SUBPATH).is_file():
            return Path(base) / EDGE_SUBPATH
    return None


def find_browser(env=None, which=shutil.which, platform: str | None = None, home_dir: Path | None = None) -> Path | None:
    """Find a Chromium-family browser supporting --app mode across Windows, macOS, and Linux."""
    env = os.environ if env is None else env
    plat = sys.platform if platform is None else platform
    edge = find_edge(env, which)
    if edge:
        return edge
    if plat == "win32":
        for var in ("ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"):
            base = env.get(var)
            if not base:
                continue
            for rel in WIN_BROWSER_SUBPATHS:
                cand = Path(base) / rel
                if cand.is_file():
                    return cand
        for name in ("chrome", "brave", "chromium"):
            hit = which(name)
            if hit:
                return Path(hit)
        return None
    if plat == "darwin":
        user_home = Path.home() if home_dir is None else home_dir
        for cand in (*MAC_BROWSER_PATHS, *(user_home / p.relative_to("/") for p in MAC_BROWSER_PATHS)):
            if cand.is_file():
                return cand
    for name in POSIX_BROWSER_NAMES:
        hit = which(name)
        if hit:
            return Path(hit)
    return None


def edge_argv(edge: Path, url: str, profile: Path, first_run: bool) -> list[str]:
    """Chromeless app window with isolated profile and no onboarding prompts. Window size is enforced
    only on first run; afterwards Edge remembers the user's choice."""
    argv = [str(edge), f"--app={url}", f"--user-data-dir={profile}", "--no-first-run",
            "--no-default-browser-check", "--disable-sync"]
    if first_run:
        argv.append(f"--window-size={WINDOW_SIZE[0]},{WINDOW_SIZE[1]}")
    return argv


def lock_held(profile: Path) -> bool:
    """Edge keeps `lockfile` open with delete-on-close while any window for this profile is alive."""
    return os.name == "nt" and (profile / "lockfile").exists()


def run_app(port: int = DEFAULT_PORT, home: Path | None = None, edge: Path | None = None,
            popen=subprocess.Popen, poll_s: float = LOCK_POLL_S, say=print) -> int:
    from . import messages
    home = home or state_home()
    edge = edge or find_browser()
    if not edge:
        raise SystemExit(messages.text("app_err_no_edge", home=home))
    from .app_supervisor import spawn
    try:
        srv, url = spawn(port, home)
    except OSError as e:
        raise SystemExit(messages.text("app_err_port_busy", home=home, port=port, error=e))
    worker = threading.Thread(target=srv.serve_forever, name="chorastra-app", daemon=True)
    worker.start()
    profile = home / "app-edge"
    first_run = not profile.exists()
    proc = None
    try:
        kwargs = {"creationflags": getattr(subprocess, "CREATE_NO_WINDOW", 0)} if os.name == "nt" else {}
        proc = popen(edge_argv(edge, url, profile, first_run), **kwargs)
        say(messages.text("app_window_opened", home=home, profile=profile))
        proc.wait()
        while lock_held(profile):          # window is held by another Edge instance using this profile
            time.sleep(poll_s)
    except KeyboardInterrupt:
        if proc and proc.poll() is None:
            proc.terminate()
    finally:
        srv.shutdown()
        srv.worker.stop()
        srv.server_close()
    return 0


# --- "Orbit" icon for the shortcut: PNG-backed .ico, rendered here with no dependencies --------------------------

BG, CREAM, AMBER = (0x0c, 0x13, 0x24), (0xe8, 0xe1, 0xd2), (0xf0, 0xb0, 0x46)


def _logo_sample(x: float, y: float):
    """RGBA color of the logo in 0..64 coordinates, matching ui_favicon.svg."""
    r, cx, cy = 14.0, min(max(x, 14.0), 50.0), min(max(y, 14.0), 50.0)
    if (x - cx) ** 2 + (y - cy) ** 2 > r * r or not (0 <= x <= 64 and 0 <= y <= 64):
        return (0, 0, 0, 0)
    d = ((x - 32) ** 2 + (y - 32) ** 2) ** 0.5
    m = ((x - 48.6) ** 2 + (y - 15.4) ** 2) ** 0.5
    if m <= 6.6:
        return (*AMBER, 255)
    if m <= 9.6:
        return (*BG, 255)
    if d <= 6.5 or abs(d - 19.5) <= 4:
        return (*CREAM, 255)
    return (*BG, 255)


def logo_rgba(size: int, ss: int = 3) -> bytes:
    out = bytearray()
    k = 64.0 / size
    for py in range(size):
        for px in range(size):
            acc = [0, 0, 0, 0]
            for sy in range(ss):
                for sx in range(ss):
                    c = _logo_sample((px + (sx + .5) / ss) * k, (py + (sy + .5) / ss) * k)
                    for i in range(3):
                        acc[i] += c[i] * c[3]
                    acc[3] += c[3]
            a = acc[3]
            out += bytes([round(acc[0] / a), round(acc[1] / a), round(acc[2] / a), round(a / (ss * ss))] if a else [0] * 4)
    return bytes(out)


def png(size: int, rgba: bytes) -> bytes:
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xffffffff)
    rows = b"".join(b"\0" + rgba[y * size * 4:(y + 1) * size * 4] for y in range(size))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b""))


def write_icon(path: Path, sizes=(256, 48, 32, 16)) -> Path:
    images = [png(s, logo_rgba(s)) for s in sizes]
    head = struct.pack("<HHH", 0, 1, len(images))
    offset, entries = 6 + 16 * len(images), b""
    for s, data in zip(sizes, images):
        entries += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(head + entries + b"".join(images))
    return path


# --- Shortcut ----------------------------------------------------------------------------------------------------

LNK_SCRIPT = ("$ErrorActionPreference = 'Stop'; "
              "$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:SYN_LNK); "
              "$s.TargetPath = $env:SYN_EXE; $s.Arguments = '-B -m chorastra app'; "
              "$s.WorkingDirectory = $env:SYN_CWD; $s.IconLocation = $env:SYN_ICO + ',0'; "
              "$s.Description = $env:SYN_DESCRIPTION; $s.Save()")


def gui_python() -> Path:
    """pythonw.exe next to the current interpreter: opens the app without a console. Falls back to python."""
    exe = Path(sys.executable)
    w = exe.with_name("pythonw.exe")
    return w if w.is_file() else exe


def write_icon_png(path: Path, size: int = 256) -> Path:
    """Write a standalone PNG icon for Linux desktop launchers."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(png(size, logo_rgba(size)))
    return path


def create_shortcut(folder: Path, home: Path, name: str | None = None, *, platform: str | None = None) -> Path:
    """Create a native launcher in `folder` (.lnk on Windows, .desktop on Linux, .command on macOS). Never overwrites."""
    from . import messages
    plat = sys.platform if platform is None else platform
    folder, home = Path(folder).absolute(), Path(home).absolute()
    if not folder.is_dir():
        raise SystemExit(messages.text("app_err_folder_missing", home=home, folder=folder))
    cwd = checkout_root() or home
    if plat == "win32":
        target_name = name or "Chorastra.lnk"
        lnk = folder / target_name
        if lnk.exists():
            raise SystemExit(messages.text("app_err_shortcut_exists", home=home, path=lnk))
        ico = write_icon(home / "chorastra.ico")
        env = {**os.environ, "SYN_LNK": str(lnk), "SYN_EXE": str(gui_python()),
               "SYN_CWD": str(cwd), "SYN_ICO": str(ico),
               "SYN_DESCRIPTION": messages.text("classic_title", home=home)}
        r = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", LNK_SCRIPT], env=env,
                           capture_output=True, text=True, timeout=60)
        if r.returncode or not lnk.exists():
            raise SystemExit(messages.text("app_err_shortcut_failed", home=home, detail=(r.stderr or r.stdout).strip()[:300]))
        return lnk
    if plat.startswith("linux"):
        target_name = name or "chorastra.desktop"
        desktop_file = folder / target_name
        if desktop_file.exists():
            raise SystemExit(messages.text("app_err_shortcut_exists", home=home, path=desktop_file))
        icon_path = write_icon_png(home / "chorastra.png")
        exec_cmd = " ".join(shlex.quote(part) for part in (sys.executable, "-B", "-m", "chorastra", "app"))
        body = (
            "[Desktop Entry]\n"
            "Type=Application\n"
            "Name=Chorastra\n"
            f"Comment={messages.text('classic_title', home=home)}\n"
            f"Exec={exec_cmd}\n"
            f"Path={cwd}\n"
            f"Icon={icon_path}\n"
            "Terminal=false\n"
            "Categories=Development;Utility;\n"
        )
        desktop_file.write_text(body, encoding="utf-8")
        try:
            os.chmod(desktop_file, 0o755)
        except OSError:
            pass
        return desktop_file
    if plat == "darwin":
        target_name = name or "Chorastra.command"
        script = folder / target_name
        if script.exists():
            raise SystemExit(messages.text("app_err_shortcut_exists", home=home, path=script))
        cmd = " ".join(shlex.quote(part) for part in (sys.executable, "-B", "-m", "chorastra", "app"))
        body = (
            "#!/bin/sh\n"
            f"cd {shlex.quote(str(cwd))} || exit 1\n"
            f"exec {cmd}\n"
        )
        script.write_text(body, encoding="utf-8")
        try:
            os.chmod(script, 0o755)
        except OSError:
            pass
        return script
    raise SystemExit(messages.text("app_err_shortcut_win", home=home))


def desktop(env=None, *, platform: str | None = None, home_dir: Path | None = None) -> Path:
    """Return the user's desktop directory on Windows, Linux, or macOS."""
    env = os.environ if env is None else env
    plat = sys.platform if platform is None else platform
    if plat == "win32":
        r = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command",
                            "[Environment]::GetFolderPath('Desktop')"], capture_output=True, text=True, timeout=30)
        return Path(r.stdout.strip())
    user_home = Path.home() if home_dir is None else home_dir
    if plat.startswith("linux"):
        xdg = env.get("XDG_DESKTOP_DIR")
        if xdg:
            return Path(xdg)
        dirs_file = user_home / ".config" / "user-dirs.dirs"
        if dirs_file.is_file():
            for line in dirs_file.read_text(encoding="utf-8", errors="replace").splitlines():
                if line.startswith("XDG_DESKTOP_DIR="):
                    val = line.split("=", 1)[1].strip().strip('"')
                    return Path(val.replace("$HOME", str(user_home)))
    return user_home / "Desktop"


def alert(text: str) -> None:
    """Without a console under pythonw, show the error in a Windows message box."""
    if sys.stderr is not None:
        print(text, file=sys.stderr)
    elif os.name == "nt":
        import ctypes
        ctypes.windll.user32.MessageBoxW(None, text, "Chorastra", 0x10)
