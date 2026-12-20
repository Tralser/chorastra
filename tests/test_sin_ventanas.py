"""Prevents console launches without I/O redirection or CREATE_NO_WINDOW."""

import ast
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def _no_window(node):
    if isinstance(node, ast.BinOp) and isinstance(node.op, ast.BitOr):
        return _no_window(node.left) or _no_window(node.right)
    if isinstance(node, ast.Constant) and type(node.value) is int:
        return bool(node.value & 0x08000000)
    if isinstance(node, ast.Attribute):
        return node.attr == "CREATE_NO_WINDOW"
    return (isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id == "getattr"
            and len(node.args) >= 2 and isinstance(node.args[1], ast.Constant)
            and node.args[1].value == "CREATE_NO_WINDOW")


def uncovered(source):
    tree = ast.parse(source)
    modules = {"subprocess"}
    known = {}
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            modules.update(a.asname or a.name for a in node.names if a.name == "subprocess")
        if isinstance(node, ast.ImportFrom) and node.module == "subprocess":
            known.update((a.asname or a.name, a.name) for a in node.names if a.name in {"Popen", "run"})

    def proc(node, aliases):
        if isinstance(node, ast.Name):
            return aliases.get(node.id)
        if (isinstance(node, ast.Attribute) and isinstance(node.value, ast.Name)
                and node.value.id in modules and node.attr in {"Popen", "run"}):
            return node.attr
        return None

    class Scan(ast.NodeVisitor):
        def __init__(self):
            self.aliases = known.copy()
            self.lines = []

        def visit_FunctionDef(self, node):
            previous = self.aliases
            self.aliases = previous.copy()
            args = [*node.args.posonlyargs, *node.args.args]
            defaults = dict(zip([arg.arg for arg in args][-len(node.args.defaults):], node.args.defaults))
            defaults.update(zip((a.arg for a in node.args.kwonlyargs), node.args.kw_defaults))
            for name, value in defaults.items():
                kind = proc(value, previous)
                if kind:
                    self.aliases[name] = kind
            self.generic_visit(node)
            self.aliases = previous

        visit_AsyncFunctionDef = visit_FunctionDef

        def visit_Assign(self, node):
            kind = proc(node.value, self.aliases)
            if kind:
                for target in node.targets:
                    if isinstance(target, ast.Name):
                        self.aliases[target.id] = kind
            self.generic_visit(node)

        def visit_Call(self, node):
            kind = proc(node.func, self.aliases)
            if kind:
                kwargs = {k.arg: k.value for k in node.keywords}
                redirected = any(k in kwargs and not (isinstance(kwargs[k], ast.Constant) and kwargs[k].value is None)
                                 for k in ("stdin", "stdout", "stderr"))
                if kind == "run":
                    capture = kwargs.get("capture_output")
                    given_input = kwargs.get("input")
                    redirected |= isinstance(capture, ast.Constant) and capture.value is True
                    redirected |= given_input is not None and not (
                        isinstance(given_input, ast.Constant) and given_input.value is None)
                if not redirected and not _no_window(kwargs.get("creationflags")):
                    self.lines.append(node.lineno)
            self.generic_visit(node)

    scan = Scan()
    scan.visit(tree)
    return scan.lines


class TestSinVentanas(unittest.TestCase):
    def test_detects_direct_and_injected_launches(self):
        source = ("import subprocess as sp\nfrom subprocess import run as launch\n"
                  "sp.Popen(['a'])\nlaunch(['b'], capture_output=True)\n"
                  "def worker(spawn=sp.Popen):\n    spawn(['c'])\n"
                  "sp.run(['d'], creationflags=getattr(sp, 'CREATE_NO_WINDOW', 0))\n"
                  "sp.Popen(['e'], stdin=None, creationflags=0)\n")
        self.assertEqual(uncovered(source), [3, 6, 8])

    def test_all_unredirected_launches_in_chorastra_hide_the_console(self):
        errors = [f"{path.name}:{line}" for path in sorted((ROOT / "chorastra").glob("*.py"))
                  for line in uncovered(path.read_text(encoding="utf-8"))]
        self.assertEqual(errors, [], "Lanzamiento sin redirección ni CREATE_NO_WINDOW")
