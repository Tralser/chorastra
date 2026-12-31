"""Build a self-contained Windows folder carrying the standalone Rust binaries.

    python packaging/windows/build.py [output folder] [--offline] [--skip-build]

Compiles `chorastra.exe` (CLI), `chorastra-app.exe` (windowless launcher) and `chorastra-native.exe` (the window) in release
mode with `--locked`, strips host user and workspace paths from compiled binaries via `--remap-path-prefix`, collects license
notices for all locked Rust dependencies, and verifies the folder against a closed file allowlist.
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
DEFAULT_OUT = ROOT / "dist" / "Chorastra"
PLATFORM = "x86_64-pc-windows-msvc"
CRATES = ("rust", "native")             # the program and its window
NOTICES = Path("packaging/windows/notices")     # the licenses of the crates that are published without them

# Where each program goes, and the folder of the crate that makes it.
PROGRAMS = {
    "bin/chorastra.exe": "rust",
    "bin/chorastra-native.exe": "native",
    "chorastra-app.exe": "rust",
}
EXPECTED_FILES = frozenset({
    *PROGRAMS,
    "chorastra.ico",
    "LICENSE",
    "THIRD_PARTY_NOTICES.txt",
})
EXPECTED_DIRS = frozenset({"bin"})


def project_version(root: Path = ROOT) -> str:
    """The version of `rust/Cargo.toml`, which the installer also carries."""
    return tomllib.loads((root / "rust" / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]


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

    # With the C runtime inside, the programs also start where nobody installed the one of Visual C++.
    flags: list[str] = ["-Ctarget-feature=+crt-static"]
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


def compile_release(root: Path = ROOT, *, offline: bool = False) -> None:
    """Compile the release programs with `--locked` and path remapping."""
    env = os.environ.copy()
    env["CARGO_ENCODED_RUSTFLAGS"] = remap_rustflags(root, env)
    env.pop("RUSTFLAGS", None)
    env.pop("CARGO_TARGET_DIR", None)
    for crate in CRATES:
        cmd = [cargo_exe(), "build", "--release", "--locked", "--manifest-path", str(root / crate / "Cargo.toml")]
        if offline:
            cmd.append("--offline")
        res = subprocess.run(cmd, cwd=root, env=env, check=False)
        if res.returncode != 0:
            raise SystemExit(f"cargo build --release --locked failed in {crate} with exit code {res.returncode}.")


def crates_inside(manifest: Path, platform: str = PLATFORM) -> dict[str, dict]:
    """The crates whose code ends in a program: not the ones that only build it, nor the macros."""
    cmd = [
        cargo_exe(),
        "metadata",
        "--offline",
        "--locked",
        "--format-version",
        "1",
        "--filter-platform",
        platform,
        "--manifest-path",
        str(manifest),
    ]
    res = subprocess.run(cmd, cwd=manifest.parent, capture_output=True, text=True, encoding="utf-8", check=False)
    if res.returncode != 0:
        detail = (res.stderr or res.stdout).strip()
        raise SystemExit(f"Could not read Rust dependency metadata: {detail}")
    meta = json.loads(res.stdout)
    packages = {pkg["id"]: pkg for pkg in meta["packages"]}
    nodes = {node["id"]: node["deps"] for node in meta["resolve"]["nodes"]}
    root = meta["resolve"]["root"]
    found, pending = {}, [root]
    while pending:
        for dep in nodes[pending.pop()]:
            pkg = packages[dep["pkg"]]
            is_macro = any("proc-macro" in target["kind"] for target in pkg["targets"])
            if dep["pkg"] in found or is_macro or all(kind["kind"] for kind in dep["dep_kinds"]):
                continue
            found[dep["pkg"]] = pkg
            pending.append(dep["pkg"])
    return found


def license_texts(pkg: dict, root: Path = ROOT) -> list[tuple[str, str]]:
    """The licenses of a crate: the files it carries, the ones kept here, or the Apache License of this program."""
    folder = Path(pkg["manifest_path"]).parent
    kept = root / NOTICES / f"{pkg['name']}.txt"
    files = {p for pattern in ("LICENSE*", "COPYING*", "NOTICE*", "fonts/*.txt") for p in folder.glob(pattern) if p.is_file()}
    if not files and kept.is_file():
        files = {kept}
    texts = [
        (file.name, file.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip())
        for file in sorted(files, key=lambda p: p.name)
    ]
    spdx = pkg.get("license") or ""
    authors = ", ".join(author.split(" <")[0] for author in pkg.get("authors") or []) or f"the authors of {pkg['name']}"
    has_own = any(file.parent == folder or file == kept for file in files)
    if not has_own and "Apache-2.0" in spdx:
        texts.insert(0, ("Apache-2.0", f"Copyright {authors}. Used under the Apache License 2.0, whose text is in the LICENSE file next to this one."))
    elif not has_own and spdx == "BSL-1.0":
        texts.insert(0, ("BSL-1.0", f"Copyright {authors}. Used under the Boost Software License 1.0: https://www.boost.org/LICENSE_1_0.txt"))
    if not texts:
        raise SystemExit(f"Missing license notice file for Rust dependency {pkg['name']} {pkg['version']}.")
    return texts


def render_third_party_notices(root: Path = ROOT, *, platform: str = PLATFORM) -> str:
    """Collect SPDX licenses and license texts of the Rust crates inside the Windows programs (no host paths)."""
    found: dict[str, dict] = {}
    for crate in CRATES:
        found |= crates_inside(root / crate / "Cargo.toml", platform)
    packages = sorted(found.values(), key=lambda pkg: (pkg["name"].lower(), pkg["version"]))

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
        lines.append("-" * 72)
        lines.append(f"{name} {ver}")
        lines.append(f"License: {spdx}")
        lines.append("")
        for title, text in license_texts(pkg, root):
            lines.append(f"--- {title} ---")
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
    if out.exists():
        if not _is_previous_build(out):
            raise SystemExit(f"{out} exists and is not a previous Chorastra build.")
        shutil.rmtree(out)

    if target_dir is None and not skip_build:
        compile_release(root, offline=offline)
    programs = {
        place: (target_dir or root / crate / "target" / "release") / Path(place).name for place, crate in PROGRAMS.items()
    }
    missing = [str(exe) for exe in programs.values() if not exe.is_file()]
    if missing:
        raise SystemExit(f"Missing release executables: {', '.join(missing)}")

    license_file = root / "LICENSE"
    if not license_file.is_file():
        raise SystemExit(f"Missing license file: {license_file}")

    notices = render_third_party_notices(root)

    (out / "bin").mkdir(parents=True)
    for place, exe in programs.items():
        shutil.copy2(exe, out / place)
    shutil.copy2(license_file, out / "LICENSE")
    (out / "THIRD_PARTY_NOTICES.txt").write_text(notices, encoding="utf-8", newline="\r\n")

    shutil.copy2(root / "rust" / "assets" / "chorastra.ico", out / "chorastra.ico")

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
