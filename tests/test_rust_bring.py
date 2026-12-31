"""The conversations of Codex and Claude Code that go on here, and what is checked in an answer without asking anybody."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import sqlite3
import threading
import unittest
from contextlib import closing
from http.server import ThreadingHTTPServer
from pathlib import Path

from tests.example_data import catalog
from tests.test_rust_agent import Models
from tests.test_rust_commands import RUST
from tests.test_rust_native import Alone

SECRET = "ghp_" + "a1B2" * 9


def write(path: Path, lines: list[dict]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("".join(json.dumps(line, ensure_ascii=False, separators=(",", ":")) + "\n" for line in lines), encoding="utf-8")


def claude(kind: str, content, at: str = "2026-12-01T10:00:00Z", **more) -> dict:
    return {"type": kind, "cwd": "/work/shop", "timestamp": at, "message": {"role": kind, "model": "claude-x", "content": content}, **more}


def codex(kind: str, text: str) -> dict:
    item = {"type": kind, "content": [{"type": "text", "text": text}]}
    return {"type": "event_msg", "timestamp": "2026-12-02T10:00:00Z", "payload": {"type": "item_completed", "item": item}}


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestBring(Alone):
    def others(self, home: Path) -> dict[str, str]:
        """What the other programs keep, in folders of their own."""
        talk = [claude("user", f"Fix the cart, my key is {SECRET}"), claude("assistant", [{"type": "text", "text": "It adds twice."}]),
                claude("user", [{"type": "tool_result", "content": "not for anybody"}]), claude("assistant", [{"type": "text", "text": "Fixed."}])]
        write(home / "claude" / "projects" / "shop" / "aaaa-1111.jsonl", [*talk, {"type": "custom-title", "customTitle": "The cart"}])
        write(home / "claude" / "projects" / "shop" / "bbbb-2222.jsonl", [claude("user", "From a program", entrypoint="sdk-cli")])
        start = {"type": "session_meta", "payload": {"id": "cccc-3333", "cwd": "/work/game", "source": "vscode"}}
        write(home / "codex" / "sessions" / "2026" / "12" / "02" / "rollout-1.jsonl", [start, codex("UserMessage", "A racing game"), codex("AgentMessage", "Four tracks.")])
        write(home / "codex" / "sessions" / "2026" / "12" / "02" / "rollout-2.jsonl",
              [{"type": "session_meta", "payload": {"id": "dddd-4444", "cwd": "/", "source": "exec"}}, codex("UserMessage", "By itself")])
        return {"CLAUDE_CONFIG_DIR": str(home / "claude"), "CODEX_HOME": str(home / "codex")}

    def turns(self, home: Path) -> list[tuple]:
        with closing(sqlite3.connect(home / "chorastra.db")) as c:
            return c.execute("SELECT json_extract(t.meta,'$.session'), t.objective, a.provider, a.output FROM tasks t JOIN attempts a ON a.task_id=t.id "
                             "ORDER BY t.created_at, t.rowid").fetchall()

    def test_only_what_the_user_said_is_listed(self):
        for language in ("en", "es"):
            home = self.home("list", language)
            env = self.others(home)
            code, out, err = self.run_one([str(RUST)], home, "bring", **env)
            self.assertEqual((code, err), (0, ""), out)
            for shown in ("aaaa-1111", "The cart", "/work/shop", "cccc-3333", "A racing game", "Codex", "Claude Code"):
                self.assertIn(shown, out)
            for hidden in ("bbbb", "dddd", "From a program", "By itself"):
                self.assertNotIn(hidden, out)
            self.assertEqual(self.turns(home), [])
            nothing = self.run_one([str(RUST)], home, "bring", CLAUDE_CONFIG_DIR=str(home / "none"), CODEX_HOME=str(home / "none"))
            self.assertIn(catalog(language)["bring_nothing"], nothing[1])

    def test_one_is_copied_without_secrets_and_goes_on(self):
        home = self.home("copy")
        env = self.others(home)
        path = home / "claude" / "projects" / "shop" / "aaaa-1111.jsonl"
        before = path.read_bytes()
        code, out, err = self.run_one([str(RUST)], home, "bring", "aaaa", "--project", "shop", **env)
        self.assertEqual((code, err), (0, ""), out)
        self.assertIn("1 new turn in shop/claude-aaaa1111", out)
        self.assertEqual(path.read_bytes(), before)
        [(chat, asked, who, said)] = self.turns(home)
        self.assertEqual((chat, who, said), ("claude-aaaa1111", "claude", "Fixed."))
        self.assertTrue(asked.startswith("Fix the cart") and SECRET not in asked, asked)

        # What was said since is all that comes the next time, and a name given here stays.
        self.assertEqual(self.run_one([str(RUST)], home, "chat", "shop", "claude-aaaa1111", "--title", "Mine")[0], 0)
        later = "2026-12-01T11:00:00Z"
        write(path, [*map(json.loads, before.decode().splitlines()), claude("user", "And the tax?", later), claude("assistant", [{"type": "text", "text": "Done."}], later)])
        self.assertIn("1 new turn", self.run_one([str(RUST)], home, "bring", "aaaa", "--project", "shop", **env)[1])
        self.assertEqual([turn[3] for turn in self.turns(home)], ["Fixed.", "Done."])
        self.assertIn("Mine", self.run_one([str(RUST)], home, "chat", "shop", "claude-aaaa1111")[1])

    def test_a_name_that_is_of_none_or_of_several_is_refused(self):
        home = self.home("refused")
        env = self.others(home)
        write(home / "claude" / "projects" / "shop" / "aaaa-5555.jsonl", [claude("user", "Another")])
        for name in ("zzzz", "aaaa"):
            code, _, err = self.run_one([str(RUST)], home, "bring", name, **env)
            self.assertEqual(code, 2)
            self.assertIn(name, err)
        self.assertEqual(self.turns(home), [])


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestSeal(Alone):
    """The figures, the files and the quotes of an answer are checked here, and what does not match is told."""

    def test_a_wrong_sum_is_told_and_a_right_one_is_counted(self):
        class Local(Models):
            answers = {"m": "The parts are 12 + 30 = 42 and 15 + 20 = 45."}
            asked: dict = {}

        server = ThreadingHTTPServer(("127.0.0.1", 0), Local)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        local = [{"name": "mine", "model": "m", "style": "ollama", "vision": False, "url": f"http://127.0.0.1:{server.server_address[1]}"}]
        for language in ("en", "es"):
            home = self.home("seal", language)
            (home / "config.json").write_text(json.dumps({"language": language, "quota_auto_s": 0, "local_models": local}), encoding="utf-8")
            code, out, err = self.run_one([str(RUST)], home, "ask", "Add them", "-p", "mine", "--project", "sums", "--session", "one")
            self.assertEqual(code, 0, out + err)
            with closing(sqlite3.connect(home / "chorastra.db")) as c:
                [(task, meta)] = c.execute("SELECT id, meta FROM tasks").fetchall()
            [found] = json.loads(meta)["seal"].values()
            self.assertEqual([(one["kind"], one.get("instead")) for one in found], [("sum", "35"), ("sum", None)], found)
            told = self.run_one([str(RUST)], home, "show", task)[1]
            self.assertIn(catalog(language)["seal_sum"].format(instead="35", what="15 + 20 = 45"), told)


if __name__ == "__main__":
    unittest.main()
