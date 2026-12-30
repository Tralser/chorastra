"""Help, `--version` and the errors of a command line, from `rust/assets/cli_commands.json`."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import random
import subprocess
import tempfile
import tomllib
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from tests.example_data import ROOT, RUST, Store, catalog

WIDTHS = (50, 80, 100, 200)


def _clean_env(home: Path, extra: dict[str, str] | None = None) -> dict[str, str]:
    drop = {"NO_COLOR", "FORCE_COLOR", "COLUMNS", "COLORTERM", "WT_SESSION", "TERM", "TERM_PROGRAM", "PYTHONIOENCODING"}
    env = {k: v for k, v in os.environ.items() if k not in drop}
    env["CHORASTRA_HOME"] = str(home)
    env["PYTHONPATH"] = str(ROOT)
    env["CHORASTRA_PYTHON"] = "no-such-python"
    if extra:
        env.update(extra)
    return env


def _sample_valid_value(action: dict, rng: random.Random) -> str:
    if action.get("choices"):
        return rng.choice(action["choices"])
    if action.get("choice_map"):
        return rng.choice(action["choice_map"]["allowed"])
    vtype = action.get("value_type")
    if vtype == "int":
        return rng.choice(["1", "42", "-5", "+7", "1_000", "99999999999999999999"])
    if vtype == "float":
        return rng.choice(["1.5", "0", "-2.5", "7", "1e3", ".5", "1_0.5"])
    return rng.choice(["demo", "alpha", "sample-value"])


def _minimal_valid_tokens(parser: dict, rng: random.Random) -> list[str]:
    """Construct a minimal syntactically valid argument vector for `parser` from data."""
    tokens: list[str] = []
    if parser.get("missing_prompt_key"):
        tokens.append("sample prompt")
    for act in parser["actions"]:
        if act["kind"] == "subparsers":
            sub = rng.choice(act["subcommands"])
            tokens.append(sub["name"])
            tokens.extend(_minimal_valid_tokens(sub["parser"], rng))
        elif act.get("required"):
            if act.get("flags"):
                tokens.append(act["flags"][-1])
                if act["nargs"] != "0":
                    tokens.append(_sample_valid_value(act, rng))
            else:
                tokens.append(_sample_valid_value(act, rng))
    return tokens


def _all_command_paths(spec: dict) -> list[tuple[list[str], dict]]:
    """Return `(argv_prefix, parser_dict)` for every command and nested subcommand."""
    out: list[tuple[list[str], dict]] = []

    def walk(parser: dict, prefix: list[str]) -> None:
        for act in parser["actions"]:
            if act["kind"] == "subparsers":
                for sub in act["subcommands"]:
                    path = [*prefix, sub["name"]]
                    out.append((path, sub["parser"]))
                    walk(sub["parser"], path)

    walk(spec["root"], [])
    return out


class TestCliCommandsData(unittest.TestCase):
    """`chorastra/cli_commands.json` must match `cli_help.build_parser` exactly."""

    def test_every_help_key_exists_in_both_catalogs(self) -> None:
        spec = json.loads((ROOT / "rust" / "assets" / "cli_commands.json").read_text(encoding="utf-8"))
        catalogs = {lang: catalog(lang) for lang in ("en", "es")}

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


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestHelp(unittest.TestCase):
    """Help, --version, and the errors of a command line."""

    @classmethod
    def setUpClass(cls) -> None:
        cls._tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls._tmp.cleanup)
        cls.base = Path(cls._tmp.name)
        cls.homes: dict[str, Path] = {}
        for lang in ("en", "es"):
            home = cls.base / f"home_{lang}"
            home.mkdir()
            (home / "config.json").write_text(json.dumps({"language": lang}), encoding="utf-8")
            cls.homes[lang] = home
        cls.spec = json.loads((ROOT / "rust" / "assets" / "cli_commands.json").read_text(encoding="utf-8"))

    def _run_program(self, lang: str, argv: list[str], extra_env: dict[str, str] | None = None):
        env = _clean_env(self.homes[lang], extra_env)
        return subprocess.run([str(RUST), *argv], stdin=subprocess.DEVNULL, capture_output=True, env=env, cwd=ROOT, timeout=20)

    def _each(self, cases) -> list[tuple[int, bytes, bytes]]:
        def ask(case):
            done = self._run_program(*case)
            return done.returncode, done.stdout, done.stderr
        with ThreadPoolExecutor(8) as pool:
            return list(pool.map(ask, cases))

    def test_root_and_complete_help_all_widths_colors_unicode_and_languages(self) -> None:
        root_invocations = [
            [],
            ["--help"],
            ["-h"],
            ["--plain"],
            ["--plain", "--help"],
            ["--he"],
            ["--help", "all"],
            ["-h", "all"],
            ["all", "--help"],
            ["all", "-h"],
            ["--plain", "--help", "all"],
            ["--help", "--plain", "all"],
        ]
        # (label, env, color_mode, unicode_ok)
        styles = [
            ("plain-utf8", {"PYTHONIOENCODING": "utf-8"}, "none", True),
            ("color24-utf8", {"FORCE_COLOR": "1", "COLORTERM": "truecolor", "PYTHONIOENCODING": "utf-8"}, "24", True),
            ("color16-utf8", {"FORCE_COLOR": "1", "PYTHONIOENCODING": "utf-8"}, "16", True),
            ("plain-ascii", {"PYTHONIOENCODING": "ascii"}, "none", False),
            ("color24-ascii", {"FORCE_COLOR": "1", "COLORTERM": "truecolor", "PYTHONIOENCODING": "ascii"}, "24", False),
        ]

        cases = []
        for lang in ("en", "es"):
            for width in WIDTHS:
                for label, style_env, color_mode, uni in styles:
                    if not uni and lang == "es":
                        style_env = {**style_env, "PYTHONIOENCODING": "cp1252"}
                    for argv in root_invocations:
                        cases.append((lang, width, label, {**style_env, "COLUMNS": str(width)}, color_mode, uni, argv))

        support_expected.same_many(self, "all", self._each((lang, argv, env) for lang, _, _, env, _, _, argv in cases), cases)

    def test_help_of_every_command_and_subcommand(self) -> None:
        cmd_paths = [path for path, _ in _all_command_paths(self.spec)]
        # Include representative Spanish command aliases as well.
        cmd_paths.extend([["consola"], ["nuevo"], ["ajustes"], ["plantilla"], ["plantilla", "add"], ["agente"]])

        # Full matrix on every command: both languages, widths 50/80/100/200, color & plain, Unicode & ASCII.
        cases = []
        for idx, path in enumerate(cmd_paths):
            flag = "-h" if idx % 3 == 0 else "--help"
            for lang in ("en", "es"):
                for width in WIDTHS:
                    # Pair each width with a different color/unicode mode so every command gets all 4 widths
                    # and all 4 visual modes (and every combination is covered heavily across commands).
                    mode_idx = (idx + WIDTHS.index(width)) % 4
                    if mode_idx == 0:
                        env, cm, uni = {"COLUMNS": str(width), "PYTHONIOENCODING": "utf-8"}, "none", True
                    elif mode_idx == 1:
                        env, cm, uni = {"COLUMNS": str(width), "FORCE_COLOR": "1", "COLORTERM": "truecolor", "PYTHONIOENCODING": "utf-8"}, "24", True
                    elif mode_idx == 2:
                        env, cm, uni = {"COLUMNS": str(width), "FORCE_COLOR": "1", "PYTHONIOENCODING": "utf-8"}, "16", True
                    else:
                        enc = "ascii" if lang == "en" else "cp1252"
                        env, cm, uni = {"COLUMNS": str(width), "PYTHONIOENCODING": enc}, "none", False
                    cases.append((lang, width, env, cm, uni, [*path, flag]))

        support_expected.same_many(self, "all", self._each((lang, argv, env) for lang, _, env, _, _, argv in cases), cases)

    def test_bytes_of_help_and_version(self) -> None:
        # The bytes that a terminal gets.
        spot_cases = [
            ("en", [], {"COLUMNS": "80"}),
            ("es", [], {"COLUMNS": "50"}),
            ("en", ["--help"], {"COLUMNS": "100", "FORCE_COLOR": "1", "COLORTERM": "truecolor"}),
            ("es", ["--help", "all"], {"COLUMNS": "200", "FORCE_COLOR": "1"}),
            ("en", ["--help", "all"], {"COLUMNS": "80", "PYTHONIOENCODING": "ascii"}),
            ("en", ["ask", "--help"], {"COLUMNS": "50", "PYTHONIOENCODING": "ascii"}),
            ("es", ["ask", "--help"], {"COLUMNS": "80", "FORCE_COLOR": "1", "COLORTERM": "truecolor"}),
            ("en", ["delegate", "--help"], {"COLUMNS": "50"}),
            ("es", ["template", "add", "--help"], {"COLUMNS": "80"}),
            ("en", ["chat", "--help"], {"COLUMNS": "80", "FORCE_COLOR": "1"}),
            ("en", ["--version"], {}),
            ("es", ["--version"], {}),
            ("en", ["--ver"], {}),
            ("en", ["--plain", "--version"], {}),
            ("en", ["--version", "--help"], {}),
            ("en", ["--help", "--version"], {}),
        ]

        def check(case):
            lang, argv, env = case
            done = self._run_program(lang, argv, env)
            return done.returncode, done.stdout, done.stderr

        with ThreadPoolExecutor(8) as pool:
            for (lang, argv, env), said in zip(spot_cases, pool.map(check, spot_cases)):
                with self.subTest(lang=lang, argv=argv):
                    support_expected.same(self, f"{lang} {argv} {env}", said)

    def test_version_does_not_create_state_directory(self) -> None:
        fresh_home = self.base / "never_created_home"
        env = _clean_env(fresh_home)
        res = subprocess.run([str(RUST), "--version"], stdin=subprocess.DEVNULL, capture_output=True, env=env, cwd=ROOT, timeout=20)
        self.assertEqual(res.returncode, 0, res.stderr)
        with (ROOT / "rust" / "Cargo.toml").open("rb") as stream:
            ver = tomllib.load(stream)["package"]["version"]
        self.assertEqual(res.stdout.decode("utf-8").strip(), f"chorastra {ver}")
        self.assertFalse(fresh_home.exists())

    def test_generated_parse_errors(self) -> None:
        """Generate >= 500 fixed-seed error cases from cli_commands.json."""
        rng = random.Random(20261228)
        cmd_paths = _all_command_paths(self.spec)
        cases: list[tuple[str, int, str, bool, list[str]]] = []

        def add(argv: list[str]) -> None:
            lang = rng.choice(["en", "es"])
            width = rng.choice(WIDTHS)
            cm = rng.choice(["none", "none", "24", "16"])
            uni = rng.choice([True, True, False])
            cases.append((lang, width, cm, uni, argv))

        # 1. Systematic errors derived from every command in cli_commands.json.
        for path, parser in cmd_paths:
            base = _minimal_valid_tokens(parser, rng)
            # (a) Unknown option
            add([*path, *base, f"--unknown-opt-{rng.randint(10, 99)}"])
            add([*path, "-z", *base])
            # (b) Extra positional argument (skip commands ending in nargs='+' like plan)
            has_plus = any(a["nargs"] == "+" and not a.get("flags") for a in parser["actions"])
            has_sub = any(a["kind"] == "subparsers" for a in parser["actions"])
            if not has_plus and not has_sub:
                add([*path, *base, "extra1", "extra2", "extra3"])
            # (c) Missing required argument/option/subcommand/prompt
            req_acts = [a for a in parser["actions"] if a.get("required") or a["kind"] == "subparsers"]
            if req_acts or parser.get("missing_prompt_key"):
                add(list(path))
            for act in parser["actions"]:
                if act.get("required") and act.get("flags"):
                    # Drop this required flag from a minimal valid call.
                    flag = act["flags"][-1]
                    pruned = []
                    skip_next = False
                    for tok in base:
                        if skip_next:
                            skip_next = False
                            continue
                        if tok == flag:
                            skip_next = act["nargs"] != "0"
                            continue
                        pruned.append(tok)
                    add([*path, *pruned])
            # (d) Option missing its value, invalid choice/choice_map/int/float, or flag with explicit '=val'
            for act in parser["actions"]:
                if act["kind"] in ("help", "version", "subparsers"):
                    continue
                flags = act.get("flags", [])
                if flags:
                    flag = rng.choice(flags)
                    if act["nargs"] == "1":
                        add([*path, *base, flag])
                    if act["nargs"] == "0":
                        add([*path, *base, f"{flag}=yes"])
                    if act.get("value_type") == "int":
                        add([*path, *base, flag, rng.choice(["notanint", "1.5", "", "1__0", "abc"])])
                    elif act.get("value_type") == "float":
                        add([*path, *base, flag, rng.choice(["notafloat", "", ".", "1e", "1_.5"])])
                    elif act.get("value_type") == "choice_map":
                        add([*path, *base, flag, rng.choice(["badval", "eco", "hist"])])
                    elif act.get("choices"):
                        c0 = act["choices"][0]
                        typo = c0[:-1] if len(c0) > 2 else c0 + "x"
                        add([*path, *base, flag, rng.choice([typo, "zzz_invalid"])])
                else:
                    if act.get("choices"):
                        c0 = act["choices"][0]
                        typo = c0[:-1] if len(c0) > 2 else c0 + "x"
                        add([*path, rng.choice([typo, "zzz_invalid"])])
                    elif act.get("value_type") == "choice_map":
                        # Put valid first positional if this is the 2nd positional (e.g., verdict task badval).
                        pos_before = [a for a in parser["actions"] if not a.get("flags") and a["dest"] != act["dest"]]
                        idx_of = [a["dest"] for a in parser["actions"] if not a.get("flags")].index(act["dest"])
                        prefix_vals = ["T-1"] * idx_of
                        add([*path, *prefix_vals, rng.choice(["badval", "accpted"])])
                        _ = pos_before

        # 2. Hand-crafted tricky cases: root typos, abbreviations, ambiguities, mutex, quotes, precedence, ES aliases.
        tricky = [
            ["asx"],
            ["zzzunknown"],
            ["lis"],
            ["bakup"],
            ["stausline"],
            ["--bad"],
            ["-x"],
            ["--p"],
            ["--unknown-root", "ask", "hi"],
            ["ask"],
            ["ask", "--p", "fake", "hi"],
            ["ask", "--p=fake", "hi"],
            ["ask", "--he"],
            ["ask", "--h"],
            ["ask", "--prov"],
            ["ask", "--provid"],
            ["ask", "--provider", "--help"],
            ["ask", "--provider", "--", "hi"],
            ["ask", "--provider", "-x", "hi"],
            ["ask", "--provider="],
            ["ask", "--budget="],
            ["ask", "--json=yes", "hi"],
            ["ask", "--memory"],
            ["ask", "--memory", "--bad", "hi"],
            ["ask", "--unknown-flag", "--budget", "bad", "hi"],
            ["ask", "--prefer", "locl", "hi"],
            ["ask", "--prefer", "a'b", "hi"],
            ["ask", "--prefer", 'a"b', "hi"],
            ["ask", "--prefer", "a'b\"c", "hi"],
            ["ask", "--prefer", "año", "hi"],
            ["ask", "--plain", "--bad"],
            ["ask", "--bad", "--plain"],
            ["ask", "-hf"],
            ["ask", "hi", "--", "extra"],
            ["ask", "--provider", "a", "--", "b", "c"],
            ["agent", "dir", "task", "--mo", "read"],
            ["agent", "dir", "task", "--mod", "read"],
            ["chat", "p", "s", "--pin", "--unpin"],
            ["chat", "p", "s", "--unpin", "--pin"],
            ["chat", "p", "s", "--fijar", "--unpin"],
            ["chat", "p", "s", "--pin", "--desfijar"],
            ["chat", "p", "s", "--pin", "--fijar"],
            ["template"],
            ["template", "ad"],
            ["template", "bogus"],
            ["template", "add", "onlyname"],
            ["template", "--project", "p", "add", "n", "b"],
            ["plantilla"],
            ["plantilla", "bogus"],
            ["plantilla", "add", "onlyname"],
            ["nuevo"],
            ["ajustes", "--bogus"],
            ["consola", "--mode", "badmode"],
            ["dismiss"],
            ["dismiss", "T1"],
            ["dismiss", "--reason", "why"],
            ["dismiss", "--reason"],
            ["delegate"],
            ["delegate", "--repo", ".", "--bad"],
            ["plan"],
            ["verdict", "T1", "accpted"],
            ["--", "--plain"],
        ]
        for argv in tricky:
            for lang in ("en", "es"):
                cases.append((lang, 80, "none", True, argv))

        self.assertGreaterEqual(len(cases), 500, f"Expected >= 500 error cases, got {len(cases)}")

        def styled(lang, width, cm, uni):
            return {"COLUMNS": str(width), "PYTHONIOENCODING": "utf-8" if uni else ("ascii" if lang == "en" else "cp1252"),
                    **({"FORCE_COLOR": "1"} if cm != "none" else {}), **({"COLORTERM": "truecolor"} if cm == "24" else {})}
        got = self._each((lang, argv, styled(lang, width, cm, uni)) for lang, width, cm, uni, argv in cases)
        self.assertEqual({code for code, _, _ in got}, {2})
        support_expected.same_many(self, "all", got, cases)

    def test_valid_cli_lines_never_rejected_by_help(self) -> None:
        """Generate >= 200 valid command lines, which are never rejected with a parse error."""
        rng = random.Random(20261229)
        cmd_paths = _all_command_paths(self.spec)
        valid_lines: list[list[str]] = []

        # 1. Valid calls derived from every command and its options in cli_commands.json.
        for path, parser in cmd_paths:
            base = _minimal_valid_tokens(parser, rng)
            valid_lines.append([*path, *base])
            valid_lines.append(["--plain", *path, *base])
            if base:
                valid_lines.append([*path, "--plain", *base])
            opt_acts = [a for a in parser["actions"] if a.get("flags") and a["kind"] not in ("help", "version")]
            for act in opt_acts[:3]:
                flag = rng.choice(act["flags"])
                if act["nargs"] == "0":
                    valid_lines.append([*path, flag, *base])
                elif act["nargs"] == "?":
                    valid_lines.append([*path, flag, *base])
                    valid_lines.append([*path, f"{flag}=sample", *base])
                else:
                    val = _sample_valid_value(act, rng)
                    valid_lines.append([*path, flag, val, *base])
                    if flag.startswith("--"):
                        valid_lines.append([*path, f"{flag}={val}", *base])

        # 2. Explicitly cover unported commands, abbreviations, negative numbers, and `--` separator.
        extras = [
            ["ask", "--tool", "web", "hello"],
            ["ask", "--prov", "fake", "hello"],
            ["ask", "--prov=fake", "hello"],
            ["ask", "--hist", "deep", "hello"],
            ["ask", "-pfake", "hello"],
            ["ask", "-foo", "hello"],
            ["ask", "-1"],
            ["ask", "--timeout", "-1.5", "hello"],
            ["ask", "--timeout", "1e999", "hello"],
            ["ask", "--timeout", "inf", "hello"],
            ["ask", "--timeout", "nan", "hello"],
            ["ask", "--budget", "1_000", "hello"],
            ["ask", "--budget", "+50", "hello"],
            ["ask", "--memory", "--json", "hello"],
            ["ask", "--memory=proj", "hello"],
            ["ask", "--", "--help"],
            ["ask", "--", "--plain"],
            ["ask", "--", "--unknown"],
            ["ask", "--", "-x"],
            ["ask", "--plain", "--", "--plain"],
            ["list", "-n", "-5"],
            ["list", "-n5"],
            ["chat", "p", "s", "--pin", "--pin"],
            ["agent", "dir", "task", "--mode", "read"],
            ["agent", "dir", "task", "--modo", "lectura"],
            ["brief", "demo", "ver"],
            ["verdict", "T1", "aceptada", "--por", "humano"],
            ["consola", "--mode", "chat"],
            ["nuevo", "."],
            ["plantilla", "list"],
        ]
        valid_lines.extend(extras)
        self.assertGreaterEqual(len(valid_lines), 200, f"Expected >= 200 valid lines, got {len(valid_lines)}")

        # An option that does not exist goes after each valid line, so nothing runs: it is all that may be wrong with it.
        lines = []
        for argv in valid_lines:
            at = argv.index("--") if "--" in argv else len(argv)
            lines.append([*argv[:at], "--not-an-option", *argv[at:]])
        got = self._each(("en", line, {"COLUMNS": "80", "NO_COLOR": "1"}) for line in lines)
        for line, (code, _, wrong) in zip(lines, got):
            self.assertEqual((code, "--not-an-option" in wrong.decode("utf-8", "replace")), (2, True), (line, wrong))
        support_expected.same_many(self, "refused", got, lines)

    def test_exotic_inputs_are_refused_the_same(self) -> None:
        exotic = [
            ["ask", "--prefer", "a\x07b", "hi"],
            ["ask", "--budget", "\u0660", "hi"],
        ]
        for argv in exotic:
            rs = self._run_program("en", argv)
            support_expected.same(self, f"en {argv} None", (rs.returncode, rs.stdout, rs.stderr))


@unittest.skipUnless(RUST.is_file(), "Release chorastra binary not built")
class TestRetiredCommands(unittest.TestCase):
    """Retired commands (eval, local, tools, gh) and their old names are gone from CLI, help and palette."""

    RETIRED_ARGV = (
        ["eval"],
        ["eval", "recall"],
        ["eval", "recuerda"],
        ["eval-recall"],
        ["eval-recuerda"],
        ["local"],
        ["local", "qwen-iq4"],
        ["tools"],
        ["tools", "--audit"],
        ["herramientas"],
        ["herramientas", "--auditar", "--json"],
        ["gh"],
        ["gh", "pr", "list"],
        ["gh", "--help"],
        ["gh", "--plain"],
        ["--plain", "gh", "pr", "list"],
    )

    def test_retired_commands_are_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            for lang in ("en", "es"):
                home = base / lang
                home.mkdir()
                (home / "config.json").write_text(json.dumps({"language": lang}), encoding="utf-8")
                env = _clean_env(home, {"COLUMNS": "80"})
                for argv in self.RETIRED_ARGV:
                    with self.subTest(lang=lang, argv=argv):
                        rs = subprocess.run([str(RUST), *argv], stdin=subprocess.DEVNULL, capture_output=True, env=env, timeout=20)
                        support_expected.same(self, None, (rs.returncode, rs.stdout, rs.stderr))
                        # Only `gh --help` prints root help because `--help` is parsed globally once `gh` is not a subcommand.
                        if "--help" not in argv:
                            self.assertEqual(rs.returncode, 2)

    def test_retired_commands_absent_from_help_and_palette(self) -> None:
        retired_ids = {"eval", "eval-recall", "eval-recuerda", "local", "tools", "herramientas", "gh"}
        palette = json.loads((ROOT / "rust" / "assets" / "commands.json").read_text(encoding="utf-8"))
        self.assertEqual({name for name in retired_ids if f'"id": "{name}"' in json.dumps(palette)}, set())

        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            for lang in ("en", "es"):
                home = base / lang
                home.mkdir()
                (home / "config.json").write_text(json.dumps({"language": lang}), encoding="utf-8")
                env = _clean_env(home, {"COLUMNS": "100"})
                for argv in (["--help"], ["--help", "all"]):
                    rs = subprocess.run([str(RUST), *argv], stdin=subprocess.DEVNULL, capture_output=True, env=env, timeout=20)
                    support_expected.same(self, None, (rs.returncode, rs.stdout, rs.stderr))
                    text = rs.stdout.decode("utf-8")
                    for name in ("eval", "local", "tools", "herramientas", "gh"):
                        self.assertNotIn(f"\n  {name} ", text, (lang, argv, name))

    def test_historical_tasks_mentioning_retired_commands_still_open(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            (home / "config.json").write_text(json.dumps({"language": "en"}), encoding="utf-8")
            store = Store(home / "chorastra.db")
            task_ids = []
            for kind, objective, meta in (
                ("ask", "Check tools and gh output", {"project": "demo", "herramientas": ["web"]}),
                ("eval", "chorastra eval recall", {"project": "demo"}),
                ("tools", "chorastra tools --audit", {"project": "demo"}),
                ("gh", "chorastra gh pr list", {"project": "demo"}),
                ("local", "chorastra local qwen-iq4", {"project": "demo"}),
            ):
                tid, [aid] = store.create_task(kind, objective, [{"provider": "fake", "simulated": True}], meta=meta)
                store.claim(aid)
                store.attempt_finish(aid, "succeeded", output=f"Saved result for {kind}")
                task_ids.append(tid)

            before_db = (home / "chorastra.db").read_bytes()
            for lang in ("en", "es"):
                (home / "config.json").write_text(json.dumps({"language": lang}), encoding="utf-8")
                env = _clean_env(home, {"COLUMNS": "100"})
                for tid in task_ids:
                    with self.subTest(lang=lang, task=tid):
                        rs = subprocess.run([str(RUST), "show", tid], stdin=subprocess.DEVNULL, capture_output=True, env=env, timeout=20)
                        support_expected.same(self, None, (rs.returncode, rs.stdout, rs.stderr))
                        self.assertEqual(rs.returncode, 0)
            self.assertEqual((home / "chorastra.db").read_bytes(), before_db)


if __name__ == "__main__":
    unittest.main()
