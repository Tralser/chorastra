"""What the Rust program does with the computer by itself: ports, the browser, the shortcut, the standard input, and copies that are gone."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import shutil
import subprocess
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from chorastra import messages
from tests.blackbox._harness import http_request
from tests.test_rust_ask import install_program
from tests.test_rust_parity import PYTHON, ROOT, RUST
from tests.test_rust_review import World, clean


class Alone(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = Path(tempfile.mkdtemp()).resolve()
        cls.addClassCleanup(clean, cls.tmp)

    def home(self, name: str, language: str = "en") -> Path:
        home = self.tmp / f"{self._testMethodName}-{name}-{language}"
        home.mkdir()
        (home / "config.json").write_text(json.dumps({"language": language, "quota_auto_s": 0, "local_models": []}), encoding="utf-8")
        return home

    @staticmethod
    def environment(home: Path, **more) -> dict[str, str]:
        drop = ("NO_COLOR", "FORCE_COLOR", "COLORTERM", "WT_SESSION", "TERM", "TERM_PROGRAM", "CHORASTRA_DEPTH")
        env = {name: value for name, value in os.environ.items() if name not in drop}
        return env | {"CHORASTRA_HOME": str(home), "PYTHONPATH": str(ROOT), "CHORASTRA_PYTHON": "no-such-python", "COLUMNS": "300"} | more

    def run_one(self, program, home: Path, *args: str, stdin: bytes = b"", **more) -> tuple[int, str, str]:
        done = subprocess.run([*program, *args], input=stdin, capture_output=True, env=self.environment(home, **more), cwd=ROOT, timeout=60)
        return done.returncode, *(part.decode("utf-8", "replace").replace("\r\n", "\n").replace(str(home), "<home>") for part in (done.stdout, done.stderr))

    def both(self, args, *, before=(), language="en", **more) -> list:
        """What each program says in a data folder of its own, and what it leaves in the folder of the projects."""
        out = support_expected.Sides(self, f"{language} {before} {args} {more}")
        for program in out.of(PYTHON, [str(RUST)]):
            home = self.home(f"home{time.perf_counter_ns()}", language)
            said = [self.run_one(program, home, *step) for step in before]
            said.append(self.run_one(program, home, *args, **more))
            files = {path.relative_to(home).as_posix(): path.read_bytes() for path in sorted((home / "proyectos").rglob("*")) if path.is_file()}
            out.append((said[-1], files, self.run_one(program, home, "template", "list")))
        return out

    def same(self, code: int, *cases: tuple) -> None:
        cases = [(args, {**more, "language": language}) for args, more in cases for language in ("en", "es")]
        with ThreadPoolExecutor(6) as pool:
            for (args, more), (python, rust) in zip(cases, pool.map(lambda case: self.both(case[0], **case[1]), cases)):
                with self.subTest(args=args, **more):
                    self.assertEqual(rust, python)
                    self.assertEqual(rust[0][0], code, rust[0])


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestWindow(Alone):
    def test_a_port_that_cannot_be_used_is_refused(self):
        self.same(1, (["ui", "--port", "8080"], {}))
        for language, value in (("en", "70000"), ("es", "-1"), ("en", "99999999999999999999")):
            code, out, err = self.run_one([str(RUST)], self.home(value, language), "ui", f"--port={value}")
            self.assertEqual((code, out), (2, ""))
            self.assertIn(messages.catalog(language)["err_invalid_field"].split("{")[0], err)
            self.assertIn(value, err)

    def test_the_browser_of_the_user_is_opened(self):
        home, seen = self.home("open"), self.tmp / "address.txt"
        browser = self.tmp / "my browser"
        if not install_program(browser, f"import sys\nfrom pathlib import Path\nPath({str(seen)!r}).write_text(sys.argv[1], encoding='utf-8')\n"):
            self.skipTest("there is no launcher for a simulated browser")
        browser = browser.with_suffix(".exe") if os.name == "nt" else browser
        process = subprocess.Popen([str(RUST), "ui", "--port", "0", "--open"], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, cwd=ROOT,
                                   env=self.environment(home, BROWSER=str(browser)))
        self.addCleanup(process.communicate)
        self.addCleanup(process.kill)
        said = process.stdout.readline().decode("utf-8")
        deadline = time.monotonic() + 20
        while not (seen.is_file() and seen.read_text(encoding="utf-8")):
            self.assertLess(time.monotonic(), deadline, "the browser was not opened")
            time.sleep(0.05)
        address = seen.read_text(encoding="utf-8")
        self.assertIn(address, said)
        self.assertEqual(http_request(address.split("#")[0].split("?")[0].rstrip("/"), "/")[0], 200)

    def test_the_shortcut_is_created_once(self):
        name = {"nt": "Chorastra.lnk"}.get(os.name) or ("Chorastra.command" if os.uname().sysname == "Darwin" else "chorastra.desktop")
        for language in ("en", "es"):
            home, folder = self.home("cut", language), self.tmp / f"año {language}"
            folder.mkdir()
            texts = {"language": language}
            code, out, err = self.run_one([str(RUST)], home, "app", "--shortcut", str(folder))
            self.assertEqual((code, err), (0, ""))
            made = folder / name
            self.assertIn(str(made), out)
            content = made.read_bytes()
            target = "chorastra-app.exe" if os.name == "nt" and RUST.with_name("chorastra-app.exe").is_file() else RUST.name
            self.assertIn(target.encode("utf-16-le" if os.name == "nt" else "utf-8"), content)
            again = self.run_one([str(RUST)], home, "app", "--acceso-directo", str(folder))
            self.assertEqual(again, (1, "", messages.text("app_err_shortcut_exists", texts, path=str(made)) + "\n"))
            self.assertEqual(made.read_bytes(), content)
            lost = self.run_one([str(RUST)], home, "app", "--shortcut", str(folder / "none"))
            self.assertEqual(lost, (1, "", messages.text("app_err_folder_missing", texts, folder=str(folder / "none")) + "\n"))


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestInput(Alone):
    def test_texts_can_come_from_the_standard_input(self):
        text = "Año: be brief.\nSecond line\n".encode()
        self.same(0, (["project", "web", "--instructions", "-"], {"stdin": text}), (["template", "add", "mine", "-"], {"stdin": text}))

    def test_a_text_that_cannot_be_read_is_refused(self):
        missing = str(self.tmp / "none.md")
        self.same(2, (["project", "web", "--add", missing], {}), (["template", "add", "mine", "-"], {"stdin": b""}))
        for args in (["project", "web", "--instructions", "-"], ["template", "add", "mine", "-"]):
            code, out, err = self.run_one([str(RUST)], self.home(args[0]), *args, stdin=b"\xff\xfe")
            self.assertEqual((code, out), (2, ""), args)
            self.assertIn("UTF-8", err)
        code, out, err = self.run_one([str(RUST)], self.home("missing"), "project", "web", "--instructions", missing)
        self.assertEqual((code, out), (2, ""))
        self.assertIn(messages.text("err_source_missing", {"language": "en"}, path=missing), err)

    def test_what_contradicts_itself_is_refused(self):
        self.same(2, (["chat", "web", "s", "--pin", "--unpin"], {}), (["chat", "web", "s", "--fijar", "--desfijar"], {}))

    def test_a_check_from_inside_another_task(self):
        for language in ("en", "es"):
            home = self.home("depth", language)
            look = {"CHORASTRA_DEPTH": "1", "PATH": "C:\\nowhere" if os.name == "nt" else "/nowhere"}
            self.assertEqual(*support_expected.both(self, None, lambda is_rust: self.run_one([str(RUST)] if is_rust else PYTHON, home, "check", **look)))

    @unittest.skipIf(os.name == "nt", "the arguments of Windows are always text")
    def test_an_argument_that_is_not_text_is_refused(self):
        done = subprocess.run([str(RUST), "ask", b"\xff"], stdin=subprocess.DEVNULL, capture_output=True, env=self.environment(self.home("bytes")), timeout=60)
        self.assertEqual((done.returncode, done.stdout), (2, b""))
        self.assertTrue(done.stderr)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestLostCopy(Alone):
    def test_a_copy_that_somebody_deleted_is_told(self):
        for language in ("en", "es"):
            world = World(self.tmp / f"lost-{language}", config={"language": language})
            shutil.rmtree(world.work)
            before = {path: path.read_bytes() for path in world.repo.rglob("*") if path.is_file() and ".git" not in path.parts}
            said = messages.text("workcopy_err_missing", {"language": language}, task="T-1")
            for args in (["changes", "T-1"], ["apply", "T-1", "--yes"]):
                with self.subTest(language=language, args=args):
                    code, out, err = self.run_one([str(RUST)], world.home, *args)
                    self.assertEqual((code, out), (2, ""))
                    self.assertIn(said, err)
            self.assertEqual({path: path.read_bytes() for path in before}, before)
            self.assertEqual(self.run_one([str(RUST)], world.home, "discard", "T-1", "--yes")[0], 0)


if __name__ == "__main__":
    unittest.main()
