"""Comment and docstring translations must leave the code identical."""
import importlib.util
import unittest
from pathlib import Path

PATH = Path(__file__).resolve().parents[1] / "scripts" / "check_comments_only.py"
spec = importlib.util.spec_from_file_location("check_comments_only", PATH)
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)

OLD = '"""Módulo."""\ndef f(x):\n    """Suma uno."""\n    return x + 1  # más uno\n'


class SameCode(unittest.TestCase):
    def test_translated_comments_are_accepted(self):
        new = '"""Module."""\ndef f(x):\n    """Add one."""\n    # plus one\n    return x + 1\n'
        self.assertTrue(check.same_code(OLD, new))

    def test_code_and_message_changes_are_rejected(self):
        self.assertFalse(check.same_code(OLD, OLD.replace("x + 1", "x + 2")))
        self.assertFalse(check.same_code('print("hola")\n', 'print("hello")\n'))

    def test_removing_a_docstring_is_rejected(self):
        self.assertFalse(check.same_code(OLD, OLD.replace('    """Suma uno."""\n', "")))


if __name__ == "__main__":
    unittest.main()
