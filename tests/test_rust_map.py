"""The map of a repository must be the same from the Rust program, which reads Python code by itself."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import subprocess
import sys
import sysconfig
import tempfile
import unittest
from pathlib import Path

from tests.test_rust_parity import PYTHON, ROOT, RUST, Comparing

CODE = '''# note
"""\\tWhat\\tit does.\\x41\\1012

More."""
import x
@one
@two(1,
     2)
def first(a, b=(1,
        2)):  # why
    if a: return """
# not a comment
"""
    # after

async  def second(): return f"{a["b"]!r:>{w}} {{ }}" rf'\\{a}' rf'\\N{a["}"]}'
class  Big(object):
    """Doc"""

    x = {"def": 1}
    def __init__(self): pass
    def __eq__(self, o): pass
    @property
    async def year(self):
        def inner(): pass
        return 1
    if x:
        def hidden(self): pass
class Small: pass
if x:
    def unseen(): pass
value = \\
    3
def last():
    return 1; x = 2
'''
FILES = {
    "code.py": CODE, "windows.py": CODE.replace("\n", "\r\n"), "old.py": CODE.replace("\n", "\r"), "tabs.py": "class A:\n\tx = 1\n\tdef f(self):\n\t\tpass\n\f\n\tdef g(self): pass\n",
    "broken.py": "def f(:\n", "open.py": "x = '''\n", "steps.py": "if x:\n    a\n  b\n", "step.py": "x = 1\n  y = 2\n", "flat.py": "if x:\ny = 1\n", "feed.py": "def f():\n    pass\n  \x0cdef g(): pass\n", "mixed.py": "if x:\n        a\n\tb\n", "mixed2.py": "if x:\n\ta\n b\n",
    "same.py": "class A:\n  \tx = 1\n  \tdef f(self): pass\n", "print.py": "print 'x'\n", "mark.py": "\ufeffx = 1\n", "null.py": "x = 1\0\n", "empty.py": "",
    "many.py": "".join(f"def f{n}(): pass\n" for n in range(20)), "joined.py": "'a' \"b\\\nc\" r'\\d'; x = 1\n", "bytes.py": "b'a'\n", "piece.py": "'a'.join(x)\n", "names.py": "µ = 'x'\nclass T:\n    蟒 = 3\n    x\U000E0100 = 4\n",
    "long.py": "'''" + "palabra " * 40 + "'''\n", "blank.py": "# only\n\n", "docs/a.md": "text\n#Title  \n## One\n### No\n## Two ##\n" + "## x\n" * 14, "docs/b.md": "", "docs/deep/c.md": "## Año\x0c## b\u2028## c\n",
    "a.json": '{"b": 1, "a": {"x": [1]}, "b": 2, "c": 1, "d": 1, "e": 1, "f": 1, "g": 1}', "list.json": "[1, 2.5, 1e5]", "text.json": '"añ🎵"', "lines.json": "{}\n{}\n", "bad.json": "{'a': 1}",
    "notes.txt": "  first\u00a0 \nsecond", "wide.toml": "x" * 200, "UPPER.PY": "def f(): pass\n", "Makefile": "all:\n", ".hidden": "x = 1\n", ".config.yml": "a: 1\n", "dot.": "x\n", "photo.png": "x", "script.rb": "puts 1\n",
    "año.txt": "ñ\n", "two  words.md": "# x\n", "taboo/in.txt": "x\n", "big.txt": "x\n" * 1_000_001, "large": "x" * 65_536, "gone.txt": "x\n",
}


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestMap(Comparing):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.addClassCleanup(cls.tmp.cleanup)
        cls.folder = Path(cls.tmp.name).resolve()
        cls.home = cls.folder / "home"
        cls.home.mkdir()
        (cls.home / "config.json").write_text('{"language": "es"}', encoding="utf-8")
        (cls.home / "protected_paths.json").write_text('{"components": ["Taboo"]}', encoding="utf-8")
        cls.HERE = cls.repo = cls.folder / "My repo"
        for name, text in FILES.items():
            path = cls.repo / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(text.encode())
        (cls.repo / "latin.md").write_bytes("# año".encode("latin-1"))
        cls.git("init", "-q")
        cls.git("add", ".")
        cls.git("commit", "-qm", "start")
        (cls.repo / "gone.txt").unlink()
        (cls.repo / "untracked.txt").write_text("x", encoding="utf-8")

    @classmethod
    def git(cls, *args, repo=None):
        identity = ("-c", "user.name=t", "-c", "user.email=t@example.org", "-c", "core.autocrlf=false", "-c", "commit.gpgsign=false")
        subprocess.run(["git", "-C", str(repo or cls.repo), *identity, *args], check=True, capture_output=True)

    def alone(self, *commands, **look):
        self.assert_same([(self.home, ["map", *args], {**look}) for args in commands])

    def test_the_map_is_the_same_without_the_engine(self):
        self.alone(["--repo", str(self.repo)], ["--repo", str(self.repo / "docs")], ["--repo", str(self.repo / "docs"), "--plain"], [])

    def test_a_folder_without_commits_or_files(self):
        for name in ("new", "bare"):
            (self.folder / name).mkdir()
            self.git("init", "-q", repo=self.folder / name)
        (self.folder / "new" / "a.txt").write_text("x\n", encoding="utf-8")
        self.git("add", ".", repo=self.folder / "new")
        self.alone(["--repo", str(self.folder / "new")], ["--repo", str(self.folder / "bare")])

    @unittest.skipIf(os.name == "nt", "Links need a permission on Windows")
    def test_links_are_left_out(self):
        repo = self.folder / "links"
        (repo / "real").mkdir(parents=True)
        (repo / "real" / "a.txt").write_text("x\n", encoding="utf-8")
        (repo / "link.txt").symlink_to(repo / "real" / "a.txt")
        self.git("init", "-q", repo=repo)
        self.git("add", ".", repo=repo)
        self.alone(["--repo", str(repo)])

    def test_the_map_can_be_kept_in_a_file(self):
        target = self.folder / "out" / "map.md"
        target.parent.mkdir()
        kept = support_expected.Sides(self)
        for command in kept.of(PYTHON, [str(RUST)]):
            result = subprocess.run([*command, "map", "--repo", str(self.repo), "--write", f"{target.parent.as_posix()}/./map.md"], capture_output=True, cwd=ROOT,
                                    env=os.environ | {"CHORASTRA_HOME": str(self.home), "CHORASTRA_PYTHON": sys.executable if command is PYTHON else "none"}, timeout=60)
            kept.append((result.returncode, result.stdout, result.stderr, target.read_bytes()))
            target.unlink()
        self.assertEqual(kept[0][0], 0, kept[0][2])
        self.assertEqual(kept[0], kept[1])

    def test_what_is_unusual(self):
        nothing = self.folder / "nothing"
        nothing.mkdir()
        odd = self.folder / "odd"
        odd.mkdir()
        self.git("init", "-q", repo=odd)
        (odd / "a.json").write_text(json.dumps([float("nan")]), encoding="utf-8")
        (odd / "b.py").write_text("'''x'''\nclass Fin: pass\n", encoding="utf-8")
        self.git("add", ".", repo=odd)
        self.assert_same([(self.home, ["map", *args], {}) for args in (["--repo", str(odd)], ["--other"], ["--help"])])
        refused = subprocess.run([str(RUST), "map", "--repo", str(self.repo), "--write", str(nothing)], capture_output=True, cwd=ROOT, env=os.environ | {"CHORASTRA_HOME": str(self.home)}, timeout=60)
        self.assertEqual((refused.returncode, refused.stdout, list(nothing.iterdir())), (2, b"", []))
        self.assertTrue(refused.stderr)

    @support_expected.only_live("it reads other files of the library of Python on each run")
    def test_the_library_of_python_is_read_the_same(self):
        """Real code of every kind, a part of it on each run of the tests."""
        library, repo = Path(sysconfig.get_path("stdlib")), self.folder / "library"
        files = [path for folder in ("asyncio", "json", "unittest", "concurrent", "email", "xml") for path in sorted((library / folder).rglob("*.py"))]
        files += sorted(library.glob("*.py"))[::2]
        for path in files:
            target = repo / path.relative_to(library)
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(path.read_bytes())
        self.git("init", "-q", repo=repo)
        self.git("add", ".", repo=repo)
        self.assertGreater(len(files), 100)
        self.alone(["--repo", str(repo)])


if __name__ == "__main__":
    unittest.main()
