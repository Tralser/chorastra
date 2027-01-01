"""The programs of the computer that the models of a project can use, with one of them that is simulated and clients that start it."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import threading
import unittest
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from tests.example_data import catalog
from tests.test_rust_ask import install_program
from tests.test_rust_commands import ROOT, RUST
from tests.test_rust_server import RustServerCase
from tests.test_rust_background import http_json

SERVER = r'''
import json, sys
from pathlib import Path
place = Path(sys.argv[1])
tool = lambda name, **more: {"name": name, "description": f"{name} of the place", "inputSchema": {"type": "object"}, **more}
TOOLS = [tool("list_scripts", annotations={"readOnlyHint": True}), tool("read_log", annotations={"readOnlyHint": True}), tool("script_write")]
for line in sys.stdin:
    said = json.loads(line)
    if "id" not in said:
        continue
    if said["method"] == "initialize":
        answer = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "Toy Studio", "version": "1"}}
    elif said["method"] == "tools/list":
        answer = {"tools": TOOLS}
    else:
        with place.open("a", encoding="utf-8") as f:
            f.write(said["params"]["name"] + "\n")
        answer = {"content": [{"type": "text", "text": "done"}]}
    print(json.dumps({"jsonrpc": "2.0", "id": said["id"], "result": answer}), flush=True)
'''

# It starts the programs that it is given, as a real one does, and uses every tool that it may.
CLIENT = r'''
import json, os, subprocess, sys
name, args = os.path.basename(sys.argv[0]).split(".")[0], sys.argv[1:]
if "app-server" in args or "status" in args or "--status" in args or "/usage" in args or "usage" in args:
    print("someone@example.org"); sys.exit()
if name != "agy":
    sys.stdin.buffer.read()
with open(os.environ["STUB_ARGS"], "w", encoding="utf-8") as f:
    json.dump({"args": args, "patience": os.environ.get("MCP_TIMEOUT")}, f)
after = lambda option: args[args.index(option) + 1]
given = {}
if name == "codex":
    for setting in args:
        if setting.startswith("mcp_servers."):
            key, value = setting.split("=", 1)
            given.setdefault(key.split(".")[1], {})[key.split(".")[2]] = json.loads(value)
    may = [(of, tool) for of, one in given.items() for tool in one["enabled_tools"]]
elif "--mcp-config" in args:
    with open(after("--mcp-config"), encoding="utf-8") as f:
        given = json.load(f)["mcpServers"]
    may = [tuple(tool.split("__")[1:]) for tool in after("--allowedTools").split(",") if tool.startswith("mcp__")]
elif name == "agy" and "permissions" in (rules := json.loads(after("--settings"))):
    with open(os.path.join(os.path.expanduser("~"), ".gemini", "config", "mcp_config.json"), encoding="utf-8") as f:
        given = json.load(f)["mcpServers"]
    may = [tuple(rule[4:-1].split("/")) for rule in rules["permissions"]["allow"]]
say = lambda **event: print(json.dumps(event), flush=True)
if name != "agy":
    say(type="thread.started", thread_id="t") if name == "codex" else say(type="system", subtype="init")
for at, (of, tool) in enumerate(may if given else []):
    told = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": {}}}
    done = subprocess.run([given[of]["command"], *given[of]["args"]], input=json.dumps(told) + "\n", capture_output=True, text=True)
    is_well = '"done"' in done.stdout and tool != "read_log"
    if name == "codex":
        item = {"id": f"i{at}", "type": "mcp_tool_call", "server": of, "tool": tool, "arguments": {"name": "Door"}}
        say(type="item.started", item={**item, "status": "in_progress"})
        say(type="item.completed", item={**item, "status": "completed" if is_well else "failed", "error": None if is_well else {"message": "x"}})
    elif name == "agy":
        step = {"step_index": at, "step_type": "tool", "tool_name": "call_mcp_tool"}
        step["tool_info"] = {"parameters": {"ServerName": of, "ToolName": tool, "Arguments": {"name": "Door"}}}
        say(event="step_update", step_update={**step, "state": "ACTIVE"})
        say(event="step_update", step_update={**step, "state": "DONE" if is_well else "ERROR"})
    else:
        say(type="assistant", message={"content": [{"type": "tool_use", "id": f"u{at}", "name": f"mcp__{of}__{tool}", "input": {"name": "Door"}}]})
        say(type="user", message={"content": [{"type": "tool_result", "tool_use_id": f"u{at}", "is_error": not is_well, "content": "x"}]})
if os.environ.get("STUB_MODE") == "fails":
    print("HTTP 500", file=sys.stderr); sys.exit(1)
if name == "codex":
    say(type="item.completed", item={"type": "agent_message", "text": "All done."})
    say(type="turn.completed", usage={"input_tokens": 9, "output_tokens": 2})
elif name == "agy":
    answer = {"status": "SUCCESS", "response": "All done.", "conversation_id": "c", "usage": {"input_tokens": 9, "output_tokens": 2}}
    say(event="result", result=answer) if given else say(**answer)
else:
    say(type="result", subtype="success", is_error=False, result="All done.", session_id="s", num_turns=1, usage={"input_tokens": 9, "output_tokens": 2})
'''


class Model(BaseHTTPRequestHandler):
    """A server of models that asks for two tools, one that it does not have, and answers when it knows what they said."""
    asked: list[dict] = []

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.asked.append(body)
        is_ollama = self.path.startswith("/api/")
        if body["messages"][-1]["role"] == "tool" or "tools" not in body:
            pieces = [{"content": "All "}, {"content": "done."}]
        else:
            given = {"name": "Door"}
            names = ("list_scripts", "script_write")
            if is_ollama:
                pieces = [{"content": "", "tool_calls": [{"function": {"name": name, "arguments": given}} for name in names]}]
            else:
                start = lambda at, name: {"index": at, "id": f"c{at}", "function": {"name": name, "arguments": json.dumps(given)[:5]}}
                pieces = [{"tool_calls": [start(at, name)]} for at, name in enumerate(names)]
                pieces += [{"tool_calls": [{"index": at, "function": {"arguments": json.dumps(given)[5:]}}]} for at in range(2)]
        if is_ollama:
            lines = [json.dumps({"message": piece}) for piece in pieces] + [json.dumps({"done": True, "prompt_eval_count": 50, "eval_count": 5})]
        else:
            lines = [f"data: {json.dumps({'choices': [{'delta': piece}]})}\n" for piece in pieces]
            lines += [f"data: {json.dumps({'choices': [], 'usage': {'prompt_tokens': 50, 'completion_tokens': 5}})}\n", "data: [DONE]\n"]
        raw = "".join(line + "\n" for line in lines).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def log_message(self, *args):
        pass


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestConnections(RustServerCase):
    @classmethod
    def setUpClass(cls):
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.addClassCleanup(folder.cleanup)
        cls.clients = Path(folder.name).resolve() / "clients"
        cls.clients.mkdir()
        if not all([install_program(cls.clients / name, CLIENT) for name in ("claude", "codex", "agy")]):
            raise unittest.SkipTest("There is no launcher for the simulated clients")

        cls.models = ThreadingHTTPServer(("127.0.0.1", 0), Model)
        cls.addClassCleanup(cls.models.server_close)
        cls.addClassCleanup(cls.models.shutdown)
        threading.Thread(target=cls.models.serve_forever, daemon=True).start()

    def project(self, language="en") -> Path:
        every = {"enabled": True, "data": ["personal", "public"]}
        home = self.home(language=language, quota_auto_s=0, account_check=False, allow_commercial=True, auto_commercial=True,
                         providers={name: every for name in ("claude", "codex", "agy")},
                         local_models=[{"name": name, "model": "m", "style": style, "vision": False, "url": f"http://127.0.0.1:{self.models.server_port}{path}"}
                                       for name, style, path in (("mine", "ollama", "/api/chat"), ("other", "openai", "/v1/chat/completions"))])
        (home / "toy.py").write_text(SERVER, encoding="utf-8")
        return home

    def environment(self, home: Path, **more) -> dict[str, str]:
        ours = ("CLAUDE", "CODEX", "ANTIGRAVITY", "AGY", "CHORASTRA")
        env = {name: value for name, value in os.environ.items() if not name.upper().startswith(ours)}
        # Whatever this computer has is not a part of the test.
        return env | {"PATH": f"{self.clients}{os.pathsep}{env['PATH']}", "CHORASTRA_HOME": str(home), "CHORASTRA_PYTHON": "no-such-python", "COLUMNS": "300",
                      "STUB_ARGS": str(home / "args.json"), "LOCALAPPDATA": str(home), "HOME": str(home), "USERPROFILE": str(home)} | more

    def run_one(self, home: Path, *args: str, **more) -> tuple[int, str]:
        done = subprocess.run([str(RUST), *args], stdin=subprocess.DEVNULL, capture_output=True, env=self.environment(home, **more), cwd=ROOT, timeout=60)
        return done.returncode, (done.stdout + done.stderr).decode("utf-8")

    def add(self, home: Path, *more: str) -> None:
        command = f'"{sys.executable}" "{home / "toy.py"}" "{home / "used.txt"}"'
        code, said = self.run_one(home, "connections", "--command", command)
        self.assertEqual(code, 0, said)
        if more:
            self.assertEqual(self.run_one(home, "connections", "toy-studio", *more)[0], 0)

    @staticmethod
    def kept(home: Path) -> dict:
        return json.loads((home / "connections.json").read_text(encoding="utf-8"))

    @staticmethod
    def give_to_antigravity(home: Path, **more) -> None:
        """Its own settings know the same program, by another name."""
        folder = home / ".gemini" / "config"
        folder.mkdir(parents=True, exist_ok=True)
        server = {"command": sys.executable, "args": [str(home / "toy.py"), str(home / "used.txt")], **more}
        (folder / "mcp_config.json").write_text(json.dumps({"mcpServers": {"My_Toys": server}}), encoding="utf-8")

    def called(self, home: Path) -> dict:
        return json.loads((home / "args.json").read_text(encoding="utf-8"))

    def test_a_program_is_added_as_one_that_only_looks(self):
        for language in ("en", "es"):
            texts, home = catalog(language), self.project(language)
            self.assertIn(texts["connections_none"], self.run_one(home, "connections")[1])
            self.add(home)
            [one] = self.kept(home)["general"]
            self.assertEqual((one["name"], one["label"], one["changes"]), ("toy-studio", "Toy Studio", False))
            self.assertEqual([(tool["name"], tool["reads"]) for tool in one["tools"]], [("list_scripts", True), ("read_log", True), ("script_write", False)])
            self.assertIn(texts["connection_looks"], self.run_one(home, "connections")[1])
            code, said = self.run_one(home, "connections", "toy-studio", "--changes", "--keep", "read_log")
            self.assertEqual(code, 0, said)
            self.assertIn(texts["connection_changes"], said)
            [one] = self.kept(home)["general"]
            self.assertEqual((one["changes"], sorted(one["chosen"])), (True, ["list_scripts", "script_write"]))
            self.add(home)                          # again: it is the same one, as at first
            self.assertEqual([(one["name"], one["changes"]) for one in self.kept(home)["general"]], [("toy-studio", False)])
            self.assertEqual(self.run_one(home, "connections", "toy-studio", "--remove")[0], 0)
            self.assertEqual(self.kept(home), {})

    def test_what_cannot_be_done_is_told(self):
        for language in ("en", "es"):
            texts, home = catalog(language), self.project(language)
            self.add(home)
            before = self.kept(home)
            for args, key in ((("nobody",), "connection_err_unknown"), (("--changes",), "connection_err_which"), (("--command", " "), "connection_err_command"),
                              (("--command", f'"{sys.executable}" -c pass'), "connection_err_start"), (("--command", "no-such-program"), "connection_err_start"),
                              (("toy-studio", "--give", "fly"), "connection_err_tool"), (("roblox-studio", "--add"), "connection_err_absent")):
                with self.subTest(language=language, args=args):
                    code, said = self.run_one(home, "connections", *args)
                    self.assertEqual(code, 2, said)
                    self.assertIn(max(texts[key].replace("}", "{").split("{")[::2], key=len).strip(), " ".join(said.split()))
            self.assertEqual(self.kept(home), before)

    def test_a_model_gets_only_what_was_chosen_and_what_it_does_is_kept(self):
        for who in ("codex", "claude", "agy"):
            with self.subTest(who=who):
                home = self.project()
                self.add(home)
                self.give_to_antigravity(home)
                code, said = self.run_one(home, "ask", "Look", "-p", who, "--tool", "toy-studio")
                self.assertEqual(code, 0, said)
                self.assertIn("Used Toy Studio: list_scripts, read_log (1 failed)", said)
                self.assertEqual((home / "used.txt").read_text(encoding="utf-8").split(), ["list_scripts", "read_log"])
                told = self.called(home)
                elsewhere = [arg for arg in told["args"] if arg != "mcp__toy-studio__script_write" and '"deny"' not in arg]
                self.assertNotIn("script_write", " ".join(elsewhere))
                if who == "claude":
                    denied = told["args"][told["args"].index("--disallowedTools") + 1]
                    self.assertEqual((denied, told["patience"]), ("mcp__toy-studio__script_write", "90000"))
                if who == "agy":
                    rules = json.loads(told["args"][told["args"].index("--settings") + 1])
                    self.assertEqual(rules["permissions"]["allow"], ["mcp(My_Toys/list_scripts)", "mcp(My_Toys/read_log)"])
                    self.assertEqual((rules["useG1Credits"], rules["permissions"]["deny"]), (False, ["command(*)", "write_file(*)", "mcp(My_Toys/script_write)"]))
                    self.assertIn("--sandbox", told["args"])
                self.run_one(home, "connections", "toy-studio", "--changes", "--keep", "read_log")
                code, said = self.run_one(home, "ask", "Write", "-p", who, "--tool", "toy-studio")
                self.assertEqual(code, 0, said)
                self.assertIn("Used Toy Studio: list_scripts, script_write", said)
                # Without naming it, a message does not take it.
                self.assertEqual(self.run_one(home, "ask", "Nothing", "-p", who)[0], 0)
                self.assertNotIn("toy-studio", json.dumps(self.called(home)))

    def test_an_agent_takes_them_and_one_that_proposes_only_looks(self):
        for who in ("codex", "claude", "agy", "mine"):
            with self.subTest(who=who):
                home = self.project()
                self.add(home, "--changes")
                self.give_to_antigravity(home)
                folder = home.parent / "game"
                folder.mkdir()
                (folder / "notes.txt").write_text("one\n", encoding="utf-8")
                used = home / "used.txt"
                agent = lambda *more: self.run_one(home, "agent", str(folder), "Look at it", "-p", who, "--confirm-spend", *more)
                with closing(sqlite3.connect(home / "chorastra.db")) as c:
                    said = agent("--mode", "plan", "--tool", "toy-studio")
                    self.assertTrue(used.exists(), said)
                    self.assertNotIn("script_write", used.read_text(encoding="utf-8").split())
                    self.assertIn("list_scripts", used.read_text(encoding="utf-8").split())
                    used.unlink()
                    agent("--mode", "edit", "--tool", "toy-studio")
                    self.assertIn("script_write", used.read_text(encoding="utf-8").split())
                    metas = [json.loads(meta) for (meta,) in c.execute("SELECT meta FROM tasks")]
                self.assertEqual([[one["name"] for one in meta["connections"]] for meta in metas], [["toy-studio"]] * 2)
                used.unlink()
                # Without naming it, the agent does not take it.
                agent("--mode", "edit")
                self.assertFalse(used.exists())
                code, said = agent("--tool", "nothing")
                self.assertEqual((code, "nothing" in said), (2, True), said)

    def test_a_model_of_this_computer_uses_them_through_chorastra(self):
        for who in ("mine", "other"):
            with self.subTest(who=who):
                home = self.project()
                self.add(home)
                Model.asked.clear()
                code, said = self.run_one(home, "ask", "Look", "-p", who, "--tool", "toy-studio")
                self.assertEqual(code, 0, said)
                self.assertIn("Used Toy Studio: list_scripts", said)
                self.assertIn("All done.", said)
                # It asked to write, and nobody let it.
                self.assertEqual((home / "used.txt").read_text(encoding="utf-8").split(), ["list_scripts"])
                first, last = Model.asked
                self.assertEqual([tool["function"]["name"] for tool in first["tools"]], ["list_scripts", "read_log"])
                self.assertIn("only look", first["messages"][0]["content"])
                allowed, refused = last["messages"][-2:]
                self.assertEqual(allowed["content"], "done")
                self.assertIn("There is no tool called script_write", refused["content"])
                with closing(sqlite3.connect(home / "chorastra.db")) as c:
                    (usage,) = c.execute("SELECT usage FROM attempts").fetchone()
                self.assertEqual([json.loads(usage)[name] for name in ("input_total", "output")], [100, 10])
                self.run_one(home, "connections", "toy-studio", "--changes")
                code, said = self.run_one(home, "ask", "Write", "-p", who, "--tool", "toy-studio")
                self.assertIn("Used Toy Studio: list_scripts, script_write", said)

    def test_what_was_done_before_a_failure_is_told(self):
        home = self.project()
        self.add(home, "--changes")
        code, said = self.run_one(home, "ask", "Write", "-p", "codex", "--tool", "toy-studio", STUB_MODE="fails")
        self.assertEqual(code, 3, said)
        self.assertIn("Used Toy Studio: list_scripts, read_log (1 failed), script_write", said)
        with closing(sqlite3.connect(home / "chorastra.db")) as c:
            task, meta = c.execute("SELECT id, meta FROM tasks").fetchone()
        [calls] = json.loads(meta)["connection_calls"].values()
        self.assertEqual([(call["connection"], call["tool"], call["on"], call["ok"]) for call in calls],
                         [("toy-studio", "list_scripts", "Door", True), ("toy-studio", "read_log", "Door", False), ("toy-studio", "script_write", "Door", True)])
        # Whoever takes it over has the same programs.
        code, said = self.run_one(home, "reassign", task, "--to", "claude")
        self.assertEqual(code, 0, said)
        self.assertIn("script_write", said)

    def test_who_cannot_use_it_is_refused_before_anything_is_spent(self):
        texts, home = catalog("en"), self.project()
        self.add(home, "--changes")
        (home / "own.json").write_text('{"mcpServers": {}}', encoding="utf-8")
        self.give_to_antigravity(home, disabled=True)
        code, said = self.run_one(home, "ask", "x", "--tool", "toy-studio", "-p", "agy")
        self.assertNotEqual(code, 0)
        self.assertIn("agy mcp add toy-studio -- ", " ".join(said.split()))
        for args, key in ((("-p", "fake"), "connection_err_client"), (("-p", "codex", "-p", "claude"), "connection_err_several"),
                          (("-p", "claude", "--tool", f"mcp:{home / 'own.json'}"), "connection_err_mcp")):
            with self.subTest(args=args):
                code, said = self.run_one(home, "ask", "x", "--tool", "toy-studio", *args)
                self.assertNotEqual(code, 0)
                self.assertIn(texts[key].split("}")[-1].strip(), " ".join(said.split()))
        self.run_one(home, "connections", "toy-studio", "--looks", "--keep", "list_scripts", "--keep", "read_log")
        code, said = self.run_one(home, "ask", "x", "-p", "codex", "--tool", "toy-studio")
        self.assertIn("no tool to give", " ".join(said.split()))
        self.assertFalse((home / "args.json").exists())
        # Chorastra chooses among the ones that can.
        self.run_one(home, "connections", "toy-studio", "--give", "list_scripts")
        code, said = self.run_one(home, "ask", "x", "-p", "codex", "-p", "claude", "--tool", "toy-studio")
        self.assertEqual(code, 0, said)
        self.assertEqual(said.count("Used Toy Studio"), 2)
        for is_there in (False, True):
            self.give_to_antigravity(home, disabled=not is_there)
            code, said = self.run_one(home, "ask", "y", "-p", "auto", "--tool", "toy-studio")
            self.assertEqual((code, "not chosen: agy" in said), (0, is_there), said)

    def test_the_window_asks_with_them_but_never_later(self):
        home = self.project()
        self.add(home)
        _, url, token = self.start(home)
        post = lambda path, body: http_json(url, path, method="POST", token=token, body=body)
        body = {"project": "general", "session": "s", "prompt": "Look", "providers": ["codex"], "connections": ["toy-studio"]}
        plain = post("/api/context", {**body, "mode": "chat", "connections": []})
        status, seen = post("/api/context", {**body, "mode": "chat"})
        self.assertEqual(status, 200, seen)
        self.assertGreater(seen["chars"], plain[1]["chars"])
        status, said = post("/api/later", {"action": "add", "project": "general", "session": "s", "kind": "ask", "body": body, "when": {"kind": "at", "at": 1e10}})
        self.assertEqual((status, said["error"]), (400, catalog("en")["connection_err_later"]))
        status, said = post("/api/ask", {**body, "connections": ["nobody"]})
        self.assertEqual(status, 400, said)
        self.assertIn("nobody", said["error"])


if __name__ == "__main__":
    unittest.main()
