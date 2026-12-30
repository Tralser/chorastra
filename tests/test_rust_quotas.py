"""What is left of each plan, the models and the accounts must be read again the same by the Rust program."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import unittest

from chorastra.store import Store
from tests.test_rust_ask import Sending
from tests.test_rust_parity import RUST


def account(mark: str | None, label: str | None = "main", confirmed: int = 1):
    def before(home):
        with Store(home / "chorastra.db").tx() as c:
            c.execute("INSERT INTO accounts(provider,label,fingerprint,confirmed,source,observed_at) VALUES('agy',?,?,?,'test',2)", (label, mark, confirmed))
    return before


def command(*words, **options) -> dict:
    return {"command": list(words), "args": [], "owned": False, **options}


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestQuotas(Sending):
    CLIENTS = ("claude", "agy", "codex")

    def test_every_plan_is_read_again(self):
        spanish = {"config": {"language": "es"}}
        self.compare([command("quota", "--refresh"), command("quota", "show", "--refresh", **spanish), command("quota", "--refresh", env={"STUB_CODEX": "many", "COLUMNS": "50", "FORCE_COLOR": "1"})]
                     + [command("quota", "--refresh", env={"STUB_CODEX": state}, **more) for state in ("signed-out", "error", "old", "nothing", "closed", "gone", "noise") for more in ({}, spanish)]
                     + [command("quota", "--refresh", env={"STUB_MODE": mode}) for mode in ("usage-fails", "usage-noise", "low")])

    def test_the_account_of_antigravity_is_known_by_its_weeks(self):
        old, other = "Gemini Models=2020-01-05T00:00:00Z", "Gemini Models=2030-01-04T00:00:00Z"
        cases = [account(None), account(old), account(other), account(f"{old}|Other={old[14:]}"), account(old, None, 0), account(other, None, 0), account("Gemini Models=soon"), account("")]
        self.compare([command("quota", "--refresh", before=before) for before in cases] + [command("quota", "--refresh", config={"account": False})]
                     + [command("quota", "--refresh", env={"STUB_WEEK": "next week"}, before=account(None))])

    def test_the_user_names_an_account(self):
        def name(label, **options):
            return command("account", "set", "agy", label, **options)
        other = account("Gemini Models=2030-01-04T00:00:00Z")
        self.compare([name("main"), name("año"), name("main", before=account(None)), name("main", before=account("Gemini Models=2030-01-05T00:00:00Z", "main", 0)), name("main", before=other, config={"language": "es"}), name("new", config={"account": False}),
                      *(name(label, env={"STUB_MODE": mode}, before=before) for label in ("main", "año") for mode, before in (("usage-fails", None), ("usage-noise", other)))])

    def test_models_are_listed(self):
        self.compare([command("models", "--refresh"), command("models", "--list"), command("models", "--list", "--refresh", config={"language": "es"}, env={"COLUMNS": "40", "FORCE_COLOR": "1"}), command("models", "--list", env={"STUB_MODE": "usage-fails"})])

    def test_a_question_goes_on_after_a_new_week(self):
        ask = {"args": ["hola", "-p", "agy"]}
        self.compare([{**ask, "before": account("Gemini Models=2020-01-05T00:00:00Z")}, {**ask, "before": account(None)}, {**ask, "before": account("Gemini Models=2030-01-04T00:00:00Z"), "code": 2}, {**ask, "config": {"account": False}, "code": 2}])


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestWithoutClients(Sending):
    CLIENTS = ()

    def environment(self, home, **env):
        """Not even the Claude Code that whoever runs this has in their own folder."""
        return super().environment(home, **env, USERPROFILE=str(home), HOME=str(home))

    def test_what_is_not_installed_is_not_asked(self):
        self.compare([command("quota", "--refresh"), command("models", "--refresh", "--list"), command("account", "set", "agy", "main"), command("account", "set", "agy", "año", config={"language": "es"})])


if __name__ == "__main__":
    unittest.main()
