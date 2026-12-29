"""Parity tests for command refusals handled natively by the Rust binary (non-sending commands).

Every reachable PolicyError across the 33 non-sending commands is compared against the Python
engine in both English and Spanish with `CHORASTRA_PYTHON=no-such-python`, checking stdout,
stderr, exit code (2), SQLite tables and files on disk. Explicit defer cases verify that Rust
does not over-answer commands or runtime errors that still belong to Python.
"""
from __future__ import annotations

import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import unittest
import zipfile
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path

from chorastra.store import Store
from tests.test_rust_copies import OLD, add_to_copy, fill_files, with_copy
from tests.test_rust_init import _make_dir_link, _remove_tree
from tests.test_rust_parity import PYTHON, ROOT, RUST, Comparing, fill
from tests.test_rust_ready import serve
from tests.test_rust_review import AFTER, BEFORE, World, clean, steady, write
from tests.test_rust_setup import _take_port_turn
from tests.test_rust_upkeep import ENGINE, SameSteps

STRIP_PREFIXES = ("CHORASTRA", "ORQ", "CLAUDE", "CODEX", "AGY", "ANTIGRAVITY")
STRIP_KEYS = ("NO_COLOR", "FORCE_COLOR", "COLUMNS", "COLORTERM", "WT_SESSION", "TERM", "TERM_PROGRAM")
FAKE_SECRET = "ghp_" + "a1B2" * 10
LANGS = ("en", "es")
USAGE = r"(?m)^\s*(usage|uso): "


def _clean_env(base_env: dict[str, str] | None = None) -> dict[str, str]:
    src = os.environ if base_env is None else base_env
    return {
        k: v
        for k, v in src.items()
        if not k.startswith(STRIP_PREFIXES) and k not in STRIP_KEYS
    }


def _make_junction(link: Path, target: Path) -> bool:
    """Create a directory junction on Windows (space-safe) or a directory symlink on POSIX."""
    if os.name == "nt":
        proc = subprocess.run(f'mklink /J "{link}" "{target}"', shell=True, capture_output=True)
        if proc.returncode == 0 and (link.is_junction() or link.is_symlink()):
            return True
    try:
        link.symlink_to(target, target_is_directory=True)
        return True
    except OSError:
        return False


def _can_make_junction(tmp: Path) -> bool:
    probe_out = tmp / "_probe_out"
    probe_link = tmp / "_probe_link"
    probe_out.mkdir(exist_ok=True)
    if probe_link.exists() or probe_link.is_symlink():
        return True
    ok = _make_junction(probe_link, probe_out)
    if ok:
        try:
            probe_link.rmdir() if probe_link.is_dir() else probe_link.unlink()
        except OSError:
            pass
    return ok


def _make_zip(path: Path, entries: list[tuple[str, bytes] | tuple[str, bytes, int]]) -> None:
    """Create a zip archive, optionally specifying Unix external_attr for symlink entries."""
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as zf:
        for item in entries:
            if len(item) == 2:
                name, data = item
                zf.writestr(name, data)
            else:
                name, data, ext_attr = item
                info = zipfile.ZipInfo(name)
                info.external_attr = ext_attr
                zf.writestr(info, data)


