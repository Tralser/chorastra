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
    edge = edge or find_edge()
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
        proc = popen(edge_argv(edge, url, profile, first_run),
                     creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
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


def create_shortcut(folder: Path, home: Path, name: str = "Chorastra.lnk") -> Path:
    """Create `<folder>/Chorastra.lnk` launching Chorastra with this interpreter. Does not overwrite."""
    from . import messages
    if os.name != "nt":
        raise SystemExit(messages.text("app_err_shortcut_win", home=home))
    folder, home = Path(folder).absolute(), Path(home).absolute()
    lnk = folder / name
    if lnk.exists():
        raise SystemExit(messages.text("app_err_shortcut_exists", home=home, path=lnk))
    if not folder.is_dir():
        raise SystemExit(messages.text("app_err_folder_missing", home=home, folder=folder))
    ico = write_icon(home / "chorastra.ico")
    env = {**os.environ, "SYN_LNK": str(lnk), "SYN_EXE": str(gui_python()),
           "SYN_CWD": str(checkout_root() or home), "SYN_ICO": str(ico),
           "SYN_DESCRIPTION": messages.text("classic_title", home=home)}
    r = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", LNK_SCRIPT], env=env,
                       capture_output=True, text=True, timeout=60)
    if r.returncode or not lnk.exists():
        raise SystemExit(messages.text("app_err_shortcut_failed", home=home, detail=(r.stderr or r.stdout).strip()[:300]))
    return lnk


def desktop() -> Path:
    """Return the desktop directory reported by Windows."""
    r = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command",
                        "[Environment]::GetFolderPath('Desktop')"], capture_output=True, text=True, timeout=30)
    return Path(r.stdout.strip())


def alert(text: str) -> None:
    """Without a console under pythonw, show the error in a Windows message box."""
    if sys.stderr is not None:
        print(text, file=sys.stderr)
    elif os.name == "nt":
        import ctypes
        ctypes.windll.user32.MessageBoxW(None, text, "Chorastra", 0x10)
