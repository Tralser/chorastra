import json
import shutil
import subprocess
import unittest
from pathlib import Path


UI_MD_PATH = Path(__file__).resolve().parent.parent / "chorastra" / "ui_md.js"

NODE_SCRIPT = (
    'const fs = require("fs");'
    'const vm = require("vm");'
    f'vm.runInThisContext(fs.readFileSync({json.dumps(str(UI_MD_PATH))}, "utf8"));'
    'const chunks = [];'
    'process.stdin.on("data", (c) => chunks.push(c));'
    'process.stdin.on("end", () => {'
    '  const cases = JSON.parse(Buffer.concat(chunks).toString("utf8"));'
    '  const start = process.cpuUsage();'
    '  const parsed = cases.map((text) => globalThis.Md.parse(text));'
    '  const cpu = process.cpuUsage(start);'
    '  process.stdout.write(JSON.stringify({parsed, parseSeconds: (cpu.user + cpu.system) / 1e6}));'
    '});'
)


class TestUiMd(unittest.TestCase):
    def _run_parse(self, cases, *, cpu_budget=None):
        node = shutil.which("node")
        if not node:
            self.skipTest("node no disponible en PATH")
        proc = subprocess.run(
            [node, "-e", NODE_SCRIPT],
            input=json.dumps(cases),
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=30,
        )
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        result = json.loads(proc.stdout)
        if cpu_budget is not None:
            seconds = result["parseSeconds"]
            self.assertLess(seconds, cpu_budget, f"Markdown parsing used {seconds:.3f} CPU seconds")
        return result["parsed"]

    def test_encabezados_y_parrafos(self):
        cases = [
            "# h1\n## h2\n###### h6\n#sin_espacio",
            "linea uno\nlinea dos\n\nsegundo parrafo",
            "salto  \ndos espacios\n\nsalto\\\nbarra",
        ]
        res = self._run_parse(cases)

        with self.subTest("encabezados"):
            self.assertEqual(
                res[0],
                [
                    {"t": "h", "level": 1, "inl": [{"t": "text", "v": "h1"}]},
                    {"t": "h", "level": 2, "inl": [{"t": "text", "v": "h2"}]},
                    {"t": "h", "level": 6, "inl": [{"t": "text", "v": "h6"}]},
                    {"t": "p", "inl": [{"t": "text", "v": "#sin_espacio"}]},
                ],
            )

        with self.subTest("parrafo_multilinea"):
            self.assertEqual(
                res[1],
                [
                    {"t": "p", "inl": [{"t": "text", "v": "linea uno linea dos"}]},
                    {"t": "p", "inl": [{"t": "text", "v": "segundo parrafo"}]},
                ],
            )

        with self.subTest("saltos_duros"):
            self.assertEqual(
                res[2],
                [
                    {
                        "t": "p",
                        "inl": [
                            {"t": "text", "v": "salto"},
                            {"t": "br"},
                            {"t": "text", "v": "dos espacios"},
                        ],
                    },
                    {
                        "t": "p",
                        "inl": [
                            {"t": "text", "v": "salto"},
                            {"t": "br"},
                            {"t": "text", "v": "barra"},
                        ],
                    },
                ],
            )

    def test_bloques_codigo_y_streaming(self):
        cases = [
            "```py\nx = 1\n```\n\n```\nsin lang\n```",
            "~~~js\nconst a = 1;\n~~~",
            "```c++<evil>\ncode\n```",
            "```py\ndef f():\n    return 42",
            "~~~~\nstreaming sin cierre",
        ]
        res = self._run_parse(cases)

        with self.subTest("con_y_sin_lenguaje"):
            self.assertEqual(
                res[0],
                [
                    {"t": "code", "lang": "py", "text": "x = 1"},
                    {"t": "code", "lang": "", "text": "sin lang"},
                ],
            )

        with self.subTest("valla_virgulilla"):
            self.assertEqual(res[1], [{"t": "code", "lang": "js", "text": "const a = 1;"}])

        with self.subTest("lenguaje_invalido"):
            self.assertEqual(res[2], [{"t": "code", "lang": "", "text": "code"}])

        with self.subTest("codigo_sin_cierre_streaming"):
            self.assertEqual(
                res[3],
                [{"t": "code", "lang": "py", "text": "def f():\n    return 42"}],
            )
            self.assertEqual(
                res[4],
                [{"t": "code", "lang": "", "text": "streaming sin cierre"}],
            )

    def test_listas_casillas_citas_hr_y_limite(self):
        deep_ul = "\n".join("  " * lvl + f"- n{lvl + 1}" for lvl in range(10))
        deep_q = "> " * 10 + "profundo"
        cases = [
            "- padre\n  - hijo\n    * nieto\n- hermano",
            "3. tres\n4. cuatro\n\n5) cinco",
            "- [ ] pendiente\n- [x] hecho\n- [X] tambien",
            "> nivel 1\n> > nivel 2",
            "---\n\n****\n\n___",
            deep_ul,
            deep_q,
        ]
        res = self._run_parse(cases)

        with self.subTest("lista_anidada"):
            self.assertEqual(
                res[0],
                [
                    {
                        "t": "ul",
                        "items": [
                            [
                                {"t": "p", "inl": [{"t": "text", "v": "padre"}]},
                                {
                                    "t": "ul",
                                    "items": [
                                        [
                                            {"t": "p", "inl": [{"t": "text", "v": "hijo"}]},
                                            {
                                                "t": "ul",
                                                "items": [
                                                    [{"t": "p", "inl": [{"t": "text", "v": "nieto"}]}]
                                                ],
                                            },
                                        ]
                                    ],
                                },
                            ],
                            [{"t": "p", "inl": [{"t": "text", "v": "hermano"}]}],
                        ],
                    }
                ],
            )

        with self.subTest("numerada_con_start"):
            self.assertEqual(res[1][0]["t"], "ol")
            self.assertEqual(res[1][0]["start"], 3)
            self.assertEqual(len(res[1][0]["items"]), 2)
            self.assertEqual(res[1][1]["t"], "ol")
            self.assertEqual(res[1][1]["start"], 5)

        with self.subTest("casillas"):
            self.assertEqual(
                res[2],
                [
                    {
                        "t": "ul",
                        "items": [
                            {
                                "check": False,
                                "blocks": [{"t": "p", "inl": [{"t": "text", "v": "pendiente"}]}],
                            },
                            {
                                "check": True,
                                "blocks": [{"t": "p", "inl": [{"t": "text", "v": "hecho"}]}],
                            },
                            {
                                "check": True,
                                "blocks": [{"t": "p", "inl": [{"t": "text", "v": "tambien"}]}],
                            },
                        ],
                    }
                ],
            )

        with self.subTest("citas"):
            self.assertEqual(
                res[3],
                [
                    {
                        "t": "quote",
                        "blocks": [
                            {"t": "p", "inl": [{"t": "text", "v": "nivel 1"}]},
                            {
                                "t": "quote",
                                "blocks": [{"t": "p", "inl": [{"t": "text", "v": "nivel 2"}]}],
                            },
                        ],
                    }
                ],
            )

        with self.subTest("hr"):
            self.assertEqual(res[4], [{"t": "hr"}, {"t": "hr"}, {"t": "hr"}])

        with self.subTest("limite_anidacion_8"):
            def depth_of(b):
                if b["t"] == "ul":
                    it = b["items"][0]
                    blks = it["blocks"] if isinstance(it, dict) else it
                    return 1 + max((depth_of(x) for x in blks), default=0)
                if b["t"] == "quote":
                    return 1 + max((depth_of(x) for x in b["blocks"]), default=0)
                return 0

            self.assertEqual(depth_of(res[5][0]), 8)
            self.assertEqual(depth_of(res[6][0]), 8)

    def test_tabla_gfm(self):
        md = "| Col \\| A | Col B | Col C |\n|:---|:---:|---:|\n| x \\| y | **n** | `c|d` |"
        res = self._run_parse([md])[0]
        self.assertEqual(
            res,
            [
                {
                    "t": "table",
                    "head": [
                        [{"t": "text", "v": "Col | A"}],
                        [{"t": "text", "v": "Col B"}],
                        [{"t": "text", "v": "Col C"}],
                    ],
                    "align": ["left", "center", "right"],
                    "rows": [
                        [
                            [{"t": "text", "v": "x | y"}],
                            [{"t": "b", "c": [{"t": "text", "v": "n"}]}],
                            [{"t": "code", "v": "c|d"}],
                        ]
                    ],
                }
            ],
        )

    def test_inline_enlaces_imagenes_y_escapes(self):
        cases = [
            "**n** *c* __n2__ _c2_ ~~t~~ `cod` `` `x` ``",
            "snake_case_name y otro_ejemplo",
            "[ok](https://example.com/a(b)) y [m](  MAILTO:a@b.com  )",
            "[bad1](javascript:alert(1)) [bad2](data:text/html,hi) [rel](/ruta)",
            "ver https://example.com/ruta?a=1&b=2.",
            "![alt imagen](https://example.com/x.png)",
            r"\*literal\* \[no\] \`no\`",
        ]
        res = self._run_parse(cases)

        with self.subTest("inline_mezclado"):
            self.assertEqual(
                res[0][0]["inl"],
                [
                    {"t": "b", "c": [{"t": "text", "v": "n"}]},
                    {"t": "text", "v": " "},
                    {"t": "i", "c": [{"t": "text", "v": "c"}]},
                    {"t": "text", "v": " "},
                    {"t": "b", "c": [{"t": "text", "v": "n2"}]},
                    {"t": "text", "v": " "},
                    {"t": "i", "c": [{"t": "text", "v": "c2"}]},
                    {"t": "text", "v": " "},
                    {"t": "s", "c": [{"t": "text", "v": "t"}]},
                    {"t": "text", "v": " "},
                    {"t": "code", "v": "cod"},
                    {"t": "text", "v": " "},
                    {"t": "code", "v": "`x`"},
                ],
            )

        with self.subTest("snake_case"):
            self.assertEqual(
                res[1],
                [{"t": "p", "inl": [{"t": "text", "v": "snake_case_name y otro_ejemplo"}]}],
            )

        with self.subTest("enlaces_permitidos"):
            self.assertEqual(
                res[2][0]["inl"],
                [
                    {
                        "t": "a",
                        "href": "https://example.com/a(b)",
                        "c": [{"t": "text", "v": "ok"}],
                    },
                    {"t": "text", "v": " y "},
                    {
                        "t": "a",
                        "href": "MAILTO:a@b.com",
                        "c": [{"t": "text", "v": "m"}],
                    },
                ],
            )

        with self.subTest("enlaces_rechazados"):
            self.assertEqual(
                res[3],
                [{"t": "p", "inl": [{"t": "text", "v": "bad1 bad2 rel"}]}],
            )

        with self.subTest("url_suelta"):
            self.assertEqual(
                res[4][0]["inl"],
                [
                    {"t": "text", "v": "ver "},
                    {
                        "t": "a",
                        "href": "https://example.com/ruta?a=1&b=2",
                        "c": [{"t": "text", "v": "https://example.com/ruta?a=1&b=2"}],
                    },
                    {"t": "text", "v": "."},
                ],
            )

        with self.subTest("imagen_a_texto"):
            self.assertEqual(
                res[5],
                [{"t": "p", "inl": [{"t": "text", "v": "alt imagen"}]}],
            )

        with self.subTest("escapes"):
            self.assertEqual(
                res[6],
                [{"t": "p", "inl": [{"t": "text", "v": "*literal* [no] `no`"}]}],
            )

    def test_edits_of_local_agents_read_as_a_diff(self):
        edit = "slug.py\n<<<<<<< SEARCH\ndef a():\n    return 1\n=======\ndef a():\n    return 2\n>>>>>>> REPLACE\n\nDone."
        self.assertEqual(self._run_parse([edit]), [[
            {"t": "p", "inl": [{"t": "text", "v": "slug.py"}]},
            {"t": "code", "lang": "diff", "text": "  def a():\n-     return 1\n+     return 2"},
            {"t": "p", "inl": [{"t": "text", "v": "Done."}]}]])

    def test_rendimiento_200kb(self):
        texto = "*_" * 100000
        # Measure parser work independently of Node startup and pipe I/O on shared runners.
        res = self._run_parse([texto], cpu_budget=2.0)
        self.assertEqual(len(res), 1)
        self.assertEqual(res[0][0]["t"], "p")


if __name__ == "__main__":
    unittest.main()
