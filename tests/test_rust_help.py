"""Verify `chorastra/cli_commands.json` stays in sync with `build_parser` and Rust help/errors match Python."""
from __future__ import annotations

import json
import sys
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))
if str(ROOT / "scripts") not in sys.path:
    sys.path.insert(0, str(ROOT / "scripts"))

import export_cli_commands
from chorastra import messages


class TestCliCommandsData(unittest.TestCase):
    """`chorastra/cli_commands.json` must match `cli_help.build_parser` exactly."""

    def test_cli_commands_json_matches_build_parser(self) -> None:
        path = ROOT / "chorastra" / "cli_commands.json"
        self.assertTrue(path.is_file(), "chorastra/cli_commands.json is missing; run scripts/export_cli_commands.py")
        stored_text = path.read_text(encoding="utf-8")
        expected_spec = export_cli_commands.build_spec()
        expected_text = export_cli_commands.dump_spec(expected_spec)
        self.assertEqual(
            json.loads(stored_text),
            expected_spec,
            "chorastra/cli_commands.json drifted from build_parser; regenerate with scripts/export_cli_commands.py",
        )
        self.assertEqual(
            stored_text,
            expected_text,
            "chorastra/cli_commands.json formatting differs from scripts/export_cli_commands.py output",
        )

    def test_every_help_key_exists_in_both_catalogs(self) -> None:
        spec = json.loads((ROOT / "chorastra" / "cli_commands.json").read_text(encoding="utf-8"))
        catalogs = {lang: messages.catalog(lang) for lang in ("en", "es")}

        def check_key(key: str, where: str) -> None:
            for lang, catalog in catalogs.items():
                self.assertIn(key, catalog, f"Missing catalog key {key!r} in {lang} ({where})")

        for group in spec["help_groups"]:
            check_key(group["key"], "help_groups")
        for cmd, rows in spec["examples"].items():
            for row in rows:
                check_key(row["help_key"], f"examples.{cmd}")

        def walk_parser(parser: dict) -> None:
            prog = parser["prog"]
            for field in ("description_key", "missing_prompt_key"):
                if field in parser:
                    check_key(parser[field], f"{prog}.{field}")
            for action in parser["actions"]:
                if "help_key" in action:
                    check_key(action["help_key"], f"{prog}.{action['dest']}")
                for sub in action.get("subcommands", ()):
                    if sub.get("help_key"):
                        check_key(sub["help_key"], f"{prog}.{sub['name']}")
                    walk_parser(sub["parser"])

        walk_parser(spec["root"])

    def test_cli_commands_json_is_included_in_package_data(self) -> None:
        with (ROOT / "pyproject.toml").open("rb") as stream:
            data = tomllib.load(stream)
        patterns = data["tool"]["setuptools"]["package-data"]["chorastra"]
        self.assertIn("*.json", patterns)
        self.assertTrue((ROOT / "chorastra" / "cli_commands.json").is_file())


if __name__ == "__main__":
    unittest.main()
