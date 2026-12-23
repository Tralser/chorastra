"""Build a self-contained Windows folder: Chorastra plus a private copy of the running Python.

    python packaging/windows/build.py [output folder]

Nothing is downloaded. The result runs on a computer without Python and never touches an installed one.
`chorastra.iss` turns the folder into an installer with Inno Setup.
"""
from __future__ import annotations

import compileall
from pathlib import Path
import py_compile
import shutil
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[2]
SKIP_LIB = {"test", "idlelib", "tkinter", "turtledemo", "ensurepip", "site-packages", "__pycache__", "turtle.py",
            "pydoc_data", "venv"}
SKIP_DLL = ("_test", "_tkinter", "_ctypes_test", "tcl", "tk", "xxlimited")
LAUNCHER = """@echo off
setlocal
"%~dp0..\\runtime\\python.exe" -B -m chorastra %*
"""


def build(out: Path) -> Path:
    """Create the folder and return it. Refuses to replace one that it did not create."""
    if sys.platform != "win32":
        raise SystemExit("This build runs on Windows only.")
    project = tomllib.loads((ROOT / "pyproject.toml").read_text(encoding="utf-8"))["project"]
    base = Path(sys.base_prefix)
    runtime = out / "runtime"
    marker = runtime / "chorastra-runtime.txt"
    if out.exists():
        if not marker.is_file():
            raise SystemExit(f"{out} exists and is not a previous build.")
        shutil.rmtree(out)
    runtime.mkdir(parents=True)
    for pattern in ("python.exe", "pythonw.exe", "python3*.dll", "vcruntime*.dll", "LICENSE.txt"):
        for item in base.glob(pattern):
            shutil.copy2(item, runtime)
    shutil.copytree(base / "DLLs", runtime / "DLLs", ignore=lambda _d, names: [
        n for n in names if n.lower().startswith(SKIP_DLL) or not n.lower().endswith((".pyd", ".dll"))])
    shutil.copytree(base / "Lib", runtime / "Lib", ignore=lambda _d, names: SKIP_LIB & set(names))
    # Fixed search path, as in the official embeddable package: other installations and PYTHON* variables are ignored.
    (runtime / f"python{sys.version_info.major}{sys.version_info.minor}._pth").write_text(
        "Lib\nDLLs\nLib\\site-packages\n", encoding="ascii")
    site = runtime / "Lib" / "site-packages"
    shutil.copytree(ROOT / "chorastra", site / "chorastra", ignore=shutil.ignore_patterns("__pycache__"))
    info = site / f"chorastra-{project['version']}.dist-info"
    info.mkdir()
    (info / "METADATA").write_text(f"Metadata-Version: 2.1\nName: chorastra\nVersion: {project['version']}\n",
                                   encoding="utf-8")
    marker.write_text("Private Python runtime for Chorastra.\n", encoding="utf-8")
    # The program never writes bytecode, so ship it: startup stays fast in a read-only installation.
    compileall.compile_dir(runtime / "Lib", quiet=2, invalidation_mode=py_compile.PycInvalidationMode.UNCHECKED_HASH,
                           stripdir=str(runtime), workers=0)

    (out / "bin").mkdir()
    (out / "bin" / "chorastra.cmd").write_text(LAUNCHER, encoding="ascii", newline="\r\n")
    shutil.copy2(ROOT / "LICENSE", out)
    sys.path.insert(0, str(ROOT))
    from chorastra.app import write_icon
    write_icon(out / "chorastra.ico")
    return out


if __name__ == "__main__":
    folder = build(Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "dist" / "Chorastra").resolve())
    size = sum(f.stat().st_size for f in folder.rglob("*") if f.is_file())
    print(f"{folder} ({size / 1_000_000:.0f} MB)")
