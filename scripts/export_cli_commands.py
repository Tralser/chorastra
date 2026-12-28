"""Export the CLI parser schema from `chorastra.cli_help.build_parser` to `chorastra/cli_commands.json`.

Python's `build_parser` remains the single source of truth; never edit `cli_commands.json` by hand.
Run `python -B scripts/export_cli_commands.py` whenever CLI commands, subcommands, options, or help
groups change, and verify with `python -B -m unittest tests.test_rust_help`.
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from chorastra import cli_help, messages

TARGET = ROOT / "chorastra" / "cli_commands.json"
_KEY_RE = re.compile(r"^@@KEY:([A-Za-z0-9_]+)@@$")


class _KeyProbe(dict):
    """Catalog wrapper that records the exact message key requested by `build_parser`."""

    def __getitem__(self, key: str) -> str:
        super().__getitem__(key)
        return f"@@KEY:{key}@@"

    def get(self, key: str, default=None):
        if key in self:
            return f"@@KEY:{key}@@"
        return default


def _extract_key(value: str | None) -> tuple[str | None, str | None]:
    """Return `(catalog_key, literal_text)` for a parser string."""
    if not value or value == argparse.SUPPRESS:
        return None, None
    match = _KEY_RE.match(value)
    if match:
        return match.group(1), None
    return None, value


def _serialize_default(value) -> object:
    if value is None or value == argparse.SUPPRESS:
        return None
    if isinstance(value, (bool, int, float, str)):
        return value
    if isinstance(value, (list, tuple)):
        return [_serialize_default(item) for item in value]
    raise TypeError(f"Unsupported argparse default value: {value!r}")


def _serialize_nargs(action: argparse.Action) -> str:
    if isinstance(action, argparse._SubParsersAction):
        return "A..."
    if action.nargs is None:
        return "1"
    return str(action.nargs)


def _serialize_kind(action: argparse.Action) -> str:
    if isinstance(action, argparse._HelpAction):
        return "help"
    if isinstance(action, argparse._VersionAction):
        return "version"
    if isinstance(action, argparse._SubParsersAction):
        return "subparsers"
    if isinstance(action, argparse._AppendAction):
        return "append"
    if isinstance(action, (argparse._StoreTrueAction, argparse._StoreFalseAction)):
        return "flag"
    if isinstance(action, argparse._StoreAction):
        return "flag" if action.nargs == 0 else "store"
    raise TypeError(f"Unsupported argparse action class: {type(action).__name__}")


def _serialize_type(action: argparse.Action) -> tuple[str | None, dict | None]:
    typ = action.type
    if typ is None:
        return None, None
    if typ is int:
        return "int", None
    if typ is float:
        return "float", None
    if getattr(typ, "__name__", None) == "_parse" and typ.__closure__:
        cells = {
            name: cell.cell_contents
            for name, cell in zip(typ.__code__.co_freevars, typ.__closure__)
        }
        if "mapping" in cells and "valid_display" in cells:
            return "choice_map", {
                "allowed": list(cells["mapping"].keys()),
                "shown": str(cells["valid_display"]),
            }
    raise TypeError(f"Unsupported argparse type callable on {action.dest!r}: {typ!r}")


def _serialize_metavar(metavar) -> str | None:
    if metavar is None or metavar == argparse.SUPPRESS:
        return None
    if isinstance(metavar, tuple):
        return " ".join(str(part) for part in metavar)
    return str(metavar)


def _serialize_action(action: argparse.Action) -> dict:
    suppressed = action.help == argparse.SUPPRESS
    help_key, help_literal = (None, None) if suppressed else _extract_key(action.help)
    kind = _serialize_kind(action)
    value_type, choice_map_spec = _serialize_type(action)

    subcommands = None
    choices = None
    if isinstance(action, argparse._SubParsersAction):
        help_by_name = {
            ca.dest: _extract_key(ca.help)[0]
            for ca in action._choices_actions
        }
        subcommands = [
            {
                "name": name,
                "help_key": help_by_name.get(name),
                "parser": _serialize_parser(subparser),
            }
            for name, subparser in action.choices.items()
        ]
    elif action.choices is not None:
        choices = [str(choice) for choice in action.choices]

    item: dict = {
        "kind": kind,
        "dest": action.dest,
        "nargs": _serialize_nargs(action),
    }
    if action.option_strings:
        item["flags"] = list(action.option_strings)
    if getattr(action, "required", False):
        item["required"] = True
    if isinstance(action, argparse._AppendAction):
        item["repeatable"] = True
    if suppressed:
        item["suppressed"] = True
    if help_key is not None:
        item["help_key"] = help_key
    if help_literal is not None:
        item["help_literal"] = help_literal
    metavar = _serialize_metavar(action.metavar)
    if metavar is not None:
        item["metavar"] = metavar
    default = _serialize_default(action.default)
    if default is not None:
        item["default"] = default
    if value_type is not None:
        item["value_type"] = value_type
    if choices is not None:
        item["choices"] = choices
    if choice_map_spec is not None:
        item["choice_map"] = choice_map_spec
    if subcommands is not None:
        item["subcommands"] = subcommands
    return item


def _serialize_parser(parser: argparse.ArgumentParser) -> dict:
    desc_key, _ = _extract_key(parser.description)
    mpm_key, _ = _extract_key(getattr(parser, "_missing_prompt_message", None))
    action_ids = {id(act): idx for idx, act in enumerate(parser._actions)}
    mutex_groups = [
        {
            "required": bool(group.required),
            "action_indices": [action_ids[id(act)] for act in group._group_actions if id(act) in action_ids],
        }
        for group in parser._mutually_exclusive_groups
    ]
    out: dict = {
        "prog": parser.prog,
        "actions": [_serialize_action(act) for act in parser._actions],
    }
    if desc_key is not None:
        out["description_key"] = desc_key
    if mpm_key is not None:
        out["missing_prompt_key"] = mpm_key
    if mutex_groups:
        out["mutex_groups"] = mutex_groups
    return out


def build_spec() -> dict:
    """Build the complete CLI schema dictionary directly from `build_parser`."""
    probe = _KeyProbe(messages.catalog("en"))
    cli_help.install_argparse_translator("en")
    parser = cli_help.build_parser(probe)
    return {
        "help_groups": [
            {"key": group_key, "commands": list(commands)}
            for group_key, commands in cli_help.HELP_GROUPS
        ],
        "essential_commands": sorted(cli_help.ESSENTIAL_COMMANDS),
        "spanish_aliases": dict(cli_help.SPANISH_COMMAND_ALIASES),
        "examples": {
            cmd_key: [
                {"command": ex_cmd, "help_key": desc_key}
                for ex_cmd, desc_key in rows
            ]
            for cmd_key, rows in cli_help.SUBCOMMAND_EXAMPLES.items()
        },
        "argparse_es": dict(cli_help._ARGPARSE_ES),
        "root": _serialize_parser(parser),
    }


def dump_spec(spec: dict) -> str:
    return json.dumps(spec, indent=2, ensure_ascii=False) + "\n"


def main() -> int:
    text = dump_spec(build_spec())
    TARGET.write_text(text, encoding="utf-8", newline="\n")
    print(f"Wrote {TARGET.relative_to(ROOT)} ({len(text)} bytes).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
