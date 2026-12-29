"""Local verification of the Windows Rust distribution build, PE headers, path hygiene, and installer metadata."""
from __future__ import annotations

import importlib.util
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]
BUILD_SCRIPT = ROOT / "packaging" / "windows" / "build.py"
ISS_FILE = ROOT / "packaging" / "windows" / "chorastra.iss"
WORKFLOW_FILE = ROOT / ".github" / "workflows" / "windows-installer.yml"
LAUNCHER_SRC = ROOT / "rust" / "src" / "bin" / "chorastra-app.rs"

IMAGE_SUBSYSTEM_WINDOWS_GUI = 2
IMAGE_SUBSYSTEM_WINDOWS_CUI = 3
GENERIC_USERNAMES = frozenset({
    "admin", "app", "build", "ci", "code", "data", "dev", "home",
    "root", "runner", "rust", "test", "user",
})


def _load_build_module():
    spec = importlib.util.spec_from_file_location("chorastra_win_build", BUILD_SCRIPT)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def read_pe_subsystem(path: Path) -> tuple[int, int]:
    """Read (optional_header_magic, subsystem) directly from a Windows PE executable header."""
    data = path.read_bytes()
    if len(data) < 0x40 or data[:2] != b"MZ":
        raise ValueError(f"{path} is not a DOS/PE executable (missing MZ header)")
    pe_offset = struct.unpack_from("<I", data, 0x3C)[0]
    if pe_offset + 24 + 70 > len(data) or data[pe_offset : pe_offset + 4] != b"PE\x00\x00":
        raise ValueError(f"{path} is missing the PE signature")
    opt_offset = pe_offset + 24
    magic = struct.unpack_from("<H", data, opt_offset)[0]
    if magic not in (0x10B, 0x20B):
        raise ValueError(f"{path} has unknown PE optional header magic 0x{magic:x}")
    subsystem = struct.unpack_from("<H", data, opt_offset + 68)[0]
    return magic, subsystem


def _byte_needles(text: str) -> list[tuple[str, bytes]]:
    low = text.lower()
    return [
        (f"ascii:{text}", low.encode("utf-8")),
        (f"utf16le:{text}", low.encode("utf-16le")),
    ]


def _scan_personal_paths(folder: Path) -> list[str]:
    """Search every file in `folder` for host user, workspace, Cargo, or rustup paths."""
    home = Path.home().resolve()
    repo = ROOT.resolve()
    user = home.name
    raw_terms = [
        str(home),
        home.as_posix(),
        str(repo),
        repo.as_posix(),
        "\\.cargo\\",
        "/.cargo/",
        "\\.rustup\\",
        "/.rustup/",
        "c:\\users\\",
        "c:/users/",
        f"\\users\\{user}",
        f"/users/{user}",
        f"/home/{user}",
    ]
    if len(user) >= 4 and user.lower() not in GENERIC_USERNAMES:
        raw_terms.append(user)

    needles: list[tuple[str, bytes]] = []
    seen: set[bytes] = set()
    for term in raw_terms:
        for label, pat in _byte_needles(term):
            if pat not in seen:
                seen.add(pat)
                needles.append((label, pat))

    hits: list[str] = []
    for file in sorted(folder.rglob("*")):
        if not file.is_file():
            continue
        blob = file.read_bytes()
        # Lowercase ASCII bytes in place for case-insensitive matching across ASCII and UTF-16LE.
        lowered = bytes(b + 32 if 65 <= b <= 90 else b for b in blob)
        rel = file.relative_to(folder).as_posix()
        for label, pat in needles:
            if pat in lowered:
                hits.append(f"{rel} matched {label}")
    return hits


def _need_crates(build) -> None:
    """Skip without the crates that the programs use, which the tests never download."""
    try:
        cargo = build.cargo_exe()
    except SystemExit as error:
        raise unittest.SkipTest(str(error)) from None
    known = subprocess.run([cargo, "metadata", "--offline", "--locked", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-msvc",
                            "--manifest-path", str(ROOT / "rust" / "Cargo.toml")], capture_output=True)
    if known.returncode:
        raise unittest.SkipTest("The crates of the Rust program are not on this computer")


