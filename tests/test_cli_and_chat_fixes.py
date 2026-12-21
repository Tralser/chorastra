"""Regression tests for Spanish argparse text, chat MEMORIA stripping, and README status rows."""
from __future__ import annotations

import io
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

from chorastra import cli_help, messages
from ui_js_harness import node_available, run_ui_v2_probe

ROOT = Path(__file__).resolve().parent.parent


class CliAndReadmeFixesTests(unittest.TestCase):
    def tearDown(self):
        cli_help.install_argparse_translator("en")

    def test_argparse_output_translated_in_spanish_and_preserved_in_english(self):
        cli_help.install_argparse_translator("es")
        parser_es = cli_help.build_parser(messages.catalog("es"))
        help_es = parser_es._chorastra_sub.choices["ask"].format_help()
        self.assertIn("uso:", help_es)
        self.assertIn("opciones:", help_es)
        self.assertIn("muestra este mensaje de ayuda y sale", help_es)
        self.assertNotIn("usage: ", help_es)

        err_es = io.StringIO()
        with redirect_stderr(err_es):
            with self.assertRaises(SystemExit):
                parser_es.parse_args(["list", "--no-existe"])
        self.assertIn("uso:", err_es.getvalue())
        self.assertIn("argumentos no reconocidos:", err_es.getvalue())

        req_es = io.StringIO()
        with redirect_stderr(req_es):
            with self.assertRaises(SystemExit):
                parser_es.parse_args([])
        self.assertIn("los siguientes argumentos son obligatorios:", req_es.getvalue())

        cli_help.install_argparse_translator("en")
        parser_en = cli_help.build_parser(messages.catalog("en"))
        help_en = parser_en._chorastra_sub.choices["ask"].format_help()
        self.assertIn("usage: ", help_en)
        self.assertIn("options:", help_en)

    def test_readme_local_models_and_status_rows(self):
        text = (ROOT / "README.md").read_text(encoding="utf-8")
        local_line = next(
            ln for ln in text.splitlines()
            if ln.startswith("| Local models |") and "Ollama" in ln
        )
        cells = [c.strip() for c in local_line.strip("|").split("|")]
        self.assertTrue(cells[3].startswith("Yes"), local_line)
        self.assertNotIn("Complete (in real-world evaluation)", text)
        self.assertEqual(text.count("| Working, early testing |"), 6)

    @unittest.skipUnless(node_available(), "node not installed")
    def test_answer_el_hides_well_formed_and_malformed_memoria_lines(self):
        probe = r"""
        const text = [
          "Hello world.",
          "MEMORIA(next): Run tests tomorrow",
          "MEMORIA(bad missing paren",
          "**MEMORIA(decision):** malformed marker",
          "- MEMORIA: stray bullet marker",
          "memoria(evidence): lowercase note",
          "```",
          "MEMORIA(next): keep inside code fence",
          "```",
          "Final sentence.",
        ].join("\n");
        const rendered = [];
        Md = { render(src) { rendered.push(src); return el("div", "md", src); } };
        const node = answerEl(text, false, "k1");
        console.log(JSON.stringify({ rendered: rendered[0] || "", dom: node.textContent || "" }));
        """
        out = run_ui_v2_probe(probe, language="en")
        body = out["rendered"]
        self.assertIn("Hello world.", body)
        self.assertIn("Final sentence.", body)
        self.assertIn("MEMORIA(next): keep inside code fence", body)
        for hidden in (
            "Run tests tomorrow",
            "bad missing paren",
            "malformed marker",
            "stray bullet marker",
            "lowercase note",
        ):
            self.assertNotIn(hidden, body)


if __name__ == "__main__":
    unittest.main()
