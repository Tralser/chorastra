"""`chorastra understand`: what a folder is, which code goes with a question, and how a model asks for more of it.

The model is a server of this test, so nothing real is ever called.
"""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import shutil
import subprocess
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from tests.test_rust_commands import RUST

KEY = "sk-ant-" + "a1B2" * 10
FILES = {
    "README.md": "# Garden\n\nA program that waters the [beds](https://example.com/beds) of a garden when the ground is dry, and tells what it did.\n",
    "Cargo.toml": '[package]\nname = "garden"\n',
    "src/main.rs": "//! Starts the program.\n\nfn main() {\n    pump::open_valve(3);\n}\n",
    "src/pump.rs": "//! The pump and its valves.\n\n/// Open a valve for some minutes.\npub fn open_valve(minutes: u32) {\n    println!(\"{minutes}\");\n}\n" + "\n// more\n" * 400 + "\npub fn close_every_valve() {\n    stop_the_motor();\n}\n",
    "src/weather.rs": f"//! Asks for the rain of tomorrow.\n\nconst EXAMPLE: &str = \"{KEY}\";\n\npub fn rain_tomorrow() -> f32 {{\n    0.4\n}}\n",
    ".env": "TOKEN=1\n",
    "logo.png": "\x00\x01",
}


class Model(BaseHTTPRequestHandler):
    """A local model that says what the test wants, one answer after another."""
    answers: list = []
    asked: list = []

    def log_message(self, *_args):
        pass

    def do_GET(self):
        self.reply(b"{}")

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        prompt = body["messages"][-1]["content"]
        type(self).asked.append(prompt)
        if "format" in body:
            keys = body["format"]["properties"]
            said = json.dumps({"purpose": "Moves the water", "words": ["irrigation"]} if "purpose" in keys else {"what": "It waters a garden.", "areas": [], "start": ["src/main.rs", "src/none.rs"], "runs": [], "doubts": ["Who fills the tank?"]})
        else:
            said = type(self).answers.pop(0)
        self.reply(json.dumps({"message": {"content": said}, "done": True, "prompt_eval_count": 100, "eval_count": 5}).encode() + b"\n")

    def reply(self, raw):
        self.send_response(200)
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestUnderstand(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(tmp.cleanup)
        self.home, self.folder = Path(tmp.name).resolve() / "home", Path(tmp.name).resolve() / "garden"
        self.home.mkdir()
        for name, text in FILES.items():
            (self.folder / name).parent.mkdir(parents=True, exist_ok=True)
            (self.folder / name).write_bytes(text.encode())
        subprocess.run(["git", "init", "-q"], cwd=self.folder, check=True, capture_output=True)
        server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        Model.answers, Model.asked = [], []
        local = {"name": "mine", "model": "m", "style": "ollama", "vision": False, "url": f"http://127.0.0.1:{server.server_address[1]}"}
        self.settle(local_models=[local], providers={"mine": {"enabled": True, "data": ["personal", "public"]}})

    def settle(self, **config):
        (self.home / "config.json").write_text(json.dumps({"language": "en", **config}), encoding="utf-8")

    def run_it(self, *args, code=0):
        git = str(Path(shutil.which("git")).parent)
        kept = {k: v for k, v in os.environ.items() if not k.upper().startswith(("CLAUDE", "CODEX", "CHORASTRA"))}
        env = kept | {"CHORASTRA_HOME": str(self.home), "PATH": os.pathsep.join([git, os.environ["PATH"]]), "COLUMNS": "100"}
        done = subprocess.run([str(RUST), "--plain", *args], stdin=subprocess.DEVNULL, capture_output=True, env=env, cwd=self.home, timeout=60)
        self.assertEqual(done.returncode, code, done.stderr.decode())
        return done.stdout.decode() if code == 0 else done.stderr.decode()

    def learn(self, *more):
        return json.loads(self.run_it("understand", str(self.folder), "--project", "web", "--json", *more))

    def test_a_folder_is_understood_without_a_model(self):
        got = self.learn("--no-model")
        self.assertEqual((got["files"], got["read"], got["left"]["private"], Model.asked), (5, 0, 1, []))
        self.assertEqual(got["portrait"]["what"], "A program that waters the beds of a garden when the ground is dry, and tells what it did.")
        self.assertIn("cargo run", got["portrait"]["runs"])
        self.assertEqual(got["portrait"]["start"], ["src/main.rs"])

    def test_only_the_code_of_the_question_goes(self):
        ask = lambda question: json.loads(self.run_it("understand", str(self.folder), "--question", question, "--json"))
        found = ask("How do I open a valve of the pump?")
        self.assertIn("src/pump.rs", [one["nombre"] for one in found["excerpts"]])
        self.assertLess(len(found["text"]), 9000)
        rain = ask("Where is the rain of tomorrow asked for?")["text"]
        self.assertIn("rain_tomorrow", rain)
        self.assertNotIn(KEY, rain)
        self.assertEqual(ask("Write a poem about winter mornings in Lisbon")["text"], "")

    def test_a_local_model_reads_each_file_once(self):
        self.assertEqual(self.learn()["read"], 5)
        self.assertEqual(self.learn()["read"], 0)
        (self.folder / "src/main.rs").write_text("//! Starts it all.\nfn main() {}\n", encoding="utf-8")
        got = self.learn()
        self.assertEqual((got["read"], got["portrait"]["what"], got["portrait"]["start"]), (1, "It waters a garden.", ["src/main.rs"]))
        self.assertFalse(any(KEY in prompt for prompt in Model.asked))

    def test_a_model_gets_the_code_it_asks_for(self):
        self.learn("--no-model")
        Model.answers = ["NEED: close_every_valve\nNEED: .env", "It stops the motor."]
        said = self.run_it("ask", "How do I open a valve of the pump?", "--project", "web", "--session", "s", "-p", "mine")
        self.assertIn("It stops the motor.", said)
        self.assertNotIn("NEED:", said)
        first, second = Model.asked
        self.assertNotIn("stop_the_motor", first)
        self.assertIn("stop_the_motor", second)
        self.assertTrue(second.startswith(first))
        self.assertIn(".env is not sent", second)
        self.assertNotIn("TOKEN=1", second)

    def test_a_model_is_told_which_images_it_cannot_see(self):
        self.learn("--no-model")
        Model.answers = ["NEED: README.md\nNEED: logo.png", "A garden."]
        self.assertIn("A garden.", self.ask("How do I open a valve of the pump?"))
        self.assertIn("# Garden", Model.asked[1])
        self.assertIn("you cannot see images", Model.asked[1])

    def test_a_small_model_gets_the_files_that_the_question_names(self):
        self.learn("--no-model")
        Model.answers = ["It waters.", "Snow falls."]
        self.ask("What does the readme say?")
        self.assertIn("### README.md\n# Garden", Model.asked[0])
        self.assertIn("1 images that you did not receive", Model.asked[0])
        self.ask("Write a poem about winter mornings in Lisbon")
        self.assertNotIn("project folder", Model.asked[1])

    def ask(self, question):
        return self.run_it("ask", question, "--project", "web", "--session", "s", "-p", "mine")

    def test_a_model_that_only_asks_is_stopped(self):
        self.learn("--no-model")
        Model.answers = ["NEED: something nowhere"] * 5
        self.run_it("ask", "How do I open a valve of the pump?", "--project", "web", "--session", "s", "-p", "mine")
        self.assertEqual(len(Model.asked), 2)

    def test_what_cannot_be_understood_is_refused(self):
        self.assertIn("nowhere", self.run_it("understand", str(self.folder / "nowhere"), code=2))
        self.assertIn("other", self.run_it("understand", str(self.folder), "--model", "other", code=2))


if __name__ == "__main__":
    unittest.main()
