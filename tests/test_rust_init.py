"""Parity tests for `chorastra init` (`nuevo`) and `/api/project-init` (GET and POST).

Verifies that the Rust implementation answers every valid case natively without invoking Python,
produces identical bytes, exit codes, HTTP responses and folder contents in English and Spanish,
and refuses invalid, protected or escaping paths before writing anything.
"""
from __future__ import annotations

import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.parse import urlencode

from chorastra.assistant import diagnosticar
from tests.blackbox._harness import http_request
from tests.test_rust_parity import PYTHON, ROOT, RUST
from tests.test_rust_server import IGNORED, NO_ENGINE, RustServerCase

CLEAN_ENV_DROP = ("NO_COLOR", "FORCE_COLOR", "COLUMNS", "COLORTERM", "WT_SESSION", "TERM", "TERM_PROGRAM")


def _restore_tree(root: Path) -> None:
    """Restore read/write permissions so temporary test directories always clean up."""
    if not root.exists():
        return
    if os.name == "nt":
        for path in [root, *root.rglob("*")]:
            if path.is_symlink() or path.is_junction():
                continue
            try:
                os.chmod(path, stat.S_IWRITE | stat.S_IREAD)
            except OSError:
                pass
    else:
        for path in [root, *root.rglob("*")]:
            if path.is_symlink():
                continue
            try:
                os.chmod(path, 0o700 if path.is_dir() else 0o600)
            except OSError:
                pass


def _remove_tree(root: Path) -> None:
    if not root.exists() and not root.is_symlink():
        return
    _restore_tree(root)
    if os.name == "nt":
        # Remove junctions before rmtree walks them, and drop any test deny ACL.
        for path in sorted(root.rglob("*"), reverse=True):
            if path.is_junction() or path.is_symlink():
                try:
                    path.rmdir() if path.is_dir() else path.unlink()
                except OSError:
                    pass
    shutil.rmtree(root, ignore_errors=True)


def _deny_read(path: Path) -> bool:
    """Attempt to remove read permission on `path`; return True only if reading actually fails."""
    try:
        if os.name == "nt":
            subprocess.run(
                ["icacls", str(path), "/deny", "*S-1-1-0:(R)"],
                capture_output=True,
                check=False,
                timeout=10,
            )
        else:
            if hasattr(os, "geteuid") and os.geteuid() == 0:
                return False
            os.chmod(path, 0o000)
    except OSError:
        return False
    try:
        path.read_bytes()
        return False
    except OSError:
        return True


def _restore_file_acl(path: Path) -> None:
    if not path.exists():
        return
    if os.name == "nt":
        subprocess.run(["icacls", str(path), "/remove:d", "*S-1-1-0"], capture_output=True, check=False, timeout=10)
    else:
        try:
            os.chmod(path, 0o600)
        except OSError:
            pass


def _make_dir_link(link: Path, target: Path) -> bool:
    """Create a directory junction on Windows or a directory symlink on POSIX."""
    if os.name == "nt":
        proc = subprocess.run(["cmd", "/c", "mklink", "/J", str(link), str(target)], capture_output=True)
        if proc.returncode == 0 and (link.is_junction() or link.is_symlink()):
            return True
    try:
        link.symlink_to(target, target_is_directory=True)
        return True
    except OSError:
        return False


def _snapshot(root: Path) -> list[tuple]:
    """Capture the complete tree (dirs, links, and raw file bytes) without following links."""
    if not root.exists():
        return [("__missing__",)]
    out: list[tuple] = []
    stack = [root]
    while stack:
        cur = stack.pop()
        try:
            entries = sorted(cur.iterdir(), key=lambda p: p.name)
        except OSError:
            out.append((cur.relative_to(root).as_posix(), "unreadable_dir"))
            continue
        for entry in entries:
            rel = entry.relative_to(root).as_posix()
            if entry.is_symlink() or entry.is_junction():
                out.append((rel, "link"))
            elif entry.is_dir():
                out.append((rel, "dir"))
                stack.append(entry)
            else:
                try:
                    data = entry.read_bytes()
                    out.append((rel, "file", data))
                except OSError:
                    out.append((rel, "unreadable_file"))
    out.sort(key=lambda item: item[0])
    return out


def _write_files(root: Path, files: dict[str, str | bytes | None]) -> None:
    root.mkdir(parents=True, exist_ok=True)
    for rel, content in files.items():
        target = root / rel
        if content is None:
            target.mkdir(parents=True, exist_ok=True)
        else:
            target.parent.mkdir(parents=True, exist_ok=True)
            if isinstance(content, bytes):
                target.write_bytes(content)
            else:
                target.write_text(content, encoding="utf-8")


