from pathlib import Path
import sys, tempfile, unittest
ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from unittest.mock import patch
from chorastra import messages

from chorastra.tools import (
    COSTO_FIJO,
    aviso,
    flags,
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


if __name__ == "__main__":
    unittest.main()
