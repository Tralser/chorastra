"""Verify `chorastra/cli_commands.json` stays in sync with `build_parser` and Rust help/errors match Python."""
from __future__ import annotations

import contextlib
import io
import json
import os
import random
import subprocess
import sys
import tempfile
import tomllib
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))
if str(ROOT / "scripts") not in sys.path:
    sys.path.insert(0, str(ROOT / "scripts"))

import export_cli_commands
from chorastra import cli_help, messages, term

BUILT = ROOT / "rust" / "target" / "release" / ("chorastra.exe" if os.name == "nt" else "chorastra")
RUST = Path(os.environ.get("CHORASTRA_RUST") or BUILT)
PYTHON = [sys.executable, "-B", "-m", "chorastra"]
WIDTHS = (50, 80, 100, 200)


def _clean_env(home: Path, extra: dict[str, str] | None = None, *, no_engine: bool = False) -> dict[str, str]:
    drop = {"NO_COLOR", "FORCE_COLOR", "COLUMNS", "COLORTERM", "WT_SESSION", "TERM", "TERM_PROGRAM", "PYTHONIOENCODING", "CHORASTRA_ENGINE"}
    env = {k: v for k, v in os.environ.items() if k not in drop}
    env["CHORASTRA_HOME"] = str(home)
    env["PYTHONPATH"] = str(ROOT)
    env["CHORASTRA_PYTHON"] = "no-such-python" if no_engine else sys.executable
    if extra:
        env.update(extra)
    return env


def _to_platform_newlines(text: str) -> bytes:
    if os.name == "nt":
        text = text.replace("\n", "\r\n")
    return text.encode("utf-8")