def _init_git_repo(folder: Path, files: dict[str, bytes]) -> None:
    folder.mkdir(parents=True, exist_ok=True)
    write(folder, files)
    git_env = _clean_env() | {
        "GIT_AUTHOR_DATE": "2026-01-01T00:00:00Z",
        "GIT_COMMITTER_DATE": "2026-01-01T00:00:00Z",
    }
    for cmd in (["init", "-q"], ["add", "."], ["commit", "-qm", "init"]):
        subprocess.run(
            ["git", "-c", "user.name=t", "-c", "user.email=t@example.org", "-c", "commit.gpgsign=false", *cmd],
            cwd=folder,
            check=True,
            capture_output=True,
            env=git_env,
        )


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestReadRefusals(Comparing):
    """Read-only refusals across config, query, note, memory, context, admin, init, brief and template."""

    @classmethod
    def setUpClass(cls) -> None:
        cls._tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.addClassCleanup(cls._tmp.cleanup)
        cls.tmp = Path(cls._tmp.name).resolve()
        cls.iso = cls.tmp / "iso_appdata"
        cls.iso.mkdir()
        cls.homes: dict[str, Path] = {}
        for lang in LANGS:
            home = cls.tmp / f"base_{lang}"
            home.mkdir()
            (home / "config.json").write_text(
                json.dumps(
                    {
                        "language": lang,
                        "local_models": [
                            {
                                "name": "mine",
                                "model": "mine",
                                "style": "ollama",
                                "vision": False,
                                "url": "http://127.0.0.1:11434/api/chat",
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )
            (home / "protected_paths.json").write_text(
                json.dumps({"components": ["secret-vault"], "excluded_local_models": ["banned-model"]}),
                encoding="utf-8",
            )
            fill(home, 2, 4)
            cls.homes[lang] = home
        cls.git_repo = cls.tmp / "sample_repo"
        _init_git_repo(cls.git_repo, {"alpha.py": b"def hello():\n    return 1\n"})
        cls.protected_dir = cls.tmp / "secret-vault"
        cls.protected_dir.mkdir()
        (cls.protected_dir / "note.txt").write_text("hi\n", encoding="utf-8")

    def run_both(self, home, args, stdin=b"", rust_only=True, **env):
        base = _clean_env() | {
            "CHORASTRA_HOME": str(home),
            "PYTHONPATH": str(ROOT),
            "CHORASTRA_PYTHON": sys.executable,
            "CHORASTRA_FICHA_AUTO": "0",
            "LOCALAPPDATA": str(self.iso),
            "XDG_DATA_HOME": str(self.iso),
            "XDG_CONFIG_HOME": str(self.iso),
            **env,
        }
        broken = base | {"CHORASTRA_PYTHON": "no-such-python"} if rust_only else base
        return [
            subprocess.run([*command, *args], input=stdin, capture_output=True, env=e, cwd=self.tmp, timeout=60)
            for command, e in ((PYTHON, base), ([str(RUST)], broken))
        ]

    def same_refusal(self, case):
        home, args, kw = case
        expected_code = kw.pop("expected_code", 2)
        python, rust = self.run_both(home, args, **kw)
        if python.returncode != expected_code:
            return f"expected exit {expected_code}, got python={python.returncode} for {args}: {python.stderr!r}"
        if re.search(USAGE, python.stderr.decode("utf-8", "replace")):
            return f"how the command is written, not a refusal: {args}: {python.stderr!r}"
        if (python.returncode, python.stdout, python.stderr) != (rust.returncode, rust.stdout, rust.stderr):
            return (
                f"{home.name} {args} {kw}\n"
                f"PY ({python.returncode}): out={python.stdout!r} err={python.stderr!r}\n"
                f"RS ({rust.returncode}): out={rust.stdout!r} err={rust.stderr!r}"
            )
        return True

    def assert_refusals(self, cases):
        with ThreadPoolExecutor(8) as pool:
            for case, result in zip(cases, pool.map(self.same_refusal, cases)):
                with self.subTest(home=case[0].name, args=case[1], env=case[2]):
                    self.assertIs(result, True, result)

    def _bad_home(self, label: str, lang: str, config_obj, protected_obj=None) -> Path:
        home = self.tmp / f"cfg_{label}_{lang}"
        if not home.exists():
            home.mkdir()
            Store(home / "chorastra.db")
            if isinstance(config_obj, str):
                (home / "config.json").write_text(config_obj, encoding="utf-8")
            else:
                (home / "config.json").write_text(json.dumps(config_obj), encoding="utf-8")
            if protected_obj is not None:
                (home / "protected_paths.json").write_text(json.dumps(protected_obj), encoding="utf-8")
        return home

    def test_config_and_protection_schema_refusals(self):
        cases = []
        for lang in LANGS:
            bad_configs = [
                ("non_obj", [1, 2]),
                ("providers_list", {"language": lang, "providers": []}),
                ("allow_int", {"language": lang, "allow_commercial": 1}),
                ("allow_str", {"language": lang, "allow_commercial": "true"}),
                ("allow_null", {"language": lang, "allow_commercial": None}),
                ("auto_int", {"language": lang, "auto_commercial": 0}),
                ("reserve_neg", {"language": lang, "quota_reserve_pct": -1}),
                ("reserve_hi", {"language": lang, "quota_reserve_pct": 101}),
                ("reserve_bool", {"language": lang, "quota_reserve_pct": True}),
                ("budget_zero", {"language": lang, "context_char_budget": 0}),
                ("budget_neg", {"language": lang, "context_char_budget": -5}),
                ("timeout_zero", {"language": lang, "timeout_s": 0}),
                ("prov_non_obj", {"language": lang, "providers": {"claude": "bad"}}),
                ("prov_en_int", {"language": lang, "providers": {"claude": {"enabled": 1}}}),
                ("prov_auto_str", {"language": lang, "providers": {"claude": {"auto": "yes"}}}),
                ("prov_data_str", {"language": lang, "providers": {"claude": {"data": "public"}}}),
                ("lm_non_list", {"language": lang, "local_models": {}}),
                ("lm_non_obj", {"language": lang, "local_models": [123]}),
                ("lm_bad_name", {"language": lang, "local_models": [{"name": "Bad/Name", "model": "m", "style": "ollama", "vision": False, "url": "http://127.0.0.1:11434/api/chat"}]}),
                ("lm_reserved", {"language": lang, "local_models": [{"name": "claude", "model": "m", "style": "ollama", "vision": False, "url": "http://127.0.0.1:11434/api/chat"}]}),
                ("lm_fake", {"language": lang, "local_models": [{"name": "fake-one", "model": "m", "style": "ollama", "vision": False, "url": "http://127.0.0.1:11434/api/chat"}]}),
                ("lm_long_name", {"language": lang, "local_models": [{"name": "a" * 21, "model": "m", "style": "ollama", "vision": False, "url": "http://127.0.0.1:11434/api/chat"}]}),
                (
                    "lm_dup_name",
                    {
                        "language": lang,
                        "local_models": [
                            {"name": "dup", "model": "m1", "style": "ollama", "vision": False, "url": "http://127.0.0.1:11434/api/chat"},
                            {"name": "dup", "model": "m2", "style": "ollama", "vision": False, "url": "http://127.0.0.1:11434/api/chat"},
                        ],
                    },
                ),
                ("lm_empty_model", {"language": lang, "local_models": [{"name": "m1", "model": "   ", "style": "ollama", "vision": False, "url": "http://127.0.0.1:11434/api/chat"}]}),
                ("lm_bad_style", {"language": lang, "local_models": [{"name": "m1", "model": "m", "style": "grpc", "vision": False, "url": "http://127.0.0.1:11434/api/chat"}]}),
                ("lm_bad_vision", {"language": lang, "local_models": [{"name": "m1", "model": "m", "style": "ollama", "vision": "yes", "url": "http://127.0.0.1:11434/api/chat"}]}),
                ("lm_url_space", {"language": lang, "local_models": [{"name": "m1", "model": "m", "style": "ollama", "vision": False, "url": "http://127.0.0.1:11434/a b"}]}),
                ("lm_url_remote", {"language": lang, "local_models": [{"name": "m1", "model": "m", "style": "ollama", "vision": False, "url": "http://example.org:11434/api/chat"}]}),
            ]
            for label, cfg in bad_configs:
                home = self._bad_home(label, lang, cfg)
                cases.append((home, ["list"], {"rust_only": True}))
            # Verify other read commands also refuse bad config natively
            bad_h = self._bad_home("allow_int", lang, {"language": lang, "allow_commercial": 1})
            for cmd in (["today"], ["models"], ["usage"], ["report"], ["sessions"], ["check"], ["reconcile"], ["handoff"]):
                cases.append((bad_h, cmd, {"rust_only": True}))
            # Protected paths schema errors
            p_non_obj = self._bad_home("prot_non_obj", lang, {"language": lang}, protected_obj=[1])
            p_bad_list = self._bad_home("prot_bad_list", lang, {"language": lang}, protected_obj={"components": "not-a-list"})
            p_bad_item = self._bad_home("prot_bad_item", lang, {"language": lang}, protected_obj={"excluded_local_models": [""]})
            for ph in (p_non_obj, p_bad_list, p_bad_item):
                cases.append((ph, ["map", "--repo", str(self.git_repo)], {"rust_only": True}))
                cases.append((ph, ["init", str(self.git_repo), "--approve", "1", "--yes"], {"rust_only": True}))
                cases.append((ph, ["check"], {"rust_only": True}))
            # Check launcher schema errors (requires a configured local model matching the launcher key)
            ollama_model = [{"name": "ollama", "model": "m", "style": "ollama", "vision": False, "url": "http://127.0.0.1:11434/api/chat"}]
            for label, launchers, prot in (
                ("l_non_dict", [], None),
                ("l_bad_entry", {"ollama": "bad"}, None),
                ("l_missing_fields", {"ollama": {"script": "run.py"}}, None),
                ("l_protected", {"ollama": {"script": "secret-vault/run.py", "profile": "p"}}, {"components": ["secret-vault"]}),
            ):
                lh = self._bad_home(label, lang, {"language": lang, "local_models": ollama_model, "local_launchers": launchers}, protected_obj=prot)
                cases.append((lh, ["check"], {"rust_only": True}))
        self.assert_refusals(cases)

    def test_addresses_of_local_models(self):
        """What is an address of this computer, however it is written, and what is not."""
        good = ("http://127.0.0.1:9", "HTTP://LOCALHOST:9/", "http://[::1]:9/v1/", "http://127.0.0.1", "http://localhost:/a@b", "http://127.0.0.1:9?", "http://127.0.0.1:9/#")
        bad = ("", "https://127.0.0.1:9", "http://127.0.0.2:9", "http://127.0.0.1:8080", "http://a@127.0.0.1:9", "http://127.0.0.1:9/?a", "http://127.0.0.1:9/#a", "http://127.0.0.1:x", "http://127.0.0.1:99999", "http://localhost.example:9", "//127.0.0.1:9")
        cases = []
        for n, (url, code) in enumerate([(url, 0) for url in good] + [(url, 2) for url in bad]):
            model = {"name": "mine", "model": "m", "style": "openai", "vision": False, "url": url}
            cases.append((self._bad_home(f"url{n}", "en", {"language": "en", "local_models": [model]}), ["list"], {"expected_code": code}))
        self.assert_refusals(cases)

    def test_query_note_memory_context_and_admin_refusals(self):
        cases = []
        long_id = "T-" + "x" * 120
        for lang in LANGS:
            h = self.homes[lang]
            cases += [
                # show
                (h, ["show", "T-missing"], {"rust_only": True}),
                (h, ["show", "T-missing", "--json"], {"rust_only": True}),
                (h, ["show", "T-café 🚀", "--plain"], {"rust_only": True, "COLUMNS": "40"}),
                (h, ["show", long_id], {"rust_only": True, "COLUMNS": "40"}),
                # list / report --since
                (h, ["list", "--since", "today"], {"rust_only": True}),
                (h, ["list", "--since", "2026-02-30"], {"rust_only": True}),
                (h, ["list", "--since", "2026-13-01", "--plain"], {"rust_only": True}),
                (h, ["report", "--since", "today"], {"rust_only": True}),
                (h, ["report", "--since", "2026-02-30"], {"rust_only": True}),
                # search (including ordering: query length checked before project, invalid project before needles)
                (h, ["search", ""], {"rust_only": True}),
                (h, ["search", "a"], {"rust_only": True}),
                (h, ["search", "a b"], {"rust_only": True}),
                (h, ["search", "hello", "--project", "bad/proj"], {"rust_only": True}),
                (h, ["search", "hello", "--project", "café 🚀"], {"rust_only": True}),
                (h, ["search", "hello", "--project", "x" * 65], {"rust_only": True}),
                (h, ["search", "a", "--project", "bad/proj"], {"rust_only": True}),
                (h, ["search", "a b", "--project", "bad/proj"], {"rust_only": True}),
                # note add
                (h, ["note", "add", "bogus", "hello"], {"rust_only": True}),
                (h, ["note", "add", "café 🚀", "hello"], {"rust_only": True}),
                (h, ["note", "add", "rule"], {"rust_only": True}),
                (h, ["note", "add", "rule", ""], {"rust_only": True}),
                # memory accept/reject
                (h, ["memory", "accept"], {"rust_only": True}),
                (h, ["memory", "reject"], {"rust_only": True}),
                # context
                (h, ["context", "--repo", str(self.git_repo)], {"rust_only": True}),
                (h, ["context", "--repo", str(self.git_repo), ""], {"rust_only": True}),
                (h, ["context", "--repo", str(self.git_repo), "auto"], {"rust_only": True}),
                # quota set
                (h, ["quota", "set"], {"rust_only": True}),
                (h, ["quota", "set", "claude"], {"rust_only": True}),
                (h, ["quota", "set", "claude", "--remaining", "-0.1"], {"rust_only": True}),
                (h, ["quota", "set", "claude", "--remaining", "100.1"], {"rust_only": True}),
                (h, ["quota", "set", "claude", "--remaining", "nan"], {"rust_only": True}),
                (h, ["quota", "set", "claude", "--remaining", "inf"], {"rust_only": True}),
                (h, ["quota", "set", "claude", "--remaining=-inf"], {"rust_only": True}),
                # account set
                (h, ["account", "set"], {"rust_only": True}),
                (h, ["account", "set", "codex"], {"rust_only": True}),
                (h, ["account", "set", "codex", ""], {"rust_only": True}),
                # settings
                (h, ["settings", "language", "fr"], {"rust_only": True}),
                (h, ["settings", "language", "año 🚀", "--plain"], {"rust_only": True, "COLUMNS": "40"}),
                (h, ["settings", "auxiliary", "ghost"], {"rust_only": True}),
                (h, ["settings", "auxiliary", "claude"], {"rust_only": True}),
                (h, ["settings", "bogus", "1"], {"rust_only": True}),
                # local-models
                (h, ["local-models", "bogus"], {"rust_only": True}),
                (h, ["local-models", "año 🚀"], {"rust_only": True}),
                (h, ["local-models", "discover", "http://example.org:11434"], {"rust_only": True}),
                (h, ["local-models", "discover", "http://127.0.0.1:11434/a b"], {"rust_only": True}),
                (h, ["local-models", "add"], {"rust_only": True}),
                (h, ["local-models", "add", ""], {"rust_only": True}),
                (h, ["local-models", "add", "banned-model"], {"rust_only": True}),
                (h, ["local-models", "add", "foo", "--url", "http://example.org:11434"], {"rust_only": True}),
                (h, ["local-models", "remove"], {"rust_only": True}),
                (h, ["local-models", "remove", "ghost"], {"rust_only": True}),
                (h, ["local-models", "remove", "año 🚀"], {"rust_only": True}),
                (h, ["local-models", "test"], {"rust_only": True}),
                (h, ["local-models", "test", "ghost"], {"rust_only": True}),
                # approvals
                (h, ["approvals", "--days", "-1"], {"rust_only": True}),
                (h, ["approvals", "--days", "-2.5"], {"rust_only": True}),
                # template list
                (h, ["template", "list", "--project", "bad/proj"], {"rust_only": True}),
                (h, ["template", "list", "--project", "café 🚀"], {"rust_only": True}),
                # brief (including ordering: project checked before version action)
                (h, ["brief", "bad/proj"], {"rust_only": True}),
                (h, ["brief", "café 🚀", "update", "--version", "x"], {"rust_only": True}),
                (h, ["brief", "web", "update", "--version", "20250101-000000"], {"rust_only": True}),
                (h, ["brief", "web", "accept", "--version", "20250101-000000"], {"rust_only": True}),
                (h, ["brief", "web", "discard", "--version", "20250101-000000"], {"rust_only": True}),
                (h, ["brief", "web", "view", "--version", "bad..ver"], {"rust_only": True}),
                (h, ["brief", "web", "view", "--version", "20990101-000000"], {"rust_only": True}),
                (h, ["brief", "web", "accept"], {"rust_only": True}),
                (h, ["brief", "web", "discard"], {"rust_only": True}),
                # init / nuevo (including ordering: approve fmt before protected folder)
                (h, ["init", str(self.git_repo), "--approve", "abc", "--yes"], {"rust_only": True}),
                (h, ["init", str(self.git_repo), "--approve", "0", "--yes"], {"rust_only": True}),
                (h, ["init", str(self.git_repo), "--approve", "-1", "--yes"], {"rust_only": True}),
                (h, ["init", str(self.git_repo), "--approve", "1,,2", "--yes"], {"rust_only": True}),
                (h, ["init", str(self.git_repo), "--approve", "99", "--yes"], {"rust_only": True}),
                (h, ["nuevo", str(self.protected_dir), "--approve", "1", "--yes"], {"rust_only": True}),
                (h, ["init", str(self.protected_dir), "--approve", "abc", "--yes"], {"rust_only": True}),
            ]
        self.assert_refusals(cases)

    def test_brief_pre_ctx_refusal_creates_no_files(self):
        """A pre-ctx brief refusal in an empty home must not create config.json or chorastra.db."""
        for lang in LANGS:
            for is_rust in (False, True):
                empty = self.tmp / f"empty_brief_{lang}_{is_rust}"
                empty.mkdir()
                env = _clean_env() | {
                    "CHORASTRA_HOME": str(empty),
                    "PYTHONPATH": str(ROOT),
                    "CHORASTRA_PYTHON": "no-such-python" if is_rust else sys.executable,
                    "LOCALAPPDATA": str(self.iso),
                    "XDG_DATA_HOME": str(self.iso),
                }
                cmd = [str(RUST)] if is_rust else PYTHON
                res = subprocess.run([*cmd, "brief", "bad/proj"], capture_output=True, env=env, cwd=self.tmp, timeout=30)
                self.assertEqual(res.returncode, 2)
                self.assertEqual(list(empty.iterdir()), [])


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestStateRefusals(SameSteps):
    """Stateful refusals: stdout, stderr, exit code 2, full DB and files must match Python."""

    def assert_refusal_steps(self, *cases, expected_codes: list[int] | None = None):
        with ThreadPoolExecutor(6) as pool:
            for case, (python, rust) in zip(cases, pool.map(self.both, enumerate(cases))):
                for name in python:
                    with self.subTest(steps=case["steps"], part=name, lang=case.get("config", {}).get("language", "en")):
                        self.assertEqual(rust[name], python[name])
                codes = [entry[1] for entry in rust["said"]]
                want = expected_codes if expected_codes is not None else [2] * len(case["steps"])
                with self.subTest(steps=case["steps"], part="codes"):
                    self.assertEqual(codes, want)
                for step, _, _, errors in rust["said"]:
                    with self.subTest(step=step, part="a reason, not how the command is written"):
                        self.assertNotRegex(errors, USAGE)

    def test_template_refusals(self):
        cases = []
        for lang in LANGS:
            cases += [
                {
                    "config": {"language": lang},
                    "sql": ["INSERT INTO project_templates VALUES('web','plan','Plan','Hello')"],
                    "steps": [
                        ["template", "add", "name", "body", "--project", "bad/proj"],
                        ["template", "add", "", "body", "--project", "web"],
                        ["template", "add", "a" * 81, "body", "--project", "web"],
                        ["template", "add", "bad\x07name", "body", "--project", "web"],
                        ["template", "add", "ok", "   ", "--project", "web"],
                        ["template", "add", "ok", "x" * 20_001, "--project", "web"],
                        ["template", "add", "plan", "body", "--project", "web"],
                        ["template", "add", "PLAN", "body", "--project", "web"],
                        ["template", "remove", "plan", "--project", "bad/proj"],
                        ["template", "remove", "missing", "--project", "web"],
                        ["template", "remove", "café 🚀", "--project", "web", "--plain", {"COLUMNS": "40"}],
                    ],
                }
            ]
        self.assert_refusal_steps(*cases)

    def test_chat_refusals_and_partial_side_effects(self):
        cases = []
        for lang in LANGS:
            cases += [
                {
                    "config": {"language": lang},
                    "files": {"exists.md": b"keep me\n"},
                    "steps": [
                        ["chat", "bad/p", "one", "--title", "Hi"],
                        ["chat", "web", "bad/s", "--title", "Hi"],
                        ["chat", "web", "one", "--title", "   "],
                        ["chat", "web", "one", "--title", "x" * 81],
                        ["chat", "bad/p", "one", "--pin"],
                        ["chat", "web", "bad/s", "--unpin"],
                        # Ordering: existing export file refused before invalid project
                        ["chat", "bad/p", "bad/s", "--export", "@/exists.md"],
                        ["chat", "web", "one", "--export", "@/exists.md"],
                        # Branch refusals
                        ["chat", "web", "bad/s", "--branch", "T-done"],
                        ["chat", "bad/p", "one", "--branch", "T-done"],
                        ["chat", "web", "one", "--branch", "not-a-task"],
                        ["chat", "web", "one", "--branch", "T-agent"],
                        ["chat", "web", "one", "--branch", "T-missing"],
                        # Partial side effect: --title commits before --branch fails on missing task
                        ["chat", "web", "one", "--title", "Kept Title", "--branch", "T-missing"],
                    ],
                }
            ]
        self.assert_refusal_steps(*cases)

    def test_names_of_any_script(self):
        names = ("проект", "日本語", "شعر", "Ⅷ½²", "a٣", "ñandú_1")
        steps = [step for name in names for step in (
            ["template", "add", "Plan", "body", "--project", name], ["template", "list", "--project", name], ["chat", name, name, "--title", "Hi"],
            ["note", "add", "rule", "keep", "--project", name], ["permissions", name], ["brief", name], ["project", name])]
        self.assert_refusal_steps(*({"config": {"language": lang}, "steps": steps} for lang in LANGS), expected_codes=[0] * len(steps))

    def test_what_is_not_a_name(self):
        steps = [["template", "list", "--project", name] for name in ("/", "a/b", "·a", "€", "é" * 61)]
        self.assert_refusal_steps(*({"config": {"language": lang}, "steps": steps} for lang in LANGS))

    def test_decisions_about_a_task(self):
        steps = [
            ["cancel", "T-missing"], ["dismiss", "T-missing", "--reason", "x"], ["dismiss", "T-done", "--reason", "x"], ["verdict", "T-missing", "accepted"],
            ["verdict", "T-missing", "accepted", "--by", "claude"], ["verdict", "T-done", "accepted", "--by", "claude"], ["verdict", "T-done", "accepted", "--by", "claude", "--note", " "],
            ["verdict", "T-done", "rejected", "--attempt", "A-missing"]]
        self.assert_refusal_steps(*({"config": {"language": lang}, "steps": steps} for lang in LANGS))

    def test_project_instructions_add_remove_and_partial_effects(self):
        cases = []
        for lang in LANGS:
            cases += [
                {
                    "config": {"language": lang},
                    "home_files": {"protected_paths.json": json.dumps({"components": ["vault"]}).encode()},
                    "files": {
                        "ok.md": b"Valid instructions.\n",
                        "huge.md": ("a" * 20_001).encode(),
                        "vault/doc.md": b"protected\n",
                        ".ssh/id.md": b"ssh protected\n",
                        ".env": b"KEY=1\n",
                        "cert.pem": b"pem\n",
                        "priv.key": b"key\n",
                        ".netrc": b"netrc\n",
                        "bad.exe": b"bin\n",
                        "big.txt": b"x" * (512 * 1024 + 1),
                        "nul.txt": b"a\x00b",
                        "latin.txt": b"caf\xe9\n",
                        "secret.md": f"token = '{FAKE_SECRET}'\n".encode(),
                    },
                    "steps": [
                        ["project", "bad/proj"],
                        ["project", "café 🚀", "--plain", {"COLUMNS": "40"}],
                        # Ordering: huge instructions refused before bad project
                        ["project", "bad/proj", "--instructions", "@/huge.md"],
                        ["project", "web", "--instructions", "@/huge.md"],
                        # --add checks (all 10 steps)
                        ["project", "web", "--add", "@/vault/doc.md"],
                        ["project", "web", "--add", "@/.ssh/id.md"],
                        ["project", "web", "--add", "@/.env"],
                        ["project", "web", "--add", "@/cert.pem"],
                        ["project", "web", "--add", "@/priv.key"],
                        ["project", "web", "--add", "@/.netrc"],
                        ["project", "web", "--add", "@/missing.md"],
                        ["project", "web", "--add", "@/bad.exe"],
                        ["project", "web", "--add", "@/big.txt"],
                        ["project", "web", "--add", "@/nul.txt"],
                        ["project", "web", "--add", "@/latin.txt"],
                        ["project", "web", "--add", "@/secret.md"],
                        ["project", "bad/proj", "--add", "@/ok.md"],
                        # --remove checks
                        ["project", "web", "--remove", "../evil.md"],
                        ["project", "web", "--remove", "sub/a.md"],
                        ["project", "web", "--remove", ""],
                        # Partial side effect: --instructions persists before --add refuses .exe
                        ["project", "web", "--instructions", "@/ok.md", "--add", "@/bad.exe"],
                    ],
                }
            ]
        self.assert_refusal_steps(*cases)

    def test_project_bundle_export_and_import_refusals(self):
        cases = []
        for lang in LANGS:
            def _make_bundles(home: Path) -> None:
                root = home.parent
                (root / "nothing.zip").write_bytes(b"")
                _make_zip(root / "empty.zip", [])
                _make_zip(root / "many.zip", [(f"f{i}.txt", b"x") for i in range(201)])
                _make_zip(root / "unsafe_rel.zip", [("../evil.txt", b"x")])
                _make_zip(root / "unsafe_abs.zip", [("/abs.txt", b"x")])
                _make_zip(root / "symlink.zip", [("link.md", b"../x", 0o120777 << 16)])
                _make_zip(root / "bomb.zip", [("manifest.json", b'{"format":1,"project":"b"}'), ("big.txt", b"0" * (10 * 1024 * 1024 + 10))])
                _make_zip(root / "no_manifest.zip", [("notes.json", b"[]")])
                _make_zip(root / "bad_fmt.zip", [("manifest.json", b'{"format":99,"project":"b"}')])
                _make_zip(root / "bad_proj.zip", [("manifest.json", b'{"format":1,"project":"bad/p"}')])
                _make_zip(root / "bad_tpl_list.zip", [("manifest.json", b'{"format":1,"project":"b"}'), ("templates.json", b"{}")])
                _make_zip(root / "bad_tpl_name.zip", [("manifest.json", b'{"format":1,"project":"b"}'), ("templates.json", b'[{"name":"","body":"hi"}]')])
                _make_zip(root / "bad_tpl_body.zip", [("manifest.json", b'{"format":1,"project":"b"}'), ("templates.json", b'[{"name":"ok","body":"   "}]')])
                _make_zip(root / "bad_notes.zip", [("manifest.json", b'{"format":1,"project":"b"}'), ("notes.json", b"{}")])
                _make_zip(root / "bad_chats.zip", [("manifest.json", b'{"format":1,"project":"b"}'), ("chats.json", b"{}")])
                _make_zip(root / "vault" / "b.zip", [("manifest.json", b'{"format":1,"project":"b"}')])
                # Oversized zip file (> 5MB)
                (root / "huge.zip").write_bytes(b"PK" + b"\x00" * (5 * 1024 * 1024 + 10))
                (root / "exists.zip").write_bytes(b"already here")

            cases += [
                {
                    "config": {"language": lang},
                    "home_files": {"protected_paths.json": json.dumps({"components": ["vault"]}).encode()},
                    "prepare": _make_bundles,
                    "steps": [
                        # Export bundle: existing target checked before invalid project
                        ["project", "bad/p", "--export-bundle", "@/exists.zip", "--yes"],
                        ["project", "bad/p", "--export-bundle", "@/out.zip", "--yes"],
                        ["project", "empty-proj", "--export-bundle", "@/out.zip", "--yes"],
                        # Import bundle checks
                        ["project", "b", "--import-bundle", "@/vault/b.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/missing.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/huge.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/nothing.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/empty.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/many.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/unsafe_rel.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/unsafe_abs.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/symlink.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/bomb.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/no_manifest.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/bad_fmt.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/bad_proj.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/bad_tpl_list.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/bad_tpl_name.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/bad_tpl_body.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/bad_notes.zip", "--yes"],
                        ["project", "b", "--import-bundle", "@/bad_chats.zip", "--yes"],
                    ],
                }
            ]
        self.assert_refusal_steps(*cases)

    def test_permissions_refusals_and_side_effect_order(self):
        cases = []
        for lang in LANGS:
            cases += [
                {
                    "config": {"language": lang},
                    "steps": [
                        ["permissions", "bad/proj"],
                        ["permissions", "café 🚀"],
                        ["permissions", "web", "--tools", "MagicTool"],
                        ["permissions", "web", "--threshold", "-1"],
                        # Side effect: permissions.set_ writes permisos.json BEFORE render_permisos raises err_tools_empty
                        ["permissions", "web", "--mode", "ask", "--tools", "Edit"],
                    ],
                },
                {
                    "config": {"language": lang},
                    "home_files": {"permisos.json": b"[]"},
                    "steps": [["permissions", "web"]],
                },
                {
                    "config": {"language": lang},
                    "home_files": {"permisos.json": json.dumps({"web": {"modo": "yolo"}}).encode()},
                    "steps": [["permissions", "web"]],
                },
                {
                    "config": {"language": lang},
                    "home_files": {"permisos.json": json.dumps({"web": {"modo": "edicion", "herramientas": "Edit"}}).encode()},
                    "steps": [["permissions", "web"]],
                },
            ]
        self.assert_refusal_steps(*cases)

    def test_backup_restore_refusals(self):
        cases = []
        for lang in LANGS:
            def _bad_zip(home: Path) -> None:
                folder = home / "backups"
                folder.mkdir(exist_ok=True)
                _make_zip(folder / "nodata.zip", [("config.json", b"{}")])
                _make_zip(folder / "bad_db.zip", [("chorastra.db", b"not a sqlite file")])

            cases += [
                {
                    "config": {"language": lang},
                    "prepare": _bad_zip,
                    "steps": [
                        ["backup", "restore"],
                        ["backup", "restore", "missing.zip", "--yes"],
                        ["backup", "restore", "café 🚀.zip", "--yes"],
                        ["backup", "restore", "nodata.zip", "--yes"],
                        ["backup", "restore", "bad_db.zip", "--yes"],
                    ],
                },
                {
                    "config": {"language": lang},
                    "prepare": with_copy(),
                    "sql": [
                        "INSERT INTO tasks(id,kind,objective,status,created_at,updated_at) VALUES('T-busy','ask','x','running',1,1)",
                        "INSERT INTO attempts(id,task_id,provider,status) VALUES('A-busy','T-busy','claude','running')",
                    ],
                    "steps": [["backup", "restore", OLD, "--yes"]],
                },
            ]
        self.assert_refusal_steps(*cases)

    def test_local_models_add_refusals_with_mock_server(self):
        srv = serve({"/api/tags": {"models": [{"name": "local-a:1b"}, {"name": "banned-model"}]}})
        self.assertIsNotNone(srv)
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)
        url = f"http://127.0.0.1:{srv.server_address[1]}"
        cases = []
        for lang in LANGS:
            cases += [
                {
                    "config": {"language": lang},
                    "home_files": {"protected_paths.json": json.dumps({"excluded_local_models": ["banned-model"]}).encode()},
                    "steps": [
                        ["local-models", "add", "banned-model", "--url", url],
                        ["local-models", "add", "local-a:1b", "--url", url, "--name", "mine"],
                        ["local-models", "add", "local-a:1b", "--url", url, "--name", "claude"],
                        ["local-models", "add", "local-a:1b", "--url", url, "--name", "bad/name"],
                        ["local-models", "add", "local-a:1b", "--url", url, "--name", "fake-x"],
                    ],
                },
            ]
        self.assert_refusal_steps(*cases)

    def test_setup_add_local_refusal_and_language_partial_effect(self):
        _take_port_turn(self)
        srv = serve({"/api/tags": {"models": [{"name": "ok-model:1b"}, {"name": "banned:1b"}]}}, port=11434)
        if srv is None:
            self.skipTest("Local port 11434 is already in use")
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)
        cases = []
        for lang in LANGS:
            other = "es" if lang == "en" else "en"
            cases += [
                {
                    "config": {"language": lang},
                    "home_files": {"protected_paths.json": json.dumps({"excluded_local_models": ["banned:1b"]}).encode()},
                    "steps": [
                        ["setup", "--add-local", "missing-model"],
                        ["setup", "--add-local", "banned:1b"],
                        # Side effect: --language saves config + backup and prints saved line BEFORE --add-local refuses
                        ["setup", "--language", other, "--add-local", "missing-model"],
                    ],
                }
            ]
        self.assert_refusal_steps(*cases)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestLinkRefusals(unittest.TestCase):
    """Junction/symlink refusals created directly inside each run folder (never copied via copytree)."""

    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(_remove_tree, self.tmp)
        if not _can_make_junction(self.tmp):
            self.skipTest("OS or sandbox does not allow creating symlinks or junctions")
        self.iso = self.tmp / "iso"
        self.iso.mkdir()

    def _run_pair(self, setup_fn, args_fn):
        for lang in LANGS:
            results = []
            for is_rust in (False, True):
                run_dir = self.tmp / "run"
                _remove_tree(run_dir)
                home = run_dir / "home"
                home.mkdir(parents=True)
                Store(home / "chorastra.db")
                (home / "config.json").write_text(json.dumps({"language": lang}), encoding="utf-8")
                setup_fn(run_dir, home)
                env = _clean_env() | {
                    "CHORASTRA_HOME": str(home),
                    "PYTHONPATH": str(ROOT),
                    "CHORASTRA_FICHA_AUTO": "0",
                    "CHORASTRA_PYTHON": "no-such-python" if is_rust else sys.executable,
                    "LOCALAPPDATA": str(self.iso),
                    "XDG_DATA_HOME": str(self.iso),
                    "XDG_CONFIG_HOME": str(self.iso),
                }
                cmd = [str(RUST)] if is_rust else PYTHON
                res = subprocess.run([*cmd, *args_fn(run_dir, home)], capture_output=True, env=env, cwd=run_dir, timeout=60)
                results.append((res.returncode, res.stdout, res.stderr))
                _remove_tree(run_dir)
            with self.subTest(lang=lang):
                self.assertEqual(results[0][0], 2, results[0])
                self.assertEqual(results[1], results[0])

    def test_project_linked_knowledge_dir_refused(self):
        def _setup(run_dir: Path, home: Path):
            outside = run_dir / "outside_dir"
            outside.mkdir()
            (outside / "secret.md").write_text("secret\n", encoding="utf-8")
            (run_dir / "ok.md").write_text("ok\n", encoding="utf-8")
            linked = home / "proyectos" / "linked"
            linked.mkdir(parents=True)
            self.assertTrue(_make_junction(linked / "conocimiento", outside))

        self._run_pair(_setup, lambda r, h: ["project", "linked"])
        self._run_pair(_setup, lambda r, h: ["project", "linked", "--add", str(r / "ok.md")])
        self._run_pair(_setup, lambda r, h: ["project", "linked", "--remove", "secret.md"])

    def test_init_escaping_junction_refused(self):
        def _setup(run_dir: Path, home: Path):
            outside = run_dir / "outside_tests"
            outside.mkdir()
            proj = run_dir / "proj"
            _init_git_repo(
                proj,
                {
                    "AGENTS.md": b"# Rules\n",
                    ".gitignore": b".state/\n",
                    "docs/DECISIONS.md": b"# D\n",
                    "tasks/T1.json": b"{}\n",
                    "test_loose.py": b"x = 1\n",
                },
            )
            self.assertTrue(_make_junction(proj / "tests", outside))

        self._run_pair(_setup, lambda r, h: ["init", str(r / "proj"), "--approve", "1", "--yes"])


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestReviewAndCommitRefusals(unittest.TestCase):
    """Refusals across changes, apply, undo, discard and commit-task in both EN and ES."""

    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(clean, self.tmp)
        self.iso = self.tmp / "iso"
        self.iso.mkdir()

    def both(self, n: int, steps: list, options: dict) -> tuple:
        env = _clean_env() | {
            "LOCALAPPDATA": str(self.iso),
            "XDG_DATA_HOME": str(self.iso),
            "XDG_CONFIG_HOME": str(self.iso),
        }
        out = []
        for program in (PYTHON, [str(RUST)]):
            world = World(self.tmp / f"w{n}", **options)
            said = []
            for step in steps:
                if callable(step):
                    step(world)
                    continue
                args, look = (step[:-1], step[-1]) if isinstance(step[-1], dict) else (step, {})
                engine = look.get("engine")
                more = {
                    "CHORASTRA_HOME": str(world.home),
                    "PYTHONPATH": str(ROOT),
                    "CHORASTRA_FICHA_AUTO": "0",
                    "CHORASTRA_PYTHON": sys.executable if engine or program is PYTHON else "no-such-python",
                }
                result = subprocess.run(
                    [*program, *args],
                    capture_output=True,
                    env=env | more | {k: v for k, v in look.items() if k != "engine"},
                    cwd=ROOT,
                    timeout=60,
                    stdin=subprocess.DEVNULL,
                )
                said.append((args, result.returncode, steady(result.stdout), steady(result.stderr)))
            left = world.left()
            left["rows"] = re.sub(r'("(?:ts|applied_at|undone_at)":\s*)[0-9.e+]+', r"\1T", left["rows"])
            out.append((said, left))
            clean(world.root)
        return tuple(out)

    def compare_refusals(self, *cases):
        with ThreadPoolExecutor(6) as pool:
            for (python, rust), (steps, options, codes) in zip(
                pool.map(lambda item: self.both(item[0], item[1][0], item[1][1]), enumerate(cases)),
                cases,
            ):
                with self.subTest(steps=[s for s in steps if not callable(s)], lang=options.get("config", {}).get("language", "en")):
                    self.maxDiff = 4000
                    for one, other in zip(python[0], rust[0]):
                        self.assertEqual(one, other)
                    self.assertEqual(python[1], rust[1])
                    if codes is not None:
                        self.assertEqual([entry[1] for entry in rust[0]], codes)

    def test_workcopy_scope_hunk_and_target_refusals(self):
        def _outside_workcopy(world: World) -> None:
            outside = world.root / "escaped"
            outside.mkdir()
            with closing(sqlite3.connect(world.home / "chorastra.db")) as c, c:
                c.execute(
                    "INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES('T-out','agent','x','completed',1,1,?)",
                    (json.dumps({"workcopy": {"work": str(outside), "origen": str(world.repo), "modo": "copy"}}),),
                )

        def _make_dest_link(world: World) -> None:
            outside = world.root / "outside_dest"
            outside.mkdir()
            self.assertTrue(_make_junction(world.repo / "new", outside))

        def _make_work_link(world: World) -> None:
            outside = world.root / "outside_work"
            outside.mkdir()
            (outside / "x.txt").write_text("x\n", encoding="utf-8")
            self.assertTrue(_make_junction(world.work / "linked_dir", outside))

        def _add_protected_target(world: World) -> None:
            (world.home / "protected_paths.json").write_text(json.dumps({"components": ["vault"]}), encoding="utf-8")
            write(world.work, {"vault/secret.txt": b"x\n"})

        cases = []
        for lang in LANGS:
            cfg = {"language": lang}
            # Missing task, non-workcopy task, workcopy outside home, bad scope, bad hunk, ordering
            steps1 = [
                _outside_workcopy,
                ["changes", "T-missing"],
                ["apply", "T-missing", "--yes"],
                ["discard", "T-missing", "--yes"],
                ["commit-task", "T-missing", "--yes", "--message", "hi"],
                ["changes", "T-2"],
                ["apply", "T-2", "--yes"],
                ["discard", "T-2", "--yes"],
                ["changes", "T-out"],
                ["apply", "T-out", "--yes"],
                ["discard", "T-out", "--yes"],
                ["changes", "T-1", "--allow-path", "../evil"],
                ["changes", "T-1", "--deny-path", "/abs"],
                ["apply", "T-1", "--allow-path", "../evil", "--yes"],
                ["apply", "T-1", "--hunk", "badformat", "--yes"],
                ["apply", "T-1", "--bloque", "lf.txt:notanint", "--yes"],
                # Ordering: bad hunk format checked before invalid scope
                ["apply", "T-1", "--hunk", "bad", "--allow-path", "/abs", "--yes"],
            ]
            cases.append((steps1, {"config": cfg}, [2] * (len(steps1) - 1)))

            # Target validation refusals via --file
            steps2 = [
                ["apply", "T-1", "--file", "", "--yes"],
                ["apply", "T-1", "--file", "/etc/passwd", "--yes"],
                ["apply", "T-1", "--file", "C:rel.txt", "--yes"],
                ["apply", "T-1", "--file", "../escape.txt", "--yes"],
                ["apply", "T-1", "--file", ".git/config", "--yes"],
                ["apply", "T-1", "--file", ".state/db", "--yes"],
                ["apply", "T-1", "--file", ".", "--yes"],
            ]
            cases.append((steps2, {"config": cfg}, [2] * len(steps2)))

            # Destination symlink/junction, workcopy symlink/junction (when OS/sandbox allows), protected target
            if _can_make_junction(self.tmp):
                cases.append(([_make_dest_link, ["apply", "T-1", "--file", "new/dir/n.txt", "--yes"]], {"config": cfg}, [2]))
                cases.append(([_make_work_link, ["apply", "T-1", "--file", "linked_dir/x.txt", "--yes"]], {"config": cfg}, [2 if os.name == "nt" else 1]))      # elsewhere Git does not look inside
            cases.append(([_add_protected_target, ["apply", "T-1", "--file", "vault/secret.txt", "--yes"]], {"config": cfg}, [2]))
        self.compare_refusals(*cases)

    def test_undo_refusals(self):
        def _bad_ckpt_name(world: World) -> None:
            with closing(sqlite3.connect(world.home / "chorastra.db")) as c, c:
                c.execute(
                    "UPDATE tasks SET meta=json_set(meta, '$.applied', json('{\"checkpoint\":\"../escape\",\"applied\":[\"lf.txt\"]}')) WHERE id='T-1'"
                )

        def _missing_ckpt(world: World) -> None:
            with closing(sqlite3.connect(world.home / "chorastra.db")) as c, c:
                c.execute(
                    "UPDATE tasks SET meta=json_set(meta, '$.applied', json('{\"checkpoint\":\"20260101T000000-abcdef\",\"applied\":[\"lf.txt\"]}')) WHERE id='T-1'"
                )

        def _symlink_ckpt(world: World) -> None:
            outside = world.root / "fake_ckpt"
            outside.mkdir()
            (outside / "manifest.json").write_text("{}", encoding="utf-8")
            ckpts = world.home / "checkpoints"
            ckpts.mkdir(parents=True, exist_ok=True)
            self.assertTrue(_make_junction(ckpts / "20260101T000000-abcdef", outside))
            _missing_ckpt(world)

        def _bad_manifest_folder(world: World) -> None:
            ck = world.home / "checkpoints" / "20260101T000000-abcdef"
            ck.mkdir(parents=True, exist_ok=True)
            other = world.root / "other_folder"
            other.mkdir()
            (ck / "manifest.json").write_text(json.dumps({"origen": str(other), "archivos": {}}), encoding="utf-8")
            _missing_ckpt(world)

        cases = []
        for lang in LANGS:
            cfg = {"language": lang}
            cases.append(([["undo"], ["undo", "T-1"], ["undo", "T-missing"]], {"config": cfg}, [2, 2, 2]))
            cases.append(([_bad_ckpt_name, ["undo", "T-1", "--yes"]], {"config": cfg}, [2]))
            cases.append(([_missing_ckpt, ["undo", "T-1", "--yes"]], {"config": cfg}, [2]))
            if _can_make_junction(self.tmp):
                cases.append(([_symlink_ckpt, ["undo", "T-1", "--yes"]], {"config": cfg}, [2]))
            cases.append(([_bad_manifest_folder, ["undo", "T-1", "--yes"]], {"config": cfg}, [2]))
        self.compare_refusals(*cases)

    def test_commit_task_refusals(self):
        def _mark_committed(world: World) -> None:
            with closing(sqlite3.connect(world.home / "chorastra.db")) as c, c:
                c.execute("UPDATE tasks SET meta=json_set(meta, '$.commit', json('{\"sha\":\"deadbeef\"}')) WHERE id='T-1'")

        def _stage_applied_file(world: World) -> None:
            world.git("add", "lf.txt")

        def _point_to_subfolder(world: World) -> None:
            sub = world.repo / "src"
            with closing(sqlite3.connect(world.home / "chorastra.db")) as c, c:
                c.execute("UPDATE tasks SET meta=json_set(meta, '$.workcopy.folder', ?) WHERE id='T-1'", (str(sub),))

        def _lock_git_index(world: World) -> None:
            world.git("config", "user.name", "Test")
            world.git("config", "user.email", "t@example.org")
            (world.repo / ".git" / "index.lock").write_bytes(b"locked")

        cases = []
        for lang in LANGS:
            cfg = {"language": lang}
            # Unapplied task: need_git checked before empty message!
            cases.append(
                (
                    [
                        ["commit-task", "T-1", "--yes", "--message", ""],
                        ["commit-task", "T-1", "--yes", "--message", "valid"],
                    ],
                    {"config": cfg},
                    [2, 2],
                )
            )
            # Non-git workcopy cannot be committed even after apply
            cases.append(
                (
                    [
                        ["apply", "T-1", "--yes"],
                        ["commit-task", "T-1", "--yes", "--message", "valid"],
                    ],
                    {"config": cfg, "is_git": False},
                    [0, 2],
                )
            )
            # Applied git task: message, coauthor, staged, already committed
            cases.append(
                (
                    [
                        ["apply", "T-1", "--yes"],
                        ["commit-task", "T-1", "--yes"],
                        ["commit-task", "T-1", "--yes", "--message", "   "],
                        ["commit-task", "T-1", "--yes", "--message", "x" * 4001],
                        ["commit-task", "T-1", "--yes", "--message", "Fix bug\n\nCo-Authored-By: Bot <b@x.com>"],
                        _stage_applied_file,
                        ["commit-task", "T-1", "--yes", "--message", "valid msg"],
                        _mark_committed,
                        ["commit-task", "T-1", "--yes", "--message", "valid msg"],
                    ],
                    {"config": cfg},
                    [0, 2, 2, 2, 2, 2, 2],
                )
            )
            # Subfolder workcopy -> mismatched git root
            cases.append(
                (
                    [
                        ["apply", "T-1", "--yes"],
                        _point_to_subfolder,
                        ["commit-task", "T-1", "--yes", "--message", "valid"],
                    ],
                    {"config": cfg},
                    [0, 2],
                )
            )
            # Git error wrapped as exit 2 (locked index during git add)
            cases.append(
                (
                    [
                        ["apply", "T-1", "--yes"],
                        _lock_git_index,
                        ["commit-task", "T-1", "--yes", "--message", "valid"],
                    ],
                    {"config": cfg},
                    [0, 2],
                )
            )
        self.compare_refusals(*cases)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestDeferredCases(SameSteps):
    """Cases that Rust must still hand off to Python without over-answering."""

    def test_cases_that_must_defer_to_python(self):
        cases = []
        for lang in LANGS:
            cases += [
                {
                    "config": {"language": lang},
                    "files": {"plain_dir/a.txt": b"hi\n"},
                    "steps": [
                        ["note", "close", "abc", ENGINE],
                        ["memory", "accept", "abc", ENGINE],
                        ["permissions", "web", "--threshold", "abc", ENGINE],
                        ["project", "web", "--instructions", "@/no-such-file.md", ENGINE],
                        ["context", "--repo", "@/plain_dir", "auto", ENGINE],
                    ],
                },
            ]
        self.compare(*cases)

    def test_invalid_json_refused_natively_without_python(self):
        """With CHORASTRA_PYTHON=no-such-python, corrupt/BOM/NaN config.json is refused natively in Rust."""
        for name, raw, expected in (
            ("broken", b"{broken", b"config.json"),
            ("bom", b"\xef\xbb\xbf{}", b"UTF-8 BOM"),
            ("non_utf8", b"\xff\xfe", b"config.json"),
            ("nan_reserve", b'{"language": "en", "quota_reserve_pct": NaN}', b"quota_reserve_pct"),
        ):
            with self.subTest(name=name):
                tmp = Path(tempfile.mkdtemp()).resolve()
                self.addCleanup(clean, tmp)
                home = tmp / "data"
                home.mkdir()
                Store(home / "chorastra.db")
                (home / "config.json").write_bytes(raw)
                env = _clean_env() | {
                    "CHORASTRA_HOME": str(home),
                    "PYTHONPATH": str(ROOT),
                    "CHORASTRA_PYTHON": "no-such-python",
                }
                res = subprocess.run([str(RUST), "list"], capture_output=True, env=env, cwd=tmp, timeout=30)
                self.assertEqual(res.returncode, 2, res.stderr)
                self.assertEqual(res.stdout, b"")
                self.assertIn(expected, res.stderr)
                self.assertNotIn(b"Python", res.stderr + res.stdout)


if __name__ == "__main__":
    unittest.main()
