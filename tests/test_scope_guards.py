"""Tests for agent write-scope path patterns (0 tokens, EN & ES)."""
from __future__ import annotations

import contextlib
import io
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from chorastra import agent, cli, permissions, ui_agent, workcopy
from chorastra.adapters import Spec
from chorastra.policy import PolicyError, load_config
from chorastra.store import Store


def _init_repo(path: Path, files: dict[str, bytes]) -> None:
    path.mkdir(parents=True, exist_ok=True)
    for rel, content in files.items():
        dst = path / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_bytes(content)
    subprocess.run(["git", "init", "-q"], cwd=path, check=True)
    subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@localhost", "add", "-A"], cwd=path, check=True)
    subprocess.run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false",
         "commit", "-q", "-m", "init"],
        cwd=path, check=True,
    )


class _StubAgent:
    name = "claude"
    commercial = False
    simulated = True
    account_key = "stub"
    family = "claude"
    data_classes = frozenset({"personal", "public", "synthetic", "work"})

    def available(self) -> bool:
        return True

    def spec(self, prompt: str, model: str | None, cwd: str, effort: str | None = None,
             modo: str = "edicion", herramientas=None) -> Spec:
        return Spec(["stub"], prompt, {}, cwd=cwd, live=False)


def _fake_run(edits: dict[str, bytes]):
    def _run(store, tid, aid, adapter, prompt, model, run_dir, timeout_s, opts):
        cwd = Path(opts["cwd"])
        for rel, content in edits.items():
            dst = cwd / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.write_bytes(content)
        store.attempt_running(aid, 1)
        store.attempt_finish(aid, "succeeded", output="ok", usage={"input_total": 5, "input_cached": 0, "output": 3})
    return _run


class ScopeGuardsTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        self.repo = Path(self.tmp.name) / "repo"
        _init_repo(self.repo, {
            "docs/guide.md": b"old guide\n",
            "src/app.py": b"x = 1\n",
            ".github/workflows/ci.yml": b"name: ci\n",
        })
        self.store = Store(self.home / "chorastra.db")
        permissions.set_(self.home, "general", modo="edicion", umbral_tokens=None)

    def tearDown(self):
        self.tmp.cleanup()

    def _set_lang(self, lang: str) -> dict:
        cfg = load_config(self.home)
        cfg["language"] = lang
        (self.home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")
        return cfg

    def _make_task(self, edits, *, allow=None, deny=None) -> str:
        cfg = load_config(self.home)
        with patch.object(agent, "run_attempt", side_effect=_fake_run(edits)):
            return agent.run_agent(
                self.store, cfg, self.home, self.repo, "update docs", "claude",
                adapter=_StubAgent(), modo="edicion", progress=False, auto_verify=False,
                allow_paths=allow, deny_paths=deny,
            )

    def _cli(self, argv: list[str], lang: str = "en") -> tuple[int, str, str]:
        self._set_lang(lang)
        out, err = io.StringIO(), io.StringIO()
        with patch.dict(os.environ, {"CHORASTRA_HOME": str(self.home), "NO_COLOR": "1"}):
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                rc = cli.main(argv)
        return rc, out.getvalue(), err.getvalue()

    def test_pattern_matching_and_deny_precedence(self):
        violations = workcopy.check_scope(
            ["docs/guide.md", "docs/secret.env", "src/app.py", ".env"],
            allow=["docs/**"],
            deny=["**/.env", "*.env"],
        )
        by_path = {v["path"]: v["reason"] for v in violations}
        self.assertEqual(by_path, {
            "docs/secret.env": "denied_pattern",
            "src/app.py": "outside_allowed",
            ".env": "denied_pattern",
        })
        with self.assertRaises(PolicyError):
            workcopy.normalize_patterns(["../escape.py"])
        with self.assertRaises(PolicyError):
            workcopy.normalize_patterns(["/abs/path.py"])

    def test_cli_preview_and_apply_block_out_of_scope_files_in_en_and_es(self):
        tid = self._make_task(
            {
                "docs/guide.md": b"new guide\n",
                "src/app.py": b"x = 99\n",
                ".github/workflows/ci.yml": b"name: tampered\n",
            },
            allow=["docs/**"],
            deny=[".github/**"],
        )
        for lang, hdr in (("en", "Out-of-scope changes (2)"), ("es", "Cambios fuera de alcance (2)")):
            rc, out, _ = self._cli(["apply", tid], lang=lang)
            self.assertEqual(rc, 3)
            self.assertIn(hdr, out)
            self.assertIn("src/app.py", out)
            self.assertIn(".github/workflows/ci.yml", out)

        rc, out, err = self._cli(["apply", tid, "--yes"], lang="en")
        self.assertEqual(rc, 1)
        self.assertIn("Applied: 1", out)
        self.assertIn("src/app.py", err)
        self.assertIn(".github/workflows/ci.yml", err)
        self.assertEqual((self.repo / "docs/guide.md").read_bytes(), b"new guide\n")
        self.assertEqual((self.repo / "src/app.py").read_bytes(), b"x = 1\n")
        self.assertEqual((self.repo / ".github/workflows/ci.yml").read_bytes(), b"name: ci\n")

    def test_ui_agent_enforces_scope_and_reports_violations(self):
        tid = self._make_task(
            {"docs/guide.md": b"ui guide\n", "src/app.py": b"x = 42\n"},
            allow=["docs/**"],
        )
        data = ui_agent.get_changes(self.store, tid)
        self.assertEqual([v["path"] for v in data["scope_violations"]], ["src/app.py"])
        res = ui_agent.post_apply(self.store, tid, {"docs/guide.md": None, "src/app.py": None})
        self.assertEqual(res["applied"], ["docs/guide.md"])
        self.assertEqual([c["path"] for c in res["conflicts"]], ["src/app.py"])
        self.assertEqual((self.repo / "docs/guide.md").read_bytes(), b"ui guide\n")
        self.assertEqual((self.repo / "src/app.py").read_bytes(), b"x = 1\n")


if __name__ == "__main__":
    unittest.main()