def _python_parse_in_process(argv: list[str], lang: str, theme: term.Theme) -> tuple[int, str, str]:
    """Run Python's exact cli_help parser + renderer in-process with a controlled Theme."""
    raw_args = list(argv)
    want_plain = False
    if "--plain" in raw_args:
        sep_idx = raw_args.index("--") if "--" in raw_args else len(raw_args)
        if "--plain" in raw_args[:sep_idx]:
            want_plain = True
            raw_args = ["--plain"] + [t for i, t in enumerate(raw_args) if not (i < sep_idx and t == "--plain")]

    use_theme = term.Theme(color_mode="none" if want_plain else theme.color_mode, unicode_ok=theme.unicode_ok, width=theme.width, plain=want_plain)
    cli_help.install_argparse_translator(lang)
    labels = messages.catalog(lang)
    parser = cli_help.build_parser(labels)
    out, err = io.StringIO(), io.StringIO()
    try:
        with mock.patch.object(term, "current", return_value=use_theme), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            non_plain = [t for t in raw_args if t != "--plain"]
            if not non_plain:
                out.write(parser.format_help(show_all=False))
                return 0, out.getvalue(), err.getvalue()
            if non_plain in (["--help", "all"], ["-h", "all"], ["all", "--help"], ["all", "-h"]):
                out.write(parser.format_help(show_all=True))
                return 0, out.getvalue(), err.getvalue()
            try:
                parser.parse_args(raw_args)
                return 0, out.getvalue(), err.getvalue()
            except SystemExit as exc:
                code = exc.code if isinstance(exc.code, int) else 1
                return code, out.getvalue(), err.getvalue()
    finally:
        cli_help.install_argparse_translator("en")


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


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestRustHelp(unittest.TestCase):
    """Rust must answer help, --version, and parse errors identically to Python without starting Python."""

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
        cls.spec = json.loads((ROOT / "chorastra" / "cli_commands.json").read_text(encoding="utf-8"))

        # Stub engine that echoes received argv whenever Rust hands a valid command over to Python.
        cls.stub_engine = cls.base / "stub_engine"
        pkg = cls.stub_engine / "chorastra"
        pkg.mkdir(parents=True)
        (pkg / "__init__.py").write_text("", encoding="utf-8")
        (pkg / "__main__.py").write_text(
            "import json, sys\nprint(json.dumps({'handed_over': sys.argv[1:]}))\n",
            encoding="utf-8",
        )

    def _run_rust(self, lang: str, argv: list[str], extra_env: dict[str, str] | None = None, *, no_engine: bool = True):
        env = _clean_env(self.homes[lang], extra_env, no_engine=no_engine)
        return subprocess.run([str(RUST), *argv], stdin=subprocess.DEVNULL, capture_output=True, env=env, cwd=ROOT, timeout=20)

    def _run_python(self, lang: str, argv: list[str], extra_env: dict[str, str] | None = None):
        env = _clean_env(self.homes[lang], extra_env, no_engine=False)
        return subprocess.run([*PYTHON, *argv], stdin=subprocess.DEVNULL, capture_output=True, env=env, cwd=ROOT, timeout=20)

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

        # Compute all Python reference outputs sequentially (argparse._ and stdout redirection are process-global).
        prepared = []
        for lang, width, label, env, color_mode, uni, argv in cases:
            th = term.Theme(color_mode=color_mode, unicode_ok=uni, width=width)
            exp_rc, exp_out, exp_err = _python_parse_in_process(argv, lang, th)
            prepared.append((lang, width, label, env, argv, exp_rc, exp_out, exp_err))

        def check(item):
            lang, width, label, env, argv, exp_rc, exp_out, exp_err = item
            res = self._run_rust(lang, argv, env, no_engine=True)
            ok = (res.returncode == exp_rc and res.stdout == _to_platform_newlines(exp_out) and res.stderr == _to_platform_newlines(exp_err))
            if not ok:
                return f"{lang} w={width} {label} {argv!r}\nRC: {res.returncode} vs {exp_rc}\nEXP: {exp_out[:400]!r}\nGOT: {res.stdout.decode('utf-8', 'replace')[:400]!r}\nERR: {res.stderr!r}"
            return True

        with ThreadPoolExecutor(8) as pool:
            for res in pool.map(check, prepared):
                self.assertIs(res, True, res)

    def test_every_command_and_subcommand_help_matches_python_without_engine(self) -> None:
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

        prepared = []
        for lang, width, env, cm, uni, argv in cases:
            th = term.Theme(color_mode=cm, unicode_ok=uni, width=width)
            exp_rc, exp_out, exp_err = _python_parse_in_process(argv, lang, th)
            prepared.append((lang, width, env, argv, exp_rc, exp_out, exp_err))

        def check(item):
            lang, width, env, argv, exp_rc, exp_out, exp_err = item
            res = self._run_rust(lang, argv, env, no_engine=True)
            if res.returncode != exp_rc or res.stdout != _to_platform_newlines(exp_out) or res.stderr != _to_platform_newlines(exp_err):
                return f"{lang} w={width} {argv!r}\nRC {res.returncode} vs {exp_rc}\nEXP: {exp_out[:400]!r}\nGOT: {res.stdout.decode('utf-8', 'replace')[:400]!r}\nERR: {res.stderr!r}"
            return True

        with ThreadPoolExecutor(8) as pool:
            for res in pool.map(check, prepared):
                self.assertIs(res, True, res)

    def test_live_python_subprocess_parity_on_help_and_version(self) -> None:
        # Compare actual Python subprocess stdout/stderr/rc directly against Rust subprocess with NO engine.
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
            py = self._run_python(lang, argv, env)
            rs = self._run_rust(lang, argv, env, no_engine=True)
            if (py.returncode, py.stdout, py.stderr) != (rs.returncode, rs.stdout, rs.stderr):
                return f"{lang} {argv!r} {env!r}\nPY: rc={py.returncode} out={py.stdout[:300]!r} err={py.stderr[:300]!r}\nRS: rc={rs.returncode} out={rs.stdout[:300]!r} err={rs.stderr[:300]!r}"
            return True

        with ThreadPoolExecutor(8) as pool:
            for res in pool.map(check, spot_cases):
                self.assertIs(res, True, res)

    def test_version_does_not_create_state_directory(self) -> None:
        fresh_home = self.base / "never_created_home"
        env = _clean_env(fresh_home, no_engine=True)
        res = subprocess.run([str(RUST), "--version"], stdin=subprocess.DEVNULL, capture_output=True, env=env, cwd=ROOT, timeout=20)
        self.assertEqual(res.returncode, 0, res.stderr)
        with (ROOT / "pyproject.toml").open("rb") as stream:
            ver = tomllib.load(stream)["project"]["version"]
        self.assertEqual(res.stdout.decode("utf-8").strip(), f"chorastra {ver}")
        self.assertFalse(fresh_home.exists())

    def test_generated_parse_errors_match_python_without_engine(self) -> None:
        """Generate >= 500 fixed-seed error cases from cli_commands.json and compare with Python."""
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

        prepared = []
        for lang, width, cm, uni, argv in cases:
            th = term.Theme(color_mode=cm, unicode_ok=uni, width=width)
            exp_rc, exp_out, exp_err = _python_parse_in_process(argv, lang, th)
            self.assertEqual(exp_rc, 2, f"Test generator bug: {argv!r} returned {exp_rc} in Python, expected 2")
            env = {"COLUMNS": str(width), "PYTHONIOENCODING": "utf-8" if uni else ("ascii" if lang == "en" else "cp1252")}
            if cm == "24":
                env |= {"FORCE_COLOR": "1", "COLORTERM": "truecolor"}
            elif cm == "16":
                env |= {"FORCE_COLOR": "1"}
            prepared.append((lang, width, cm, uni, argv, env, exp_rc, exp_out, exp_err))

        def check(item):
            lang, width, cm, uni, argv, env, exp_rc, exp_out, exp_err = item
            res = self._run_rust(lang, argv, env, no_engine=True)
            if (res.returncode, res.stdout, res.stderr) != (exp_rc, _to_platform_newlines(exp_out), _to_platform_newlines(exp_err)):
                return (
                    f"{lang} w={width} cm={cm} uni={uni} {argv!r}\n"
                    f"RC: {res.returncode} vs {exp_rc}\n"
                    f"EXP ERR: {exp_err!r}\nGOT ERR: {res.stderr.decode('utf-8', 'replace')!r}\nGOT OUT: {res.stdout!r}"
                )
            return True

        with ThreadPoolExecutor(8) as pool:
            for res in pool.map(check, prepared):
                self.assertIs(res, True, res)

    def test_valid_cli_lines_never_rejected_by_help(self) -> None:
        """Generate >= 200 valid CLI lines; Rust must never reject them with a parse error."""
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

        # First confirm every line is accepted by Python's parser.
        th = term.Theme(color_mode="none", unicode_ok=True, width=80)
        for argv in valid_lines:
            rc, _, err = _python_parse_in_process(argv, "en", th)
            self.assertEqual(rc, 0, f"Line expected valid failed in Python: {argv!r} -> {err!r}")

        # Build >= 220 valid lines that all run safely through the real Rust binary (with stub_engine as Python).
        # Commands that start interactive/server/model work are routed to stub_engine via valid `--` or delegated flags
        # so Rust's help/error validator inspects EVERY single one of them and must hand over silently with exact argv.
        interactive_or_heavy = {
            "ui", "app", "console", "consola", "setup", "asistente", "ask", "agent", "duel",
            "delegate", "plan", "reassign", "follow", "init", "nuevo", "backup", "local-models",
            "handoff", "map", "check", "models", "quota", "reconcile", "commit-task", "apply",
            "undo", "discard", "approve-plan", "changes",
        }
        runnable: list[list[str]] = []
        for argv in valid_lines:
            head = next((t for t in argv if not t.startswith("-")), "")
            if head in interactive_or_heavy and argv not in extras:
                # Insert `--` right before the trailing positional args (or at the end if no trailing positionals)
                # so commands::run returns None and help::check_error MUST validate it and delegate to stub_engine.
                if "--" in argv:
                    runnable.append(argv)
                else:
                    # Only append `--` when it remains valid in Python's parser too.
                    cand = [*argv, "--"]
                    rc, _, _ = _python_parse_in_process(cand, "en", th)
                    if rc == 0:
                        runnable.append(cand)
            else:
                runnable.append(argv)

        self.assertGreaterEqual(len(runnable), 200, f"Expected >= 200 runnable valid lines, got {len(runnable)}")

        def check_valid(argv: list[str]):
            env = _clean_env(self.homes["en"], {"CHORASTRA_ENGINE": str(self.stub_engine)}, no_engine=False)
            env.pop("PYTHONPATH", None)
            res = subprocess.run([str(RUST), *argv], stdin=subprocess.DEVNULL, capture_output=True, env=env, cwd=self.base, timeout=20)
            if res.returncode == 0 and res.stderr == b"":
                if b"handed_over" in res.stdout:
                    data = json.loads(res.stdout.decode("utf-8"))
                    if data["handed_over"] != argv:
                        return f"Handed-over argv mutated for {argv!r}: got {data['handed_over']!r}"
                return True
            err_text = res.stderr.decode("utf-8", "replace")
            if "usage:" in err_text or "uso:" in err_text or "unrecognized arguments" in err_text or "argumentos no reconocidos" in err_text:
                return f"Rust rejected valid line {argv!r} as parse error:\n{err_text}"
            return True

        with ThreadPoolExecutor(8) as pool:
            for res in pool.map(check_valid, runnable):
                self.assertIs(res, True, res)

    def test_deferred_exotic_inputs_fall_back_to_python_cleanly(self) -> None:
        # Control characters and non-ASCII digits intentionally defer to Python rather than guessing repr/int.
        exotic = [
            ["ask", "--prefer", "a\x07b", "hi"],
            ["ask", "--budget", "\u0660", "hi"],
        ]
        for argv in exotic:
            py = self._run_python("en", argv)
            rs = self._run_rust("en", argv, no_engine=False)
            self.assertEqual((rs.returncode, rs.stdout, rs.stderr), (py.returncode, py.stdout, py.stderr), argv)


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

    def test_retired_commands_rejected_identically_without_python(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            for lang in ("en", "es"):
                home = base / lang
                home.mkdir()
                (home / "config.json").write_text(json.dumps({"language": lang}), encoding="utf-8")
                env_py = _clean_env(home, {"COLUMNS": "80"}, no_engine=False)
                env_rs = _clean_env(home, {"COLUMNS": "80"}, no_engine=True)
                for argv in self.RETIRED_ARGV:
                    with self.subTest(lang=lang, argv=argv):
                        py = subprocess.run([*PYTHON, *argv], stdin=subprocess.DEVNULL, capture_output=True, env=env_py, timeout=20)
                        rs = subprocess.run([str(RUST), *argv], stdin=subprocess.DEVNULL, capture_output=True, env=env_rs, timeout=20)
                        self.assertEqual((rs.returncode, rs.stdout, rs.stderr), (py.returncode, py.stdout, py.stderr))
                        # Only `gh --help` prints root help because `--help` is parsed globally once `gh` is not a subcommand.
                        if "--help" not in argv:
                            self.assertEqual(rs.returncode, 2)

    def test_retired_commands_absent_from_help_and_palette(self) -> None:
        from chorastra import ui_cmds

        retired_ids = {"eval", "eval-recall", "eval-recuerda", "local", "tools", "herramientas", "gh"}
        self.assertEqual(retired_ids & {c["id"] for c in ui_cmds.CATALOG}, set())
        self.assertEqual(retired_ids & set(ui_cmds.EXCLUDED), set())
        self.assertEqual(retired_ids & set(ui_cmds.BY_ID), set())

        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            for lang in ("en", "es"):
                home = base / lang
                home.mkdir()
                (home / "config.json").write_text(json.dumps({"language": lang}), encoding="utf-8")
                env_py = _clean_env(home, {"COLUMNS": "100"}, no_engine=False)
                env_rs = _clean_env(home, {"COLUMNS": "100"}, no_engine=True)
                for argv in (["--help"], ["--help", "all"]):
                    py = subprocess.run([*PYTHON, *argv], stdin=subprocess.DEVNULL, capture_output=True, env=env_py, timeout=20)
                    rs = subprocess.run([str(RUST), *argv], stdin=subprocess.DEVNULL, capture_output=True, env=env_rs, timeout=20)
                    self.assertEqual((rs.returncode, rs.stdout, rs.stderr), (py.returncode, py.stdout, py.stderr))
                    text = rs.stdout.decode("utf-8")
                    for name in ("eval", "local", "tools", "herramientas", "gh"):
                        self.assertNotIn(f"\n  {name} ", text, (lang, argv, name))

    def test_historical_tasks_mentioning_retired_commands_still_open(self) -> None:
        from chorastra.store import Store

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
                env_py = _clean_env(home, {"COLUMNS": "100"}, no_engine=False)
                env_rs = _clean_env(home, {"COLUMNS": "100"}, no_engine=True)
                for tid in task_ids:
                    with self.subTest(lang=lang, task=tid):
                        py = subprocess.run([*PYTHON, "show", tid], stdin=subprocess.DEVNULL, capture_output=True, env=env_py, timeout=20)
                        rs = subprocess.run([str(RUST), "show", tid], stdin=subprocess.DEVNULL, capture_output=True, env=env_rs, timeout=20)
                        self.assertEqual((rs.returncode, rs.stdout, rs.stderr), (py.returncode, py.stdout, py.stderr))
                        self.assertEqual(rs.returncode, 0)
            self.assertEqual((home / "chorastra.db").read_bytes(), before_db)


if __name__ == "__main__":
    unittest.main()