def _folder_builders() -> list[tuple[str, str, object]]:
    """Return 28 distinct folder builders: (id, relative folder name, builder(path) -> cleanup_fn | None)."""
    def make(files: dict[str, str | bytes | None]):
        def build(folder: Path):
            _write_files(folder, files)
        return build

    def nonexistent(_folder: Path):
        pass

    def unreadable_agents(folder: Path):
        _write_files(folder, {"AGENTS.md": "# Secret\nline 2\n", ".git": None, ".gitignore": ".state/\n.env\n", "docs": None})
        agents = folder / "AGENTS.md"
        denied = _deny_read(agents)
        return (lambda: _restore_file_acl(agents)) if denied else None

    def unreadable_subdir(folder: Path):
        _write_files(folder, {"a.txt": "1", "locked/inside.txt": "2", "notes.md": "# n\n"})
        locked = folder / "locked"
        denied = _deny_read(locked) if os.name != "nt" else False
        return (lambda: _restore_file_acl(locked)) if denied else None

    tidy_common = {
        "AGENTS.md": "# Project\nShort instructions.\n",
        ".git": None,
        ".gitignore": ".state/\n.env\n",
        "docs/DECISIONS.md": "# Decisions\n",
        "tasks/T1.json": '{"id": "T1"}\n',
        "tests": None,
    }
    return [
        ("01_empty", "empty", make({})),
        ("02_nonexistent", "does_not_exist", nonexistent),
        ("03_nonexistent_nested", "deep/sub/brand_new", nonexistent),
        ("04_tidy_en", "tidy_en", make(tidy_common)),
        ("05_tidy_es", "tidy_es", make({
            "AGENTS.md": "# Proyecto\n",
            ".git": None,
            ".gitignore": ".state/\n.env\n",
            "docs/DECISIONES.md": "# Decisiones\n",
            "tasks/T1.json": "{}\n",
            "tests": None,
            "README.md": "# Readme\n",
            "LICENSE.md": "Apache-2.0\n",
            "CHANGELOG.md": "# Changes\n",
            "RELEVO.md": "# Handoff\n",
            "GEMINI.md": "# Gemini\n",
        })),
        ("06_tidy_minimal", "tidy_minimal", make({
            "AGENTS.md": "# Short\n",
            ".git": None,
            ".gitignore": ".state/\n",
            "docs": None,
        })),
        ("07_untidy_many_files", "untidy_many", make({
            "AGENTS.md": "# Short\n",
            **{f"file_{i:02d}.txt": f"{i}\n" for i in range(15)},
        })),
        ("08_boundary_12_files", "exact_12", make({
            "AGENTS.md": "# Short\n",
            ".git": None,
            ".gitignore": ".state/\n.env\n",
            "docs/DECISIONS.md": "# D\n",
            "tasks/T1.json": "{}\n",
            "tests": None,
            **{f"f_{i:02d}.txt": "x" for i in range(10)},  # 10 + AGENTS.md + .gitignore = 12
        })),
        ("09_boundary_13_files", "exact_13", make({
            "AGENTS.md": "# Short\n",
            ".git": None,
            ".gitignore": ".state/\n.env\n",
            "docs/DECISIONS.md": "# D\n",
            "tasks/T1.json": "{}\n",
            "tests": None,
            **{f"f_{i:02d}.txt": "x" for i in range(11)},  # 11 + AGENTS.md + .gitignore = 13
        })),
        ("10_agents_long_61", "agents_61", make({
            "AGENTS.md": "\n".join(f"line {i}" for i in range(61)) + "\n",
            ".git": None,
            ".gitignore": ".state/\n.env\n",
            "docs": None,
        })),
        ("11_agents_exact_60", "agents_60", make({
            "AGENTS.md": "\n".join(f"line {i}" for i in range(60)) + "\n",
            ".git": None,
            ".gitignore": ".state/\n.env\n",
            "docs": None,
        })),
        ("12_claude_alongside_agents", "claude_dup", make({
            "AGENTS.md": "# A\n",
            "CLAUDE.md": "# C\n",
            ".git": None,
            ".gitignore": ".state/\n.env\n",
            "docs": None,
        })),
        ("13_claude_without_agents", "claude_only", make({
            "CLAUDE.md": "# C\n",
            "a.txt": "1",
            "b.txt": "2",
            "c.txt": "3",
        })),
        ("14_with_git_dir", "with_git_dir", make({
            ".git/HEAD": "ref: refs/heads/main\n",
            "app.py": "print(1)\n",
        })),
        ("15_with_git_file", "with_git_file", make({
            ".git": "gitdir: ../fake\n",
            "app.py": "print(1)\n",
        })),
        ("16_loose_tests_and_md_sorted", "loose_sorted", make({
            "AGENTS.md": "# A\n",
            ".git": None,
            "z_notes.md": "# z\n",
            "A_guide.MD": "# A\n",
            "a_plan.md": "# a\n",
            "test_z.py": "def test_z(): pass\n",
            "test_A.PY": "def test_a(): pass\n",
            "test_.py": "def test_empty(): pass\n",
            "not_a_test.py": "x = 1\n",
        })),
        ("17_ignored_dirs", "ignored_dirs", make({
            "node_modules/pkg/a.js": "1",
            "node_modules/pkg/b.js": "2",
            "node_modules/pkg/c.js": "3",
            "node_modules/pkg/d.js": "4",
            "node_modules/loose.md": "# ignored\n",
            ".venv/lib/x.py": "1",
            "venv/lib/y.py": "2",
            "__pycache__/z.pyc": b"\x00\xff",
            ".state/db.bin": b"\x01\x02",
            "one.txt": "1",
        })),
        ("18_depth_limit", "depth_limit", make({
            "d1/d2/d3/too_deep_1.txt": "1",
            "d1/d2/d3/too_deep_2.txt": "2",
            "d1/d2/d3/too_deep_3.txt": "3",
            "d1/d2/d3/too_deep_4.txt": "4",
            "d1/d2/visible_1.txt": "1",
            "d1/visible_2.txt": "2",
        })),
        ("19_spaces_accents_emoji", "proyecto café 🎵 con espacios", make({
            "AGENTS.md": "# Café 🎵\n",
            "notas café 🎵.md": "# Notas con ñ y 🎵\n",
            "test_año 🎵.py": "def test_cafe(): pass\n",
            "guía práctica.md": "# Guía\n",
        })),
        ("20_dot_edge_names", "dot_names", make({
            ".md": "dot md\n",
            "..md": "double dot md\n",
            ".hidden.md": "hidden loose md\n",
            ".hidden_file": "hidden\n",
            "a..md": "a double dot md\n",
            "a.md.": "trailing dot\n",
            "readme.md": "# lower readme\n",
            "one.txt": "1",
        })),
        ("21_non_utf8_files", "non_utf8", make({
            "AGENTS.md": b"line1\n\xff\xfe bad bytes\nline3\r\nline4\rline5\x85line6\n",
            ".gitignore": b"\xff\xfe\n.state/\n# missing env\n",
            "bin_notes.md": b"\x80\x81\x82\xff\x00binary md",
            "test_bin.py": b"\xff\xfe# raw bytes\n",
            ".git": None,
        })),
        ("22_gitignore_missing_state", "gi_missing_state", make({
            "AGENTS.md": "# A\n",
            ".git": None,
            ".gitignore": ".env\n*.log\n",
            "docs": None,
        })),
        ("23_gitignore_is_directory", "gi_is_dir", make({
            ".gitignore/keep.txt": "keep\n",
            "app.py": "1\n",
        })),
        ("24_move_dest_collision", "move_collision", make({
            "AGENTS.md": "# A\n",
            ".git": None,
            ".gitignore": ".state/\n.env\n",
            "docs/DECISIONS.md": "# D\n",
            "docs/notas.md": "EXISTING_DOC",
            "notas.md": "SOURCE_DOC",
            "tests/test_x.py": "EXISTING_TEST",
            "test_x.py": "SOURCE_TEST",
            "fresh.md": "MOVE_ME",
        })),
        ("25_unreadable_agents", "unreadable_agents", unreadable_agents),
        ("26_unreadable_subdir", "unreadable_sub", unreadable_subdir),
        ("27_tasks_non_json_and_upper", "tasks_cases", make({
            "AGENTS.md": "# A\n",
            ".git": None,
            ".gitignore": ".state/\n.env\n",
            "docs/DECISIONS.md": "# D\n",
            "tasks/notes.txt": "not json\n",
            "tasks/dir.json/nested.txt": "dir named json\n",
        })),
        ("28_visible_boundary_and_long_names", "long_names", make({
            "a.txt": "1",
            "b.txt": "2",
            "c.txt": "3",
            "d.txt": "4",
            "tasks/T1.JSON": "{}\n",
            "a_very_long_documentation_file_name_for_terminal_wrapping_check_0123456789.md": "# Long\n",
            "test_very_long_test_file_name_for_terminal_wrapping_check_0123456789.py": "pass\n",
        })),
    ]


