"""What must hold in the whole code of the program, and no answer shows."""
from __future__ import annotations

import json
import re
import unittest
from pathlib import Path
from string import Formatter

ROOT = Path(__file__).resolve().parents[1]
TEXTS = {language: json.loads((ROOT / "rust" / "assets" / f"messages_{language}.json").read_text(encoding="utf-8")) for language in ("en", "es")}
KEY = r'"([a-z][a-z0-9_]*)"'


def sources() -> dict[str, str]:
    """The code of each file, without its own tests or its comments."""
    found = {}
    for path in sorted((ROOT / "rust" / "src").rglob("*.rs")):
        code = re.split(r"^#\[cfg\(test\)\]\nmod ", path.read_text(encoding="utf-8"), maxsplit=1, flags=re.M)[0]
        found[path.relative_to(ROOT / "rust" / "src").as_posix()] = re.sub(r"^\s*//.*$", "", code, flags=re.M)
    return found


def fields_of(key: str) -> set[str]:
    """The fields of a text, or of its singular and plural."""
    names = [name for name in (key, f"{key}_one", f"{key}_other") if name in TEXTS["en"]]
    return {f"{field}:{form}" if form else field for name in names for _, field, form, _ in Formatter().parse(TEXTS["en"][name]) if field}


WINDOW = {f"native/{path.name}": path.read_text(encoding="utf-8") for path in sorted((ROOT / "native" / "src").glob("*.rs"))}


class TestSources(unittest.TestCase):
    maxDiff = None
    sources = sources()

    def test_every_program_is_started_without_a_window(self) -> None:
        """`wait_for` and `process::start` hide it by themselves. A step of a plan writes in the console of the plan."""
        hides = ("without_window(", "wait_for(", "process::start(", "creation_flags(", "hide_console(", "-> io::Result<Command>", "-> Option<Command>")
        inherits = {("commands/plan_run.rs", "Command::new(own)")}
        launches, visible = 0, []
        for name, code in self.sources.items():
            for start in re.finditer(r"Command::new\((?:\w+)?", code):
                launches += 1
                around = code[max(0, start.start() - 600):start.start() + 1400]
                if not any(word in around for word in hides) and not any(name == file and code.startswith(text, start.start()) for file, text in inherits):
                    visible.append(f"{name}:{code.count(chr(10), 0, start.start()) + 1}")
        self.assertGreater(launches, 15)
        self.assertEqual(visible, [])

    def test_every_text_exists_and_receives_its_fields(self) -> None:
        missing, wrong, checked = [], [], 0
        call = re.compile(rf'(?:(?:texts?|language|session\.texts|self\.texts)\.get\(|\.(?:with|count|count_with)\(|Stop::\w+\((?:[\w.&]+, )?|refused\(|texts\.\w+\()\s*{KEY}((?:,\s*&\[(?:[^\[\]]|\[[^\[\]]*\])*\])?)')
        for name, code in (self.sources | WINDOW).items():
            for found in call.finditer(code):
                key, given = found[1], found[2]
                is_known = key in TEXTS["en"] or f"{key}_other" in TEXTS["en"]
                if not is_known:
                    if re.match(r"(?:cli|err|app|agent|init|guard|ui)_", key):
                        missing.append(f"{name}: {key}")
                    continue
                if not given or "count" in found[0].split("(")[0]:
                    continue
                checked += 1
                names = set(re.findall(r'\(\s*"([a-z_:,.0-9]+)",', given))
                has_others = re.search(r"[\[,]\s*(?:&?\w+)(?:\[\.\.\])?\s*(?=[,\]])", given)        # fields that have a name of their own
                if not names <= fields_of(key) or names != fields_of(key) and not has_others:
                    wrong.append(f"{name}: {key} gets {sorted(names)} instead of {sorted(fields_of(key))}")
        self.assertGreater(checked, 200)
        self.assertEqual((missing, wrong), ([], []))

    def test_every_text_is_used(self) -> None:
        """By its name, by the beginning of a name that is completed later, or by its singular and plural."""
        assets = ROOT / "rust" / "assets"
        code = "\n".join([*self.sources.values(), *WINDOW.values(), *(path.read_text(encoding="utf-8") for path in sorted(assets.iterdir())
                                                    if path.suffix in (".html", ".js") or path.name in ("commands.json", "cli_commands.json"))])
        names, beginnings = set(re.findall(r"[a-z][a-z0-9_]*", code)), tuple(set(re.findall(r'["`]([a-z][a-z0-9_]*_)(?:\{|\$\{|["`])', code)))
        completed = {f"{kind}_{part}" for kind in ("cli_list", "cli_list_pending") for part in ("title", "empty")}
        unused = [key for key in TEXTS["en"] if not {key, re.sub(r"_(one|other)$", "", key)} & (names | completed) and not key.startswith(beginnings)]
        self.assertEqual(unused, [])

    def test_no_session_of_another_program_is_ever_read(self) -> None:
        """Chorastra works through the official clients: it does not know where they keep who the user is.
        The skills are not theirs: people write them to share them among their programs."""
        private = re.compile(r"\.credentials\.json|oauth_creds|\.codex[/\\]+auth|\.claude[/\\](?!skills\")|accessToken|refreshToken|open(?:claw)|consumeReset|rateLimitResetCredit", re.I)
        self.assertEqual([f"{name}: {found[0]}" for name, code in self.sources.items() for found in private.finditer(code)], [])

    def test_no_address_of_another_computer_is_ever_called(self) -> None:
        """The only addresses that are not of this computer are the ones the user can open."""
        shown = {found[0] for code in self.sources.values() for found in re.finditer(r"https?://[^\s\"'`<>{})]+", code)}
        outside = {url for url in shown if not re.match(r"https?://(?:127\.0\.0\.1|localhost|\[::1\])", url)}
        callers = [name for name, code in self.sources.items() if "TcpStream::connect" in code]
        self.assertEqual(callers, ["send/local.rs"], "the only place that opens a connection, which checks that it is of this computer")
        self.assertEqual({url for url in outside if not url.startswith("https://")} - {"http://www.w3.org/2000/svg"}, set())


if __name__ == "__main__":
    unittest.main()
