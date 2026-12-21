"""Tests for local-model agent mode over isolated working copies (simulated=True)."""
from __future__ import annotations

import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from chorastra import agent, local_agent, permisos, ui, ui_agent, ui_cmds, workcopy
from chorastra.adapters import Adapter, Spec
from chorastra.policy import load_config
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


class _FakeLocalModel(Adapter):
    name = "local-sim"
    commercial = False
    simulated = True
    account_key = "local-sim"
    family = "local"
    data_classes = frozenset({"personal", "public", "synthetic", "work"})

    def available(self) -> bool:
        return True

    def spec(self, prompt: str, model: str | None, resume=None, effort=None) -> Spec:
        return Spec(["fake"], prompt, {}, live=False)


class LocalAgentTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        self.repo = Path(self.tmp.name) / "repo"
        _init_repo(self.repo, {
            "app.py": b"def greet():\n    return 'hi'\n",
            "old.txt": b"remove me\n",
            ".env": b"SECRET=123\n",
        })
        cfg = {
            "language": "en",
            "allow_commercial": False,
            "auto_commercial": False,
            "local_models": [
                {"name": "local-sim", "model": "qwen3.5:4b", "url": "http://127.0.0.1:11434", "style": "ollama", "vision": False},
            ],
        }
        (self.home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")
        self.store = Store(self.home / "chorastra.db")
        permisos.set_(self.home, "general", modo="edicion", umbral_tokens=None)

    def tearDown(self):
        self.tmp.cleanup()

    def test_build_prompt_skips_credentials_and_includes_safe_files(self):
        prompt = local_agent.build_local_prompt(self.repo, "update greet in app.py", writes=True)
        self.assertIn("app.py", prompt)
        self.assertNotIn(".env", prompt)
        self.assertIn("<<<FILE:", prompt)

    def test_parse_and_apply_blocks_enforces_boundaries_and_scope(self):
        reply = (
            "<<<FILE: app.py>>>\n"
            "def greet():\n"
            "    return 'hello'\n"
            "<<<END>>>\n"
            "<<<FILE: ../escape.py>>>\n"
            "nope\n"
            "<<<END>>>\n"
            "<<<FILE: .env>>>\n"
            "nope\n"
            "<<<END>>>\n"
            "<<<DELETE: old.txt>>>\n"
            "Updated greet and removed old.txt."
        )
        blocks = local_agent.parse_edit_blocks(reply)
        self.assertEqual(len(blocks), 4)
        res = local_agent.apply_edit_blocks(self.repo, blocks, deny=[".github/**"])
        self.assertEqual(res["written"], ["app.py"])
        self.assertEqual(res["deleted"], ["old.txt"])
        self.assertEqual({b["path"] for b in res["blocked"]}, {"../escape.py", ".env"})
        self.assertEqual((self.repo / "app.py").read_text(encoding="utf-8"), "def greet():\n    return 'hello'\n")
        self.assertFalse((self.repo / "old.txt").exists())

    def test_patch_block_requires_unique_match_and_respects_scope(self):
        (self.repo / "dup.py").write_text("x = 1\nx = 1\n", encoding="utf-8")
        reply = (
            "<<<PATCH: app.py>>>\n"
            "<<<SEARCH>>>\n"
            "    return 'hi'\n"
            "<<<REPLACE>>>\n"
            "    return 'patched'\n"
            "<<<END>>>\n"
            "<<<PATCH: dup.py>>>\n"
            "<<<SEARCH>>>\n"
            "x = 1\n"
            "<<<REPLACE>>>\n"
            "x = 2\n"
            "<<<END>>>\n"
            "<<<PATCH: app.py>>>\n"
            "<<<SEARCH>>>\n"
            "does_not_exist()\n"
            "<<<REPLACE>>>\n"
            "noop()\n"
            "<<<END>>>\n"
            "<<<PATCH: ../outside.py>>>\n"
            "<<<SEARCH>>>\n"
            "a\n"
            "<<<REPLACE>>>\n"
            "b\n"
            "<<<END>>>\n"
        )
        blocks = local_agent.parse_edit_blocks(reply)
        self.assertEqual(len(blocks), 4)
        res = local_agent.apply_edit_blocks(self.repo, blocks)
        self.assertEqual(res["written"], ["app.py"])
        self.assertEqual((self.repo / "app.py").read_text(encoding="utf-8"), "def greet():\n    return 'patched'\n")
        self.assertEqual((self.repo / "dup.py").read_text(encoding="utf-8"), "x = 1\nx = 1\n")
        reasons = {b["path"]: b["reason"] for b in res["blocked"]}
        self.assertIn("matched 2 times", reasons["dup.py"])
        self.assertIn("not found", reasons["app.py"])
        self.assertIn("../outside.py", reasons)

    def test_run_agent_with_local_model_edits_isolated_copy_and_allows_work_data(self):
        cfg = load_config(self.home)
        adapter = _FakeLocalModel()
        reply = (
            "<<<FILE: app.py>>>\n"
            "def greet():\n"
            "    return 'work-safe'\n"
            "<<<END>>>\n"
            "Done."
        )

        def _fake_attempt(store, tid, aid, adp, prompt, model, run_dir, timeout_s, opts=None):
            self.assertIsNone(opts)
            self.assertIn("<<<FILE:", prompt)
            store.attempt_running(aid, 1)
            store.attempt_finish(aid, "succeeded", output=reply, usage={"input_total": 10, "input_cached": 0, "output": 8})

        with patch.object(agent, "run_attempt", side_effect=_fake_attempt):
            tid = agent.run_agent(
                self.store, cfg, self.home, self.repo, "change greet in app.py", "local-sim",
                data="work", adapter=adapter, modo="edicion", progress=False, auto_verify=False,
            )
        # Real folder is untouched until explicit apply.
        self.assertEqual((self.repo / "app.py").read_bytes(), b"def greet():\n    return 'hi'\n")
        info = agent.info_of(self.store, tid, cfg, home=self.home)
        changes = workcopy.changes(info)
        self.assertEqual([c["path"] for c in changes], ["app.py"])
        task, _ = self.store.task(tid)
        meta = json.loads(task["meta"])
        self.assertTrue(meta["local_agent"])
        self.assertEqual(meta["local_agent_edits"]["written"], ["app.py"])

    def test_continue_copy_reuses_working_copy_and_large_file_is_trimmed(self):
        cfg = load_config(self.home)
        adapter = _FakeLocalModel()
        big_file = self.repo / "big.py"
        big_file.write_text("# header\n" + ("value = 1\n" * 900), encoding="utf-8")
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@localhost", "add", "big.py"], cwd=self.repo, check=True)
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "big"], cwd=self.repo, check=True)
        prompt_big = local_agent.build_local_prompt(self.repo, "inspect header in big.py", writes=True)
        self.assertIn("trimmed to save tokens", prompt_big)

        def _fake_round1(store, tid, aid, adp, prompt, model, run_dir, timeout_s, opts=None):
            store.attempt_running(aid, 1)
            store.attempt_finish(
                aid, "succeeded",
                output="<<<FILE: app.py>>>\ndef greet():\n    return 'round1'\n<<<END>>>\n",
                usage={},
            )

        def _fake_round2(store, tid, aid, adp, prompt, model, run_dir, timeout_s, opts=None):
            store.attempt_running(aid, 1)
            store.attempt_finish(
                aid, "succeeded",
                output="<<<PATCH: app.py>>>\n<<<SEARCH>>>\nround1\n<<<REPLACE>>>\nround2\n<<<END>>>\n",
                usage={},
            )

        with patch.object(agent, "run_attempt", side_effect=_fake_round1):
            tid1 = agent.run_agent(
                self.store, cfg, self.home, self.repo, "round 1 greet", "local-sim",
                data="work", adapter=adapter, modo="edicion", progress=False, auto_verify=False,
            )
        info1 = agent.info_of(self.store, tid1, cfg, home=self.home)
        with patch.object(agent, "run_attempt", side_effect=_fake_round2):
            tid2 = agent.run_agent(
                self.store, cfg, self.home, self.repo, "fix greet", "local-sim",
                data="work", adapter=adapter, modo="edicion", progress=False, auto_verify=False,
                continue_from=tid1,
            )
        info2 = agent.info_of(self.store, tid2, cfg, home=self.home)
        self.assertEqual(info1["work"], info2["work"])
        self.assertEqual(info2["continued_from"], tid1)
        self.assertIn("round2", (Path(info2["cwd"]) / "app.py").read_text(encoding="utf-8"))
        # Real repo stays untouched.
        self.assertEqual((self.repo / "app.py").read_bytes(), b"def greet():\n    return 'hi'\n")
        # Different folder is rejected cleanly.
        other = Path(self.tmp.name) / "other"
        other.mkdir()
        with self.assertRaises(agent.PolicyError):
            agent.run_agent(
                self.store, cfg, self.home, other, "nope", "local-sim",
                data="work", adapter=adapter, modo="edicion", progress=False, auto_verify=False,
                continue_from=tid1,
            )

    def test_ui_agent_argv_and_cmds_allow_configured_local_profile(self):
        argv = ui_agent.agent_argv(
            {"folder": str(self.repo), "task": "edit", "provider": "local-sim", "data": "work"},
            home=self.home,
        )
        self.assertIn("local-sim", argv)
        built = ui_cmds.build(
            "agent",
            {"carpeta": str(self.repo), "tarea_txt": "edit", "provider": "local-sim", "data": "work"},
            {"claude", "agy", "codex", "local-sim"},
            True,
        )
        self.assertIn("--provider=local-sim", built)

    def test_js_syntax_clean(self):
        for name in ("ui_chat.js", "ui_panels.js", "ui_model_preferences.js"):
            path = Path(ui.__file__).with_name(name)
            res = subprocess.run(["node", "--check", str(path)], capture_output=True, text=True, check=False)
            self.assertEqual(res.returncode, 0, f"{name}: {res.stderr}")


if __name__ == "__main__":
    unittest.main()