def _make_home(parent: Path, language: str, **extra) -> Path:
    home = parent / f"home_{language}"
    home.mkdir(parents=True, exist_ok=True)
    (home / "config.json").write_text(json.dumps({"language": language, **extra}), encoding="utf-8")
    return home


def _run_cmd(program: list[str], home: Path, args: list[str], *, cwd: Path = ROOT, rust_only: bool = False, extra_env: dict | None = None):
    env = {k: v for k, v in os.environ.items() if k not in CLEAN_ENV_DROP}
    env |= {
        "CHORASTRA_HOME": str(home),
        "PYTHONPATH": str(ROOT),
        "CHORASTRA_PYTHON": NO_ENGINE if rust_only else sys.executable,
    }
    if extra_env:
        env |= extra_env
    return subprocess.run([*program, *args], capture_output=True, env=env, cwd=cwd, timeout=60, stdin=subprocess.DEVNULL)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestInitCliParity(unittest.TestCase):
    """Compare `chorastra init` / `nuevo` across 28 distinct folders in English and Spanish."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.tmp = Path(tempfile.mkdtemp(prefix="chorastra_init_cli_")).resolve()
        cls.addClassCleanup(_remove_tree, cls.tmp)
        cls.homes = {lang: _make_home(cls.tmp, lang) for lang in ("en", "es")}

    def _compare_action(
        self,
        case_dir: Path,
        rel_name: str,
        builder,
        lang: str,
        args_fn,
        *,
        cwd: Path = ROOT,
        rust_only: bool = True,
        extra_env: dict | None = None,
    ) -> tuple[tuple, tuple]:
        """Run the same command on identical freshly built folders at the exact same path."""
        results = []
        folder = case_dir / rel_name
        for is_rust, program in ((False, PYTHON), (True, [str(RUST)])):
            _remove_tree(case_dir)
            case_dir.mkdir(parents=True, exist_ok=True)
            cleanup = builder(folder)
            try:
                proc = _run_cmd(
                    program,
                    self.homes[lang],
                    args_fn(folder),
                    cwd=cwd,
                    rust_only=is_rust and rust_only,
                    extra_env=extra_env,
                )
                snap = _snapshot(folder)
                results.append((proc.returncode, proc.stdout, proc.stderr, snap))
            finally:
                if cleanup:
                    cleanup()
                _remove_tree(case_dir)
        return results[0], results[1]

    def _check_folder_suite(self, item) -> list[tuple[str, tuple, tuple]]:
        case_id, rel_name, builder = item
        case_root = self.tmp / case_id
        # Inspect once with Python to discover proposal numbers for one/several/all tests.
        probe_dir = case_root / "probe"
        probe_folder = probe_dir / rel_name
        probe_dir.mkdir(parents=True, exist_ok=True)
        cleanup = builder(probe_folder)
        try:
            diag = diagnosticar(probe_folder, {"language": "en"})
            prop_nums = [p["n"] for p in diag["propuestas"]]
        finally:
            if cleanup:
                cleanup()
            _remove_tree(probe_dir)

        diffs: list[tuple[str, tuple, tuple]] = []
        for lang in ("en", "es"):
            cmd = "init" if lang == "en" else "nuevo"
            approve_flag = "--approve" if lang == "en" else "--aprobar"
            yes_flag = "--yes" if lang == "en" else "--si"
            work = case_root / f"run_{lang}"

            actions: list[tuple[str, object, dict | None]] = [
                ("diagnose", lambda f, c=cmd: [c, str(f)], None),
            ]
            if prop_nums:
                one = str(prop_nums[0])
                actions.append(("apply_one", lambda f, c=cmd, af=approve_flag, yf=yes_flag, v=one: [c, str(f), af, v, yf], None))
                if len(prop_nums) >= 2:
                    several = f" {prop_nums[0]} , {prop_nums[-1]} "
                    actions.append(("apply_several", lambda f, c=cmd, af=approve_flag, yf=yes_flag, v=several: [c, str(f), af, v, yf], None))
                all_str = ",".join(str(n) for n in prop_nums)
                actions.append(("apply_all", lambda f, c=cmd, af=approve_flag, yf=yes_flag, v=all_str: [c, str(f), af, v, yf], None))
            else:
                # Tidy folder with 0 proposals: verify --yes alone warns identically without writing.
                actions.append(("yes_only_tidy", lambda f, c=cmd, yf=yes_flag: [c, str(f), yf], None))

            for label, args_fn, extra_env in actions:
                py_res, rs_res = self._compare_action(work, rel_name, builder, lang, args_fn, extra_env=extra_env)
                if py_res != rs_res:
                    diffs.append((f"{case_id}/{lang}/{label}", py_res, rs_res))
        return diffs

    def test_28_folders_diagnose_and_apply_one_several_all_en_and_es(self) -> None:
        builders = _folder_builders()
        self.assertGreaterEqual(len(builders), 25)
        with ThreadPoolExecutor(6) as pool:
            for item, diffs in zip(builders, pool.map(self._check_folder_suite, builders)):
                with self.subTest(folder=item[0]):
                    for tag, py_res, rs_res in diffs:
                        self.assertEqual(rs_res, py_res, f"Mismatch in {tag}")

    def test_cli_flags_warnings_colors_wrapping_and_relative_paths(self) -> None:
        case_dir = self.tmp / "flags_extra"
        builder = lambda folder: _write_files(
            folder,
            {
                "notas largas para probar el ajuste de linea.md": "# Notes\n",
                "test_largo_para_ajuste.py": "pass\n",
            },
        )
        checks = [
            ("en", lambda f: ["--plain", "init", str(f)], None),
            ("es", lambda f: ["nuevo", str(f), "--plain"], None),
            ("en", lambda f: ["init", str(f), "--yes"], {"FORCE_COLOR": "1", "COLUMNS": "44"}),
            ("es", lambda f: ["nuevo", str(f), "--si"], {"FORCE_COLOR": "1", "COLUMNS": "44"}),
            ("en", lambda f: ["init", str(f), "--approve", "1"], {"FORCE_COLOR": "1", "COLUMNS": "44"}),
            ("es", lambda f: ["nuevo", str(f), "--aprobar=1,2"], {"FORCE_COLOR": "1", "COLUMNS": "44"}),
            ("en", lambda f: ["init", "--yes", "--approve=1,1", str(f)], {"FORCE_COLOR": "1", "COLUMNS": "44"}),
            ("en", lambda f: ["init", "--", str(f)], None),
        ]
        for n, (lang, args_fn, extra_env) in enumerate(checks):
            with self.subTest(n=n, lang=lang, env=extra_env):
                py_res, rs_res = self._compare_action(case_dir, "proj", builder, lang, args_fn, extra_env=extra_env)
                self.assertEqual(rs_res, py_res)

        # Relative folder and `.` from cwd
        for rel in (".", "sub_new"):
            with self.subTest(rel=rel):
                py_res, rs_res = self._compare_action(
                    case_dir,
                    "cwd_base",
                    lambda f: _write_files(f, {"loose.md": "# x\n"}),
                    "en",
                    lambda _f, r=rel: ["init", r],
                    cwd=case_dir / "cwd_base",
                )
                self.assertEqual(rs_res, py_res)

    def test_cli_rejections_hand_over_before_writing(self) -> None:
        base = self.tmp / "cli_rejections"
        prot_home = _make_home(base, "en")
        (prot_home / "protected_paths.json").write_text(json.dumps({"components": ["forbidden_zone"]}), encoding="utf-8")

        proj = base / "normal"
        proj.mkdir(parents=True)
        before = _snapshot(proj)

        bad_invocations = [
            ["init", str(proj), "--approve", "99", "--yes"],
            ["init", str(proj), "--approve", "0", "--yes"],
            ["init", str(proj), "--approve", "99"],
            ["init", str(proj), "--approve", "1,x", "--yes"],
            ["init", str(proj), "--approve", ",1", "--yes"],
            ["init", str(proj), "--approve", "1,", "--yes"],
            ["init", str(proj), "--approve", "abc"],
            ["nuevo", str(proj), "--aprobar", "1,x", "--si"],
            ["init", str(proj), "--unknown-flag"],
            ["init"],
        ]
        for args in bad_invocations:
            with self.subTest(args=args):
                py = _run_cmd(PYTHON, prot_home, args)
                rs_with_py = _run_cmd([str(RUST)], prot_home, args, rust_only=False)
                rs_alone = _run_cmd([str(RUST)], prot_home, args, rust_only=True)
                self.assertNotEqual(py.returncode, 0)
                self.assertEqual((rs_with_py.returncode, rs_with_py.stdout, rs_with_py.stderr), (py.returncode, py.stdout, py.stderr))
                # Without Python, Rust must fail hand-over (not silently succeed) and write nothing.
                self.assertNotEqual(rs_alone.returncode, 0)
                self.assertEqual(_snapshot(proj), before)

        # Protected folder: diagnose-only works natively without Python; applying hands over before writing.
        protected = base / "forbidden_zone" / "proj"
        protected.mkdir(parents=True)
        prot_before = _snapshot(protected)

        py_diag = _run_cmd(PYTHON, prot_home, ["init", str(protected)])
        rs_diag = _run_cmd([str(RUST)], prot_home, ["init", str(protected)], rust_only=True)
        self.assertEqual((rs_diag.returncode, rs_diag.stdout, rs_diag.stderr), (py_diag.returncode, py_diag.stdout, py_diag.stderr))

        py_apply = _run_cmd(PYTHON, prot_home, ["init", str(protected), "--approve", "1", "--yes"])
        rs_apply = _run_cmd([str(RUST)], prot_home, ["init", str(protected), "--approve", "1", "--yes"], rust_only=False)
        rs_apply_alone = _run_cmd([str(RUST)], prot_home, ["init", str(protected), "--approve", "1", "--yes"], rust_only=True)
        self.assertEqual(py_apply.returncode, 2)
        self.assertEqual((rs_apply.returncode, rs_apply.stdout, rs_apply.stderr), (py_apply.returncode, py_apply.stdout, py_apply.stderr))
        self.assertNotEqual(rs_apply_alone.returncode, 0)
        self.assertEqual(_snapshot(protected), prot_before)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestInitLinksAndMidway(RustServerCase):
    """Links pointing outside the folder never allow writes outside, including mid-way through multiple proposals."""

    def test_dir_link_pointing_outside_blocks_writes_cli_and_api(self) -> None:
        base = Path(tempfile.mkdtemp(prefix="chorastra_init_link_")).resolve()
        self.addCleanup(_remove_tree, base)
        probe_out = base / "probe_out"
        probe_out.mkdir()
        if not _make_dir_link(base / "probe_link", probe_out):
            self.skipTest("OS or sandbox does not allow creating symlinks or junctions")

        home = self.home(language="en")
        py_srv = self.start(home, rust=False)
        rs_srv = self.start(home, rust=True, engine=NO_ENGINE)

        def setup_escape(slot: Path) -> tuple[Path, Path]:
            _remove_tree(slot)
            outside = slot / "outside"
            proj = slot / "proj"
            outside.mkdir(parents=True)
            proj.mkdir(parents=True)
            (proj / "loose.md").write_text("# loose\n", encoding="utf-8")
            self.assertTrue(_make_dir_link(proj / "docs", outside))
            # A second link to a folder full of files must be skipped by tree scanning (stays "nueva").
            busy = slot / "busy_outside"
            busy.mkdir(parents=True)
            for i in range(6):
                (busy / f"ext_{i}.txt").write_text("x", encoding="utf-8")
            (busy / "ext_notes.md").write_text("# external\n", encoding="utf-8")
            self.assertTrue(_make_dir_link(proj / "linked_sub", busy))
            return proj, outside

        # 1. Diagnose with symlinked/junctioned docs/ matches Python (and link entries are skipped by scan_tree).
        proj, outside = setup_escape(base / "diag_slot")
        py_d = _run_cmd(PYTHON, home, ["init", str(proj)])
        rs_d = _run_cmd([str(RUST)], home, ["init", str(proj)], rust_only=True)
        self.assertEqual((rs_d.returncode, rs_d.stdout, rs_d.stderr), (py_d.returncode, py_d.stdout, py_d.stderr))
        diag = diagnosticar(proj, {"language": "en"})
        self.assertEqual(diag["estado"], "nueva")
        dec_n = next(p["n"] for p in diag["propuestas"] if p["ruta"] == "docs/DECISIONS.md")
        move_n = next(p["n"] for p in diag["propuestas"] if p.get("origen") == "loose.md")
        agents_n = next(p["n"] for p in diag["propuestas"] if p["ruta"] == "AGENTS.md")

        # 2. Single escaping proposal (create docs/DECISIONS.md or move loose.md -> docs/loose.md): nothing written outside.
        for bad_n in (dec_n, move_n):
            results = []
            for is_rust, program in ((False, PYTHON), (True, [str(RUST)])):
                proj, outside = setup_escape(base / f"single_{bad_n}")
                proc = _run_cmd(program, home, ["init", str(proj), "--approve", str(bad_n), "--yes"], rust_only=False)
                self.assertEqual(_snapshot(outside), [], "Nothing may be written outside the folder")
                results.append((proc.returncode, proc.stdout, proc.stderr, _snapshot(proj)))
            self.assertEqual(results[1], results[0])
            self.assertEqual(results[0][0], 2)

        # 3. Mid-way failure in CLI: proposal 1 (AGENTS.md) writes, then proposal dec_n escapes -> Rust handles it directly
        # without falling back to Python (rust_only=True), matching Python's stdout, stderr, exit code and disk state.
        cli_mid = []
        for is_rust, program in ((False, PYTHON), (True, [str(RUST)])):
            proj, outside = setup_escape(base / "cli_mid")
            proc = _run_cmd(program, home, ["init", str(proj), "--approve", f"{agents_n},{dec_n}", "--yes"], rust_only=is_rust)
            self.assertEqual(_snapshot(outside), [], "Nothing may be written outside the folder")
            self.assertTrue((proj / "AGENTS.md").is_file())
            cli_mid.append((proc.returncode, proc.stdout, proc.stderr, _snapshot(proj)))
        self.assertEqual(cli_mid[1], cli_mid[0])
        self.assertEqual(cli_mid[0][0], 2)

        # 4. Mid-way failure in API POST /api/project-init with NO_ENGINE: AGENTS.md is created, outside stays untouched,
        # and Rust returns the exact same 400 error JSON as Python without needing the Python worker.
        api_mid = []
        for srv in (py_srv, rs_srv):
            proj, outside = setup_escape(base / "api_mid")
            status, body, _ = http_request(
                srv[1],
                "/api/project-init",
                body={"path": str(proj), "approved": [agents_n, dec_n], "confirm": True},
                token=srv[2],
                timeout=30,
            )
            self.assertEqual(_snapshot(outside), [], "Nothing may be written outside the folder")
            self.assertTrue((proj / "AGENTS.md").is_file())
            api_mid.append((status, body, _snapshot(proj)))
        self.assertEqual(api_mid[1], api_mid[0])
        self.assertEqual(api_mid[0][0], 400)

    def test_midway_file_blocking_directory_does_not_fall_back(self) -> None:
        base = Path(tempfile.mkdtemp(prefix="chorastra_init_midio_")).resolve()
        self.addCleanup(_remove_tree, base)
        home = self.home(language="en")

        # Proposal 1 creates AGENTS.md, proposal 3 tries docs/DECISIONS.md while `docs` is a regular file.
        def setup_blocked(slot: Path) -> Path:
            _remove_tree(slot)
            slot.mkdir(parents=True)
            (slot / "docs").write_text("file blocking dir\n", encoding="utf-8")
            return slot

        py_srv = self.start(home, rust=False)
        rs_srv = self.start(home, rust=True, engine=NO_ENGINE)
        for is_rust, srv in ((False, py_srv), (True, rs_srv)):
            proj = setup_blocked(base / f"srv_{int(is_rust)}")
            status, body, _ = http_request(
                srv[1],
                "/api/project-init",
                body={"path": str(proj), "approved": [1, 3], "confirm": True},
                token=srv[2],
                timeout=30,
            )
            self.assertEqual(status, 500)
            self.assertIn("error", json.loads(body))
            self.assertTrue((proj / "AGENTS.md").is_file())
            self.assertEqual((proj / "docs").read_text(encoding="utf-8"), "file blocking dir\n")


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestInitApiRoutes(RustServerCase):
    """Compare GET and POST /api/project-init with Rust answering natively (NO_ENGINE)."""

    def test_api_diagnose_and_apply_en_and_es_without_engine(self) -> None:
        base = Path(tempfile.mkdtemp(prefix="chorastra_init_api_")).resolve()
        self.addCleanup(_remove_tree, base)

        scenarios = [
            ("empty", "empty", {}),
            ("tidy", "tidy", {
                "AGENTS.md": "# A\n",
                ".git": None,
                ".gitignore": ".state/\n.env\n",
                "docs/DECISIONS.md": "# D\n",
                "tasks/T1.json": "{}\n",
                "tests": None,
            }),
            ("untidy_unicode", "carpeta café 🎵", {
                "AGENTS.md": "\n".join(f"l{i}" for i in range(65)) + "\n",
                "CLAUDE.md": "# dup\n",
                "notas café 🎵.md": "# notas\n",
                "test_año 🎵.py": "pass\n",
                "node_modules/ignored.md": "# nope\n",
            }),
            ("non_utf8_and_collision", "bin_col", {
                "AGENTS.md": b"ok\n\xff\xfe\n",
                ".gitignore": b".state/\n\xff",
                "docs/notas.md": "KEEP_ME",
                "notas.md": b"\x80\x81raw",
                "other.md": "# move me\n",
            }),
        ]

        for lang in ("en", "es"):
            home = self.home(language=lang, quota_auto_s=0)
            py_srv = self.start(home, rust=False)
            rs_srv = self.start(home, rust=True, engine=NO_ENGINE)

            for name, rel_name, files in scenarios:
                with self.subTest(lang=lang, scenario=name):
                    slot = base / f"{lang}_{name}"
                    pair = []
                    for srv in (py_srv, rs_srv):
                        _remove_tree(slot)
                        proj = slot / rel_name
                        _write_files(proj, files)
                        trace = []
                        q = "/api/project-init?" + urlencode({"path": str(proj)})
                        st, body, hdrs = http_request(srv[1], q, token=srv[2], timeout=30)
                        self.assertEqual(st, 200)
                        trace.append((st, body, {k: v for k, v in hdrs.items() if k not in IGNORED}))
                        diag = json.loads(body)
                        # Proposals must never leak file contents.
                        for prop in diag["proposals"]:
                            self.assertNotIn("contenido", prop)
                            self.assertNotIn("content", prop)

                        if diag["proposals"]:
                            # Apply first proposal alone, then apply all remaining proposals.
                            first_n = diag["proposals"][0]["n"]
                            st1, b1, h1 = http_request(
                                srv[1],
                                "/api/project-init",
                                body={"path": str(proj), "approved": [first_n], "confirm": True},
                                token=srv[2],
                                timeout=30,
                            )
                            self.assertEqual(st1, 200)
                            trace.append((st1, b1, {k: v for k, v in h1.items() if k not in IGNORED}))

                            remaining = [p["n"] for p in json.loads(b1)["diagnosis"]["proposals"]]
                            if remaining:
                                st2, b2, h2 = http_request(
                                    srv[1],
                                    "/api/project-init",
                                    body={"path": str(proj), "approved": remaining, "confirm": True},
                                    token=srv[2],
                                    timeout=30,
                                )
                                self.assertEqual(st2, 200)
                                trace.append((st2, b2, {k: v for k, v in h2.items() if k not in IGNORED}))

                        pair.append((trace, _snapshot(proj)))
                    self.assertEqual(pair[1], pair[0])

    def test_api_rediagnoses_fresh_before_applying(self) -> None:
        base = Path(tempfile.mkdtemp(prefix="chorastra_init_fresh_")).resolve()
        self.addCleanup(_remove_tree, base)
        home = self.home(language="en", quota_auto_s=0)
        py_srv = self.start(home, rust=False)
        rs_srv = self.start(home, rust=True, engine=NO_ENGINE)

        pair = []
        for srv in (py_srv, rs_srv):
            proj = base / "proj"
            _remove_tree(proj)
            proj.mkdir(parents=True)
            # Initial GET sees AGENTS.md as #1 and .gitignore as #2.
            st, body, _ = http_request(srv[1], "/api/project-init?" + urlencode({"path": str(proj)}), token=srv[2], timeout=30)
            self.assertEqual(st, 200)
            # Before POST, AGENTS.md appears on disk -> fresh diagnosis makes .gitignore #1!
            (proj / "AGENTS.md").write_text("USER_CONTENT", encoding="utf-8")
            st2, body2, _ = http_request(
                srv[1],
                "/api/project-init",
                body={"path": str(proj), "approved": [1], "confirm": True},
                token=srv[2],
                timeout=30,
            )
            self.assertEqual(st2, 200)
            self.assertEqual((proj / "AGENTS.md").read_text(encoding="utf-8"), "USER_CONTENT")
            self.assertTrue((proj / ".gitignore").is_file())
            pair.append((st2, body2, _snapshot(proj)))
        self.assertEqual(pair[1], pair[0])

    def test_api_rejections_return_none_before_writing_and_match_with_worker(self) -> None:
        base = Path(tempfile.mkdtemp(prefix="chorastra_init_apirej_")).resolve()
        self.addCleanup(_remove_tree, base)
        home = self.home(language="en", quota_auto_s=0)
        (home / "protected_paths.json").write_text(json.dumps({"components": ["vault_secret"]}), encoding="utf-8")

        proj = base / "ok_proj"
        proj.mkdir(parents=True)
        prot = base / "vault_secret" / "sub"
        prot.mkdir(parents=True)
        regular_file = base / "just_a_file.txt"
        regular_file.write_text("hi\n", encoding="utf-8")
        missing = base / "not_here"

        before_proj = _snapshot(proj)
        before_prot = _snapshot(prot)

        py_srv = self.start(home, rust=False)
        rs_alone = self.start(home, rust=True, engine=NO_ENGINE)
        rs_full = self.start(home, rust=True)
        self.wait_until_ready(rs_full)

        # Missing auth token is rejected directly by Rust with 403.
        st_unauth, _, _ = http_request(rs_alone[1], "/api/project-init?" + urlencode({"path": str(proj)}), token=None, timeout=30)
        self.assertEqual(st_unauth, 403)

        bad_requests: list[tuple[str, dict | None]] = [
            ("/api/project-init", None),
            ("/api/project-init?path=", None),
            ("/api/project-init?" + urlencode({"path": "   "}), None),
            ("/api/project-init?" + urlencode({"path": str(missing)}), None),
            ("/api/project-init?" + urlencode({"path": str(regular_file)}), None),
            ("/api/project-init?" + urlencode({"path": str(prot)}), None),
            ("/api/project-init", {"path": str(proj), "approved": [1]}),
            ("/api/project-init", {"path": str(proj), "approved": [1], "confirm": False}),
            ("/api/project-init", {"path": str(proj), "approved": [1], "confirm": 1}),
            ("/api/project-init", {"path": str(proj), "approved": [1], "confirm": "true"}),
            ("/api/project-init", {"path": str(proj), "approved": [], "confirm": True}),
            ("/api/project-init", {"path": str(proj), "approved": "1", "confirm": True}),
            ("/api/project-init", {"path": str(proj), "approved": [0], "confirm": True}),
            ("/api/project-init", {"path": str(proj), "approved": [-1], "confirm": True}),
            ("/api/project-init", {"path": str(proj), "approved": [1.0], "confirm": True}),
            ("/api/project-init", {"path": str(proj), "approved": [True], "confirm": True}),
            ("/api/project-init", {"path": str(proj), "approved": [999], "confirm": True}),
            ("/api/project-init", {"path": str(missing), "approved": [1], "confirm": True}),
            ("/api/project-init", {"path": str(prot), "approved": [1], "confirm": True}),
        ]
        if os.name == "nt" and Path(r"C:\Windows\System32").is_dir():
            bad_requests.append(("/api/project-init?" + urlencode({"path": r"C:\Windows\System32"}), None))
            bad_requests.append(("/api/project-init", {"path": r"C:\Windows\System32", "approved": [1], "confirm": True}))

        for route, body in bad_requests:
            with self.subTest(route=route, body=body):
                py_st, py_body, _ = http_request(py_srv[1], route, body=body, token=py_srv[2], timeout=30)
                alone_st, alone_body, _ = http_request(rs_alone[1], route, body=body, token=rs_alone[2], timeout=30)
                full_st, full_body, _ = http_request(rs_full[1], route, body=body, token=rs_full[2], timeout=30)
                self.assertEqual(py_st, 400)
                self.assertEqual((alone_st, alone_body), (py_st, py_body), "Rejection must match Python natively")
                self.assertEqual((full_st, full_body), (py_st, py_body))

        self.assertEqual(_snapshot(proj), before_proj)
        self.assertEqual(_snapshot(prot), before_prot)


if __name__ == "__main__":
    unittest.main()
