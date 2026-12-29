"""Build a self-contained Windows folder carrying the standalone Rust binaries.

    python packaging/windows/build.py [output folder] [--offline] [--skip-build]

Compiles `chorastra.exe` (CLI) and `chorastra-app.exe` (windowless GUI launcher) in release mode with `--locked`,
strips host user and workspace paths from compiled binaries via `--remap-path-prefix`, collects license notices for
all locked Rust dependencies, and verifies the folder against a closed file allowlist.
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[2]
MANIFEST = ROOT / "rust" / "Cargo.toml"
DEFAULT_OUT = ROOT / "dist" / "Chorastra"
DEFAULT_TARGET = ROOT / "rust" / "target" / "release"

EXPECTED_FILES = frozenset({
    "bin/chorastra.exe",
    "chorastra-app.exe",
    "chorastra.ico",
    "LICENSE",
    "THIRD_PARTY_NOTICES.txt",
})
EXPECTED_DIRS = frozenset({"bin"})


def project_version(root: Path = ROOT) -> str:
    """Return the package version after verifying `pyproject.toml` and `rust/Cargo.toml` match."""
    py_ver = tomllib.loads((root / "pyproject.toml").read_text(encoding="utf-8"))["project"]["version"]
    rs_ver = tomllib.loads((root / "rust" / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    if not isinstance(py_ver, str) or not py_ver:
        raise SystemExit("Version is missing in pyproject.toml.")
    if py_ver != rs_ver:
        raise SystemExit(f"Version mismatch: pyproject.toml has {py_ver!r}, rust/Cargo.toml has {rs_ver!r}.")
    return py_ver


def cargo_exe() -> str:
    """Locate cargo on PATH or in the standard rustup location."""
    found = shutil.which("cargo")
    if found:
        return found
    candidate = Path.home() / ".cargo" / "bin" / ("cargo.exe" if os.name == "nt" else "cargo")
    if candidate.is_file():
        return str(candidate)
    raise SystemExit("cargo was not found on PATH or in ~/.cargo/bin.")


def remap_rustflags(root: Path = ROOT, env: dict[str, str] | None = None) -> str:
    """Build `CARGO_ENCODED_RUSTFLAGS` so host user, Cargo, rustup, and checkout paths never enter release binaries."""
    env = os.environ if env is None else env
    home = Path.home().resolve()
    cargo_home = Path(env.get("CARGO_HOME") or (home / ".cargo")).resolve()
    rustup_home = Path(env.get("RUSTUP_HOME") or (home / ".rustup")).resolve()
    repo_root = root.resolve()

    sysroot: Path | None = None
    rustc = shutil.which("rustc")
    if rustc:
        probe = subprocess.run([rustc, "--print", "sysroot"], capture_output=True, text=True, check=False)
        if probe.returncode == 0 and probe.stdout.strip():
            sysroot = Path(probe.stdout.strip()).resolve()

    # rustc applies the last matching `--remap-path-prefix`, so keep broad prefixes first and specific ones last.
    pairs: list[tuple[Path, str]] = [(home, "/home")]
    if sysroot is not None:
        pairs.append((sysroot, "/rust"))
    pairs.extend([
        (rustup_home, "/rustup"),
        (cargo_home, "/cargo"),
        (repo_root, "/src"),
    ])

    flags: list[str] = []
    existing = env.get("CARGO_ENCODED_RUSTFLAGS", "")
    if existing:
        flags.extend(existing.split("\x1f"))
    elif env.get("RUSTFLAGS"):
        flags.extend(env["RUSTFLAGS"].split())

    seen: set[str] = set()
    for src, dst in pairs:
        for variant in (str(src), src.as_posix()):
            flag = f"--remap-path-prefix={variant}={dst}"
            if flag not in seen:
                seen.add(flag)
                flags.append(flag)
    return "\x1f".join(flags)


def compile_release(root: Path = ROOT, *, offline: bool = False) -> Path:
    """Compile the Rust release binaries with `--locked` and path remapping."""
    env = os.environ.copy()
    env["CARGO_ENCODED_RUSTFLAGS"] = remap_rustflags(root, env)
    env.pop("RUSTFLAGS", None)
    cmd = [cargo_exe(), "build", "--release", "--locked", "--manifest-path", str(root / "rust" / "Cargo.toml")]
    if offline:
        cmd.append("--offline")
    res = subprocess.run(cmd, cwd=root, env=env, check=False)
    if res.returncode != 0:
        raise SystemExit(f"cargo build --release --locked failed with exit code {res.returncode}.")
    return root / "rust" / "target" / "release"


def render_third_party_notices(root: Path = ROOT) -> str:
    """Collect SPDX licenses and license texts of the Rust crates inside the Windows programs (no host paths)."""
    cmd = [
        cargo_exe(),
        "metadata",
        "--offline",
        "--locked",
        "--format-version",
        "1",
        "--filter-platform",
        "x86_64-pc-windows-msvc",
        "--manifest-path",
        str(root / "rust" / "Cargo.toml"),
    ]
    res = subprocess.run(cmd, cwd=root, capture_output=True, text=True, encoding="utf-8", check=False)
    if res.returncode != 0:
        detail = (res.stderr or res.stdout).strip()
        raise SystemExit(f"Could not read Rust dependency metadata: {detail}")
    meta = json.loads(res.stdout)
    packages = sorted(
        (pkg for pkg in meta.get("packages", []) if pkg.get("name") != "chorastra"),
        key=lambda pkg: (pkg["name"].lower(), pkg["version"]),
    )
    if not packages:
        raise SystemExit("No Rust dependency metadata found in Cargo.lock.")

    lines = [
        "Chorastra Third-Party Notices (Rust Dependencies)",
        "=================================================",
        "",
        "This distribution includes compiled code from the following open-source Rust crates.",
        "",
    ]
    for pkg in packages:
        name = pkg["name"]
        ver = pkg["version"]
        spdx = pkg.get("license") or "See license text below"
        pkg_dir = Path(pkg["manifest_path"]).parent
        license_files = sorted(
            {
                p
                for pattern in ("LICENSE*", "COPYING*", "NOTICE*")
                for p in pkg_dir.glob(pattern)
                if p.is_file()
            },
            key=lambda p: p.name,
        )
        lines.append("-" * 72)
        lines.append(f"{name} {ver}")
        lines.append(f"License: {spdx}")
        lines.append("")
        if not license_files:
            raise SystemExit(f"Missing license notice file for Rust dependency {name} {ver}.")
        for lf in license_files:
            lines.append(f"--- {lf.name} ---")
            text = lf.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
            lines.append(text)
            lines.append("")
    return "\n".join(lines).rstrip() + "\n"


def _is_previous_build(out: Path) -> bool:
    """True only when `out` is empty, a legacy Python runtime build, or a previous Rust build."""
    if not out.is_dir():
        return False
    if (out / "runtime" / "chorastra-runtime.txt").is_file():
        return True
    files = {p.relative_to(out).as_posix() for p in out.rglob("*") if p.is_file()}
    dirs = {p.relative_to(out).as_posix() for p in out.rglob("*") if p.is_dir()}
    return files <= EXPECTED_FILES and dirs <= EXPECTED_DIRS


def verify_folder(out: Path) -> None:
    """Enforce the closed allowlist of distributed files and directories."""
    files = {p.relative_to(out).as_posix() for p in out.rglob("*") if p.is_file()}
    dirs = {p.relative_to(out).as_posix() for p in out.rglob("*") if p.is_dir()}
    extra_files = sorted(files - EXPECTED_FILES)
    missing_files = sorted(EXPECTED_FILES - files)
    extra_dirs = sorted(dirs - EXPECTED_DIRS)
    missing_dirs = sorted(EXPECTED_DIRS - dirs)
    problems = []
    if extra_files:
        problems.append(f"unexpected files: {', '.join(extra_files)}")
    if missing_files:
        problems.append(f"missing files: {', '.join(missing_files)}")
    if extra_dirs:
        problems.append(f"unexpected folders: {', '.join(extra_dirs)}")
    if missing_dirs:
        problems.append(f"missing folders: {', '.join(missing_dirs)}")
    if problems:
        raise SystemExit(f"Distribution folder check failed for {out}: {'; '.join(problems)}")


def build(
    out: Path,
    *,
    root: Path = ROOT,
    target_dir: Path | None = None,
    skip_build: bool = False,
    offline: bool = False,
) -> Path:
    """Create the Windows distribution folder and verify its exact closed contents."""
    if sys.platform != "win32":
        raise SystemExit("This build runs on Windows only.")
    project_version(root)
    if out.exists():
        if not _is_previous_build(out):
            raise SystemExit(f"{out} exists and is not a previous Chorastra build.")
        shutil.rmtree(out)

    release_dir = target_dir if target_dir is not None else (
        root / "rust" / "target" / "release" if skip_build else compile_release(root, offline=offline)
    )
    cli_exe = release_dir / "chorastra.exe"
    gui_exe = release_dir / "chorastra-app.exe"
    for exe in (cli_exe, gui_exe):
        if not exe.is_file():
            raise SystemExit(f"Missing release executable: {exe}")

    license_file = root / "LICENSE"
    if not license_file.is_file():
        raise SystemExit(f"Missing license file: {license_file}")

    notices = render_third_party_notices(root)

    (out / "bin").mkdir(parents=True)
    shutil.copy2(cli_exe, out / "bin" / "chorastra.exe")
    shutil.copy2(gui_exe, out / "chorastra-app.exe")
    shutil.copy2(license_file, out / "LICENSE")
    (out / "THIRD_PARTY_NOTICES.txt").write_text(notices, encoding="utf-8", newline="\r\n")

    if str(root) not in sys.path:
        sys.path.insert(0, str(root))
    from chorastra.app import write_icon
    write_icon(out / "chorastra.ico")

    verify_folder(out)
    return out


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Build the Windows distribution folder with standalone Rust binaries.")
    parser.add_argument("out", nargs="?", default=str(DEFAULT_OUT), help="Output folder (default: dist/Chorastra)")
    parser.add_argument("--offline", action="store_true", help="Pass --offline to cargo build")
    parser.add_argument("--skip-build", action="store_true", help="Reuse already compiled release executables")
    args = parser.parse_args(argv)
    folder = build(Path(args.out).resolve(), skip_build=args.skip_build, offline=args.offline)
    size = sum(f.stat().st_size for f in folder.rglob("*") if f.is_file())
    print(f"{folder} ({size / 1_000_000:.1f} MB)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
