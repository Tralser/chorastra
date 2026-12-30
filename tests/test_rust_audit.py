"""An answer that a second model reviews must end the same, and be recorded the same, from the Rust program."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import subprocess
import tempfile
import time
import unittest
from pathlib import Path

from chorastra.store import Store
from tests.test_rust_ask import Sending
from tests.test_rust_chats import compaction, project_files, talk, together
from tests.test_rust_files import PNG
from tests.test_rust_parity import ROOT, RUST


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestAudit(Sending):
    @staticmethod
    def case(question, provider, auditor, *more, **rest):
        """Local servers are called by another program, which is not part of the comparison."""
        return {"args": [question, "-p", provider, "--auditor", auditor, *more], "local": "mine" in (provider, auditor) or "other" in (provider, auditor), **rest}

    def test_the_second_model_reviews_the_answer(self):
        case = self.case
        self.compare([
            case("¿Qué es «esto»?\n\nuna línea", "claude", "agy"),
            case("hola", "agy", "claude", "--auditor-model", "opus", config={"language": "es"}),
            case("hola", "claude", "claude", "-m", "sonnet", "--auditor-model=opus", "--effort", "high"),
            case("hola", "claude", "agy", "--json", env={"STUB_REVIEW": "VERDICT: ISSUES\n1. Falta algo.\nMEMORIA(rule): esto no se propone"}),
            case("hola", "mine", "other", "--json"),
            case("hola", "mine", "claude", "--plain", config={"language": "es"}),
            case("hola", "claude", "mine"),
            case("hola", "fake", "fake:stream", "--json"),
            case("uno", "claude", "agy-claude", "--and", "dos", "--timeout", "30"),
            case("hola", "claude", "agy", config={"model_defaults": {"claude": {"critique": "haiku", "*": "opus"}, "agy": {"critique": "neon"}}}),
        ])

    def test_the_verdict_is_read_from_its_own_line(self):
        reviews = ("Veredicto: con hallazgos\nx", "I think VERDICT: PASS", "VERDICT: maybe\n verdict : Needs  Changes ", "\n\n**Verdict:** ok\n", "x" * 600 + "\nVERDICT: PASS", "VERDICT: PASS.")
        self.compare([self.case("hola", "claude", "agy", "--json", env={"STUB_REVIEW": review}) for review in reviews])

    def test_a_chat_with_files_can_be_audited(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        image, text = (Path(folder.name).resolve() / name for name in ("a.png", "a.txt"))
        image.write_bytes(PNG)
        text.write_text("El agua del jardín\n", encoding="utf-8")
        chat, before = ("--session", "s", "--project", "general"), together(talk(5), project_files)
        self.compare([
            self.case("¿Y el agua del jardín?", "claude", "agy", *chat, before=before),
            self.case("¿Y el agua del jardín?", "agy", "claude", *chat, "--memory", "general", before=before),
            self.case("¿Y el agua del jardín?", "agy", "claude", *chat, "-f", str(text), before=talk(5)),
            self.case("hola", "claude", "fake", "--image", str(image), "-f", str(text)),
            self.case("hola", "claude", "agy", "-f", str(text), config={"context_char_budget": 30_000}),
            self.case("x" * 5000, "claude", "agy", *chat, before=before),
            self.case("hola", "claude", "agy", "--image", str(image), code=2),
            self.case("hola", "claude", "agy", *chat, "--data", "public", before=compaction(data="personal"), code=2,
                      config={"providers": {"claude": {"enabled": True, "data": ["public", "personal"]}, "agy": {"enabled": True, "data": ["public"]}}}),
        ])

    def test_the_audit_is_announced_while_the_answer_comes(self):
        home = self.home()
        process = subprocess.Popen([str(RUST), "ask", "hola", "-p", "fake:slow-ok", "--auditor", "fake"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                   stderr=subprocess.DEVNULL, cwd=ROOT, env=self.environment(home))
        self.addCleanup(process.wait)
        store, seen, deadline = Store(home / "chorastra.db"), [], time.monotonic() + 20
        while seen[-1:] != ["completed"] and time.monotonic() < deadline:
            rows = store.query("SELECT json_extract(meta,'$.audit.status') status FROM tasks WHERE kind='ask' AND id NOT LIKE '%old%'")
            seen += [row["status"] for row in rows if row["status"] not in seen]
            time.sleep(0.05)
        self.assertEqual(seen, ["pending", "completed"])

    def test_an_audit_that_fails_is_recorded(self):
        case = self.case
        self.compare([
            case("hola", "fake:fail", "claude", code=3),
            case("hola", "fake:ratelimit", "claude", "--json", code=3, config={"language": "es"}),
            case("hola", "claude", "fake:fail", code=3),
            case("hola", "claude", "fake:fail", "--json", code=3),
            case("hola", "claude", "fake:slow", "--timeout", "4", code=3),
            case("hola", "claude", "agy", code=3, env={"STUB_MODE": "review-limit"}),
        ])

    def test_the_engine_finishes_what_cannot_be_audited(self):
        case, engine = self.case, {"code": 3}
        self.compare([
            case("hola", "claude", "agy", config={"burst_max_commercial": 1}, **engine),
            case("hola", "claude", "agy", "--json", "--timeout", "20", config={"burst_max_commercial": 1, "language": "es"}, **engine),
            case("hola", "claude", "claude", "-m", "sonnet", "--auditor-model", "opus", "--plain", config={"burst_max_commercial": 1}, **engine),
            case("x" * 29_500, "claude", "agy", **engine),
            case("x" * 29_500, "claude", "agy", "--use-reserve", env={"STUB_MODE": "low"}, **engine),
        ])

    def test_what_cannot_be_asked_is_explained_by_the_engine(self):
        case, refused = self.case, {"code": 2}
        self.compare([
            case("hola", "claude", "claude", **refused),
            case("hola", "claude", "claude", "-m", "sonnet", **refused),
            case("hola", "agy", "agy", "--auditor-model", "hydrogen", **refused),
            case("hola", "mine", "mine", **refused),
            case("hola", "auto", "claude", **refused),
            case("hola", "claude", "agy", "-p", "mine", **refused),
            case("hola", "claude", "nobody", **refused),
            case("hola", "claude", "mine", "--data", "public", config={"providers": {"claude": {"enabled": True, "data": ["public"]}, "mine": {"enabled": True, "data": ["work"]}}}, **refused),
            case("hola", "mine", "claude", config={"allow_commercial": False}, **refused),
            case("hola", "mine", "claude", env={"STUB_MODE": "low"}, **refused),
            case("hola", "mine", "agy", env={"STUB_MODE": "signed-out"}, **refused),
            {"args": ["hola", "-p", "claude", "--auditor-model", "opus"], **refused},
        ])


if __name__ == "__main__":
    unittest.main()
