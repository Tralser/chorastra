from pathlib import Path
import sys, tempfile, unittest
ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from unittest.mock import patch
from chorastra import messages

from chorastra.tools import (
    COSTO_FIJO,
    auditar,
    aviso,
    es_irreversible,
    flags,
    gh_argv,
)
from chorastra.policy import PolicyError


class TestHerramientas(unittest.TestCase):
    def test_flags_claude_por_defecto(self) -> None:
        esperado = ["--tools", "", "--strict-mcp-config"]
        self.assertEqual(flags("claude", None), esperado)
        self.assertEqual(flags("claude", []), esperado)

    def test_flags_claude_con_web(self) -> None:
        self.assertEqual(
            flags("claude", ["web"]),
            [
                "--tools",
                "WebSearch,WebFetch",
                "--allowedTools",
                "WebSearch,WebFetch",
                "--strict-mcp-config",
            ],
        )

    def test_flags_claude_con_mcp_existente(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            cfg = Path(tmpdir) / "mcp.json"
            cfg.write_text("{invalid json no se lee", encoding="utf-8")
            self.assertEqual(
                flags("claude", [f"mcp:{cfg}"]),
                ["--tools", "", "--strict-mcp-config", "--mcp-config", str(cfg.resolve())],
            )
            self.assertEqual(
                flags("claude", ["web", f"mcp:{cfg}"]),
                [
                    "--tools",
                    "WebSearch,WebFetch",
                    "--allowedTools",
                    "WebSearch,WebFetch",
                    "--strict-mcp-config",
                    "--mcp-config",
                    str(cfg.resolve()),
                ],
            )

    def test_flags_claude_mcp_inexistente_o_no_json(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            inexistente = Path(tmpdir) / "no_existe.json"
            with self.assertRaises(PolicyError):
                flags("claude", [f"mcp:{inexistente}"])

            no_json = Path(tmpdir) / "mcp.txt"
            no_json.write_text("{}", encoding="utf-8")
            with self.assertRaises(PolicyError):
                flags("claude", [f"mcp:{no_json}"])

    def test_flags_codex_por_defecto_y_web(self) -> None:
        self.assertEqual(flags("codex", None), ["-c", 'web_search="disabled"'])
        self.assertEqual(flags("codex", []), ["-c", 'web_search="disabled"'])
        self.assertEqual(flags("codex", ["web"]), ["-c", 'web_search="live"'])

    def test_flags_codex_rechaza_mcp(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            cfg = Path(tmpdir) / "mcp.json"
            cfg.write_text("{}", encoding="utf-8")
            with self.assertRaises(PolicyError):
                flags("codex", [f"mcp:{cfg}"])

    def test_flags_otros_proveedores_agy_y_ollama(self) -> None:
        self.assertEqual(flags("agy", None), [])
        self.assertEqual(flags("ollama", []), [])
        for prov in ("agy", "ollama"):
            with self.assertRaises(PolicyError) as ctx:
                flags(prov, ["web"])
            self.assertIn(messages.text("err_tools_provider", provider=prov), str(ctx.exception))

    def test_flags_nombres_desconocidos_repetidos_y_tipo_invalido(self) -> None:
        with self.assertRaises(PolicyError):
            flags("claude", ["bash"])
        with self.assertRaises(PolicyError):
            flags("claude", ["web", "web"])
        with self.assertRaises(PolicyError):
            flags("claude", "web")  # type: ignore[arg-type]
        with self.assertRaises(PolicyError):
            flags("claude", [123])  # type: ignore[list-item]

        with tempfile.TemporaryDirectory() as tmpdir:
            cfg1 = Path(tmpdir) / "a.json"
            cfg2 = Path(tmpdir) / "b.json"
            cfg1.write_text("{}", encoding="utf-8")
            cfg2.write_text("{}", encoding="utf-8")
            with self.assertRaises(PolicyError):
                flags("claude", [f"mcp:{cfg1}", f"mcp:{cfg2}"])

    def test_auditar_claude_limpio(self) -> None:
        self.assertEqual(auditar(flags("claude", None), "claude", None), [])
        self.assertEqual(auditar(flags("claude", ["web"]), "claude", ["web"]), [])
        with tempfile.TemporaryDirectory() as tmpdir:
            cfg = Path(tmpdir) / "mcp.json"
            cfg.write_text("{}", encoding="utf-8")
            argv = flags("claude", [f"mcp:{cfg}"])
            self.assertEqual(auditar(argv, "claude", [f"mcp:{cfg}"]), [])

    def test_auditar_claude_infracciones(self) -> None:
        self.assertTrue(auditar(["--strict-mcp-config"], "claude", None))
        self.assertTrue(auditar(["--tools", "Bash", "--strict-mcp-config"], "claude", None))
        self.assertTrue(auditar(["--tools", "", "--strict-mcp-config"], "claude", ["web"]))
        self.assertTrue(
            auditar(
                ["--tools", "", "--strict-mcp-config", "--mcp-config", "x.json"],
                "claude",
                None,
            )
        )
        self.assertTrue(auditar(["--tools", ""], "claude", None))
        self.assertTrue(
            auditar(
                ["--tools", "", "--strict-mcp-config", "--dangerously-skip-permissions"],
                "claude",
                None,
            )
        )

    def test_auditar_codex_limpio(self) -> None:
        self.assertEqual(auditar(flags("codex", None), "codex", None), [])
        self.assertEqual(auditar(flags("codex", ["web"]), "codex", ["web"]), [])
        self.assertEqual(
            auditar(["-s", "read-only", "-c", 'web_search="disabled"'], "codex", None),
            [],
        )

    def test_auditar_codex_infracciones(self) -> None:
        self.assertTrue(auditar([], "codex", None))
        self.assertTrue(auditar(["-c", 'web_search="live"'], "codex", None))
        self.assertTrue(
            auditar(["-c", 'web_search="disabled"', "--search"], "codex", None)
        )
        self.assertTrue(
            auditar(["-c", 'web_search="disabled"', "-s", "workspace-write"], "codex", None)
        )
        self.assertTrue(
            auditar(["-c", 'web_search="disabled"', "-s"], "codex", None)
        )

    def test_aviso_vacio_y_sin_medir(self) -> None:
        self.assertEqual(aviso("claude", None), "")
        self.assertEqual(aviso("claude", []), "")
        msg = aviso("claude", ["web"])
        self.assertEqual(msg, messages.text("tools_cost_unknown", tool="web", provider="claude"))

    def test_aviso_medido(self) -> None:
        with patch.dict(COSTO_FIJO["claude"], {"web": 1234}):
            self.assertEqual(
                aviso("claude", ["web"]),
                messages.text("tools_cost", tool="web", provider="claude", tokens=1234),
            )

    def test_gh_argv_lectura(self) -> None:
        for args in (
            ["pr", "list", "--state", "open"],
            ["pr", "view", "42"],
            ["pr", "checks", "42"],
            ["pr", "diff", "42"],
            ["issue", "list"],
            ["issue", "view", "7"],
            ["run", "list"],
            ["run", "view", "99"],
            ["repo", "view"],
        ):
            self.assertEqual(gh_argv(args, False), ["gh", *args])

    def test_gh_argv_irreversible_sin_si_y_con_si(self) -> None:
        for args in (
            ["pr", "create", "--title", "x"],
            ["pr", "merge", "1"],
            ["pr", "comment", "1", "--body", "ok"],
            ["pr", "close", "1"],
            ["pr", "edit", "1"],
            ["issue", "create"],
            ["issue", "comment", "1"],
            ["issue", "close", "1"],
            ["issue", "edit", "1"],
            ["run", "rerun", "10"],
            ["run", "cancel", "10"],
        ):
            with self.assertRaises(PolicyError) as ctx:
                gh_argv(args, False)
            self.assertEqual(str(ctx.exception), messages.text("err_gh_irreversible", group=args[0], command=args[1]))
            self.assertEqual(gh_argv(args, True), ["gh", *args])

    def test_gh_argv_prohibidos_y_web(self) -> None:
        for args in (
            ["api", "repos/o/r"],
            ["auth", "status"],
            ["secret", "list"],
            ["repo", "delete", "o/r"],
            ["pr", "view", "--web"],
            ["pr", "create", "--web"],
        ):
            with self.assertRaises(PolicyError):
                gh_argv(args, True)

    def test_es_irreversible(self) -> None:
        self.assertTrue(es_irreversible(["pr", "merge", "1"]))
        self.assertTrue(es_irreversible(["run", "cancel", "5"]))
        self.assertFalse(es_irreversible(["pr", "view", "1"]))
        self.assertFalse(es_irreversible(["api", "user"]))
        self.assertFalse(es_irreversible(["solo"]))


if __name__ == "__main__":
    unittest.main()