def _windows_crates(cargo: str) -> set[str]:
    """The crates that Cargo puts in the Windows programs."""
    tree = subprocess.run(
        [cargo, "tree", "--offline", "--locked", "--target", "x86_64-pc-windows-msvc", "--edges", "normal", "--prefix", "none",
         "--manifest-path", str(ROOT / "rust" / "Cargo.toml")],
        capture_output=True, text=True, encoding="utf-8", check=True).stdout
    return {line.split(" (")[0].replace(" v", " ") for line in tree.splitlines() if line.strip()} - {f"chorastra {_version()}"}


def _version() -> str:
    return tomllib.loads((ROOT / "pyproject.toml").read_text(encoding="utf-8"))["project"]["version"]


class TestWindowsInstallerMetadata(unittest.TestCase):
    """Cross-platform checks for build.py guards, Inno Setup script, and GitHub workflow."""

    @classmethod
    def setUpClass(cls):
        cls.build = _load_build_module()

    def test_project_version_matches_cargo_and_rejects_mismatch(self):
        version = self.build.project_version(ROOT)
        py_ver = tomllib.loads((ROOT / "pyproject.toml").read_text(encoding="utf-8"))["project"]["version"]
        rs_ver = tomllib.loads((ROOT / "rust" / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
        self.assertEqual(version, py_ver)
        self.assertEqual(version, rs_ver)

        with tempfile.TemporaryDirectory(prefix="chorastra-ver-") as tmp:
            fake = Path(tmp)
            (fake / "rust").mkdir()
            (fake / "pyproject.toml").write_text('[project]\nversion = "1.2.3"\n', encoding="utf-8")
            (fake / "rust" / "Cargo.toml").write_text('[package]\nversion = "9.9.9"\n', encoding="utf-8")
            with self.assertRaises(SystemExit) as ctx:
                self.build.project_version(fake)
            self.assertIn("Version mismatch", str(ctx.exception))

    def test_verify_folder_enforces_closed_allowlist(self):
        with tempfile.TemporaryDirectory(prefix="chorastra-allow-") as tmp:
            out = Path(tmp) / "Chorastra"
            (out / "bin").mkdir(parents=True)
            for rel in self.build.EXPECTED_FILES:
                (out / rel).write_bytes(b"ok")
            self.build.verify_folder(out)

            # Adding any extra file must fail.
            extra = out / "extra.txt"
            extra.write_text("nope", encoding="utf-8")
            with self.assertRaises(SystemExit) as ctx:
                self.build.verify_folder(out)
            self.assertIn("extra.txt", str(ctx.exception))
            extra.unlink()

            # Adding an unexpected subdirectory must fail.
            (out / "runtime").mkdir()
            with self.assertRaises(SystemExit) as ctx:
                self.build.verify_folder(out)
            self.assertIn("runtime", str(ctx.exception))
            (out / "runtime").rmdir()

            # Missing an expected file must fail.
            (out / "THIRD_PARTY_NOTICES.txt").unlink()
            with self.assertRaises(SystemExit) as ctx:
                self.build.verify_folder(out)
            self.assertIn("THIRD_PARTY_NOTICES.txt", str(ctx.exception))

    def test_third_party_notices_cover_the_crates_of_windows_without_host_paths(self):
        _need_crates(self.build)
        notices = self.build.render_third_party_notices(ROOT)
        crates = _windows_crates(self.build.cargo_exe())
        self.assertTrue(any(crate.startswith("serde_json ") for crate in crates), crates)
        for crate in sorted(crates):
            with self.subTest(crate=crate):
                self.assertIn(f"\n{crate}\nLicense: ", notices)
        self.assertNotRegex(notices, r"(?m)^(syn|proc-macro2) \d", "crates that are not in the programs")
        self.assertNotIn(str(Path.home().resolve()), notices)
        self.assertNotIn(str(ROOT.resolve()), notices)
        self.assertNotIn(".cargo", notices.lower())

    def test_inno_setup_script_preserves_identity_and_cleans_legacy_runtime(self):
        iss = ISS_FILE.read_text(encoding="utf-8")
        self.assertIn("AppId={{7E1D9A52-5C0B-4B57-9C55-0F3C6E6B1A47}", iss)
        self.assertIn("DefaultDirName={autopf}\\Chorastra", iss)
        self.assertIn("PrivilegesRequired=lowest", iss)
        self.assertIn('Name: "en"', iss)
        self.assertIn('Name: "es"', iss)
        self.assertIn("CloseApplications=yes", iss)
        self.assertIn("CloseApplicationsFilter=*.exe", iss)
        self.assertIn('Type: filesandordirs; Name: "{app}\\runtime"', iss)
        self.assertIn('Type: files; Name: "{app}\\bin\\chorastra.cmd"', iss)
        self.assertIn('Filename: "{app}\\chorastra-app.exe"', iss)
        self.assertNotIn("pythonw.exe", iss)
        self.assertIn('ValueData: "{olddata};{app}\\bin"', iss)
        self.assertIn("CurUninstallStepChanged", iss)

    def test_gui_launcher_declares_windows_subsystem_and_error_dialog(self):
        src = LAUNCHER_SRC.read_text(encoding="utf-8")
        self.assertIn('#![cfg_attr(windows, windows_subsystem = "windows")]', src)
        self.assertIn("CREATE_NO_WINDOW", src)
        self.assertIn("MessageBoxW", src)

    def test_workflow_triggers_on_rust_pins_actions_and_checks_upgrade(self):
        yml = WORKFLOW_FILE.read_text(encoding="utf-8")
        self.assertIn("- rust/**", yml)
        self.assertIn("fetch-depth: 0", yml)
        self.assertIn("CHORASTRA_PYTHON = 'no-such-python'", yml)
        self.assertIn("blackbox.test_http_routes", yml)
        self.assertIn("blackbox.test_http_api", yml)
        self.assertIn("blackbox.test_cli_and_modes", yml)
        self.assertIn("Private Python runtime for Chorastra", yml)
        self.assertIn("chorastra.cmd", yml)
        uses = re.findall(r"uses:\s*([^\s#]+)", yml)
        self.assertGreaterEqual(len(uses), 3)
        for action in uses:
            self.assertRegex(action, r"@[0-9a-f]{40}$", f"Unpinned GitHub Action: {action}")


@unittest.skipUnless(sys.platform == "win32", "Windows distribution packaging tests require Windows")
class TestWindowsDistributionBuild(unittest.TestCase):
    """End-to-end tests of packaging/windows/build.py on Windows in isolated temp folders."""

    @classmethod
    def setUpClass(cls):
        cls.build = _load_build_module()
        _need_crates(cls.build)
        cls.tmp = tempfile.TemporaryDirectory(prefix="chorastra-pkg ñ ")
        cls.addClassCleanup(cls.tmp.cleanup)
        cls.root_tmp = Path(cls.tmp.name)
        cls.dist_dir = cls.root_tmp / "Chorastra"
        cls.build.build(cls.dist_dir, offline=True)

    def test_exact_contents_and_zero_extra_files(self):
        files = {p.relative_to(self.dist_dir).as_posix() for p in self.dist_dir.rglob("*") if p.is_file()}
        dirs = {p.relative_to(self.dist_dir).as_posix() for p in self.dist_dir.rglob("*") if p.is_dir()}
        self.assertEqual(files, self.build.EXPECTED_FILES)
        self.assertEqual(dirs, self.build.EXPECTED_DIRS)
        self.assertEqual((self.dist_dir / "LICENSE").read_bytes(), (ROOT / "LICENSE").read_bytes())
        ico = (self.dist_dir / "chorastra.ico").read_bytes()
        self.assertTrue(ico.startswith(b"\x00\x00\x01\x00"), "Invalid ICO signature")

    def test_pe_subsystems_separate_gui_launcher_from_cli(self):
        cli_magic, cli_sub = read_pe_subsystem(self.dist_dir / "bin" / "chorastra.exe")
        gui_magic, gui_sub = read_pe_subsystem(self.dist_dir / "chorastra-app.exe")
        self.assertEqual(cli_magic, 0x20B, "chorastra.exe must be 64-bit PE32+")
        self.assertEqual(gui_magic, 0x20B, "chorastra-app.exe must be 64-bit PE32+")
        self.assertEqual(cli_sub, IMAGE_SUBSYSTEM_WINDOWS_CUI, "chorastra.exe must be a console executable")
        self.assertEqual(gui_sub, IMAGE_SUBSYSTEM_WINDOWS_GUI, "chorastra-app.exe must be a GUI (windowless) executable")

    def test_no_personal_or_host_paths_in_distributed_files(self):
        hits = _scan_personal_paths(self.dist_dir)
        self.assertEqual(hits, [], f"Personal/host paths leaked into distribution: {hits}")

    def test_built_cli_reports_exact_version_and_runs_without_python(self):
        expected = self.build.project_version(ROOT)
        home = self.root_tmp / "isolated-home"
        home.mkdir(exist_ok=True)
        env = dict(os.environ)
        env["CHORASTRA_HOME"] = str(home)
        env["CHORASTRA_PYTHON"] = "no-such-python"
        env.pop("CHORASTRA_ENGINE", None)

        exe = str(self.dist_dir / "bin" / "chorastra.exe")
        ver = subprocess.run([exe, "--version"], env=env, capture_output=True, text=True, check=False)
        self.assertEqual(ver.returncode, 0, ver.stderr)
        self.assertIn(expected, ver.stdout)

        add = subprocess.run(
            [exe, "note", "add", "decision", "Built for Windows without Python", "--project", "pkg"],
            env=env, capture_output=True, text=True, check=False,
        )
        self.assertEqual(add.returncode, 0, add.stderr)
        listing = subprocess.run(
            [exe, "note", "list", "--project", "pkg"],
            env=env, capture_output=True, text=True, check=False,
        )
        self.assertEqual(listing.returncode, 0, listing.stderr)
        self.assertIn("Built for Windows without Python", listing.stdout)

    def test_build_refuses_missing_executables_and_unrelated_output_folders(self):
        # Missing chorastra-app.exe
        only_cli = self.root_tmp / "target-only-cli"
        only_cli.mkdir()
        shutil.copy2(self.dist_dir / "bin" / "chorastra.exe", only_cli / "chorastra.exe")
        with self.assertRaises(SystemExit) as ctx:
            self.build.build(self.root_tmp / "out-missing-gui", target_dir=only_cli)
        self.assertIn("chorastra-app.exe", str(ctx.exception))

        # Missing chorastra.exe
        only_gui = self.root_tmp / "target-only-gui"
        only_gui.mkdir()
        shutil.copy2(self.dist_dir / "chorastra-app.exe", only_gui / "chorastra-app.exe")
        with self.assertRaises(SystemExit) as ctx:
            self.build.build(self.root_tmp / "out-missing-cli", target_dir=only_gui)
        self.assertIn("chorastra.exe", str(ctx.exception))

        # Unrelated existing output directory must never be deleted.
        foreign = self.root_tmp / "foreign-folder"
        foreign.mkdir()
        sentinel = foreign / "keep.txt"
        sentinel.write_text("do not delete", encoding="utf-8")
        full_target = self.root_tmp / "target-full"
        full_target.mkdir()
        shutil.copy2(self.dist_dir / "bin" / "chorastra.exe", full_target / "chorastra.exe")
        shutil.copy2(self.dist_dir / "chorastra-app.exe", full_target / "chorastra-app.exe")
        with self.assertRaises(SystemExit) as ctx:
            self.build.build(foreign, target_dir=full_target)
        self.assertIn("not a previous Chorastra build", str(ctx.exception))
        self.assertTrue(sentinel.is_file())

        # A legacy Python-runtime build folder IS replaced cleanly.
        legacy = self.root_tmp / "legacy-build"
        (legacy / "runtime").mkdir(parents=True)
        (legacy / "runtime" / "chorastra-runtime.txt").write_text("Private Python runtime for Chorastra.\n", encoding="utf-8")
        (legacy / "bin").mkdir()
        (legacy / "bin" / "chorastra.cmd").write_text("@echo off\r\n", encoding="ascii")
        self.build.build(legacy, target_dir=full_target)
        self.assertFalse((legacy / "runtime").exists())
        self.assertFalse((legacy / "bin" / "chorastra.cmd").exists())
        self.assertTrue((legacy / "bin" / "chorastra.exe").is_file())


if __name__ == "__main__":
    unittest.main()
