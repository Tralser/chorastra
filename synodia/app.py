"""`synodia app`: la interfaz en una ventana propia, sin barra del navegador (Synodia v2, paso V0; D28).

Usa el modo `--app` de Microsoft Edge, que ya viene en Windows: sin dependencias, sin toolchain y con el mismo
servidor loopback y token de `synodia ui`. Edge corre con un perfil propio en `<home>/app-edge`, así la ventana
es su propia instancia: no mezcla pestañas, extensiones ni sesión con el Edge del usuario, y su `lockfile`
(Edge lo borra al cerrarse) dice cuándo ha terminado la app aunque la ventana la haya abierto otra instancia
con el mismo perfil (medido: el segundo lanzamiento devuelve el control en 0,04 s).

El token viaja en la línea de órdenes de Edge (`--app=…#t=`): la ve el mismo usuario de Windows, que ya puede
leer `.state/`; otro usuario no. El servidor deja de atender al cerrarse la ventana.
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

from .policy import state_home
from .ui import DEFAULT_PORT, ROOT

WINDOW_SIZE = (1440, 900)
LOCK_POLL_S = 1.0          # una comprobación de existencia por segundo mientras la ventana vive: coste despreciable
EDGE_SUBPATH = Path("Microsoft") / "Edge" / "Application" / "msedge.exe"


def find_edge(env=None, which=shutil.which) -> Path | None:
    """msedge.exe en el PATH o en sus ubicaciones de instalación estándar de Windows."""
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
    """Ventana de app sin barra, perfil aislado y sin asistentes. El tamaño solo se impone la primera vez:
    después Edge recuerda el que el usuario haya elegido."""
    argv = [str(edge), f"--app={url}", f"--user-data-dir={profile}", "--no-first-run",
            "--no-default-browser-check", "--disable-sync"]
    if first_run:
        argv.append(f"--window-size={WINDOW_SIZE[0]},{WINDOW_SIZE[1]}")
    return argv


def lock_held(profile: Path) -> bool:
    """Edge mantiene `lockfile` abierto con borrado al cerrar mientras alguna ventana de ese perfil vive."""
    return os.name == "nt" and (profile / "lockfile").exists()


def run_app(port: int = DEFAULT_PORT, home: Path | None = None, edge: Path | None = None,
            popen=subprocess.Popen, poll_s: float = LOCK_POLL_S, say=print) -> int:
    edge = edge or find_edge()
    if not edge:
        raise SystemExit("No encontré Microsoft Edge (msedge.exe). Usa `synodia ui --open` para abrirla en el navegador.")
    from .app_supervisor import spawn
    home = home or state_home()
    try:
        srv, url = spawn(port, home)
    except OSError as e:
        raise SystemExit(f"No pude abrir el puerto {port}: ¿ya hay una Synodia abierta? Ciérrala o usa --port. ({e})")
    worker = threading.Thread(target=srv.serve_forever, name="synodia-app", daemon=True)
    worker.start()
    profile = home / "app-edge"
    first_run = not profile.exists()
    proc = None
    try:
        proc = popen(edge_argv(edge, url, profile, first_run),
                     creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        say(f"synodia app: ventana abierta (Edge, perfil {profile}); el servidor se cierra con la ventana.")
        proc.wait()
        while lock_held(profile):          # la ventana la sostiene otra instancia de Edge con este perfil
            time.sleep(poll_s)
    except KeyboardInterrupt:
        if proc and proc.poll() is None:
            proc.terminate()
    finally:
        srv.shutdown()
        srv.worker.stop()
        srv.server_close()
    return 0


# --- Icono «Órbita» (D24) para el acceso directo: .ico con PNG, dibujado aquí sin dependencias ---------------------

BG, AMBER, CYAN = (0x0e, 0x16, 0x21), (0xf0, 0xb0, 0x46), (0x4f, 0xd1, 0xc5)


def _logo_sample(x: float, y: float):
    """Color RGBA del logo en coordenadas 0..64, igual que ui_favicon.svg."""
    r, cx, cy = 14.0, min(max(x, 14.0), 50.0), min(max(y, 14.0), 50.0)
    if (x - cx) ** 2 + (y - cy) ** 2 > r * r or not (0 <= x <= 64 and 0 <= y <= 64):
        return (0, 0, 0, 0)
    d = ((x - 32) ** 2 + (y - 32) ** 2) ** 0.5
    m = ((x - 45.4) ** 2 + (y - 18.6) ** 2) ** 0.5
    if m <= 5:
        return (*CYAN, 255)
    if m <= 7:
        return (*BG, 255)
    if d <= 8 or abs(d - 19) <= 2.5:
        return (*AMBER, 255)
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


# --- Acceso directo ----------------------------------------------------------------------------------------------

LNK_SCRIPT = ("$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:SYN_LNK); "
              "$s.TargetPath = $env:SYN_EXE; $s.Arguments = '-B -m synodia app'; "
              "$s.WorkingDirectory = $env:SYN_ROOT; $s.IconLocation = $env:SYN_ICO + ',0'; "
              "$s.Description = 'Synodia: orquestador local'; $s.Save()")


def gui_python() -> Path:
    """pythonw.exe junto al intérprete actual: abre la app sin consola. Si no existe, el mismo python."""
    exe = Path(sys.executable)
    w = exe.with_name("pythonw.exe")
    return w if w.is_file() else exe


def create_shortcut(folder: Path, home: Path, name: str = "Synodia.lnk") -> Path:
    """Crea `<folder>/Synodia.lnk` que lanza `pythonw -B -m synodia app` desde el repo. No sobrescribe."""
    if os.name != "nt":
        raise SystemExit("El acceso directo .lnk solo existe en Windows.")
    lnk = Path(folder) / name
    if lnk.exists():
        raise SystemExit(f"Ya existe {lnk}; no lo sobrescribo. Bórralo tú si quieres recrearlo.")
    if not Path(folder).is_dir():
        raise SystemExit(f"No existe la carpeta {folder}.")
    ico = write_icon(home / "synodia.ico")
    env = {**os.environ, "SYN_LNK": str(lnk), "SYN_EXE": str(gui_python()), "SYN_ROOT": str(ROOT), "SYN_ICO": str(ico)}
    r = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", LNK_SCRIPT], env=env,
                       capture_output=True, text=True, timeout=60)
    if r.returncode or not lnk.exists():
        raise SystemExit(f"No se pudo crear el acceso directo: {(r.stderr or r.stdout).strip()[:300]}")
    return lnk


def desktop() -> Path:
    """Return the desktop directory reported by Windows."""
    r = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command",
                        "[Environment]::GetFolderPath('Desktop')"], capture_output=True, text=True, timeout=30)
    return Path(r.stdout.strip())


def alert(text: str) -> None:
    """Con pythonw no hay consola: el error se muestra en un cuadro de mensaje de Windows."""
    if sys.stderr is not None:
        print(text, file=sys.stderr)
    elif os.name == "nt":
        import ctypes
        ctypes.windll.user32.MessageBoxW(None, text, "Synodia", 0x10)
