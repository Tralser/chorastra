"""A question with files, mentions or images must reach the models the same from the Rust program and from the engine."""
from __future__ import annotations

import json
import os
import subprocess
import unittest
from pathlib import Path

from chorastra.projects import carpeta
from chorastra.store import Store
from tests.test_rust_ask import LocalServer, Sending
from tests.test_rust_parity import RUST

PNG, JPEG = b"\x89PNG\r\n\x1a\n" + bytes(range(256)), b"\xff\xd8\xff" + b"\x00\xfe" * 40
WEBP = b"RIFF\x10\x00\x00\x00WEBPVP8 end"
TOKEN = "ghp_" + "a1B2" * 9


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestFiles(Sending):
    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls.folder = cls.tmp / "folder"
        cls.repo = cls.folder / "repo"
        cls.tmp = cls.tmp / ".state"                # where the program keeps its data unless it is told otherwise
        for folder in (cls.repo / "src", cls.repo / "taboo", cls.repo / "secrets", cls.tmp):
            folder.mkdir(parents=True)
        cls.texts = {"año.py": "def año():\n    return 1\n\n\nprint(año())\n", "windows.txt": "uno\r\ndos\x0ctres\u2028cuatro\r\n", "empty.txt": "", "last.txt": "no end",
                     "long.txt": "palabra " * 3000, "key.txt": f"token = '{TOKEN}'", ".env": "A=1", "my-token.txt": "x", "taboo.txt": "x"}
        for name, text in cls.texts.items():
            (cls.folder / name).write_bytes(text.encode())
        (cls.folder / "latin.txt").write_bytes("año".encode("latin-1"))
        for name, raw in (("a.png", PNG), ("b.jpg", JPEG), ("same.png", PNG), ("c.webp", WEBP), ("d.gif", b"GIF89a"), ("e.png", PNG + b"!"), ("f.png", PNG + b"?")):
            (cls.folder / name).write_bytes(raw)
        cls.git("init", "-q")
        for name, text in (("src/a.py", "one\ntwo\nthree\n"), ("b.md", "# Title\n"), ("taboo/c.md", "x\n"), ("secrets/d.md", "x\n"), ("crlf.txt", "uno\r\ndos\r\n")):
            (cls.repo / name).write_bytes(text.encode())
        cls.git("add", ".")
        cls.git("commit", "-qm", "start")
        (cls.repo / "src/a.py").write_bytes("one\n2 ñ\nthree\n".encode())
        (cls.repo / "crlf.txt").write_bytes(b"uno\r\n2\r\n")
        cls.clean, cls.leaks, cls.staged = (cls.folder / name for name in ("clean", "leaks", "staged"))
        for repo, text in ((cls.clean, None), (cls.leaks, f"key {TOKEN}\n"), (cls.staged, "new\n")):
            repo.mkdir()
            cls.git("init", "-q", repo=repo)
            (repo / "f.txt").write_text("old\n", encoding="utf-8")
            cls.git("add", ".", repo=repo)
            cls.git("commit", "-qm", "start", repo=repo)
            if text:
                (repo / "f.txt").write_text(text, encoding="utf-8")
        cls.git("add", ".", repo=cls.staged)
        cls.odd = cls.folder / "odd"                # with numbers that are not in the standard, and one value alone
        cls.odd.mkdir()
        cls.git("init", "-q", repo=cls.odd)
        for name, text in (("a.json", "[NaN]"), ("b.json", '{"a": -Infinity, "NaN": "\\"Infinity"}'), ("c.json", "3"), ("d.json", "[-NaN]")):
            (cls.odd / name).write_text(text, encoding="utf-8")
        cls.deep = cls.folder / "deep"              # with something that only the engine can read
        cls.deep.mkdir()
        cls.git("init", "-q", repo=cls.deep)
        (cls.deep / "a.json").write_text("[" * 500 + "]" * 500, encoding="utf-8")
        cls.git("add", ".", repo=cls.deep)
        cls.git("add", ".", repo=cls.odd)

    @classmethod
    def git(cls, *args, repo=None):
        identity = ("-c", "user.name=t", "-c", "user.email=t@example.org", "-c", "core.autocrlf=false", "-c", "commit.gpgsign=false")
        subprocess.run(["git", "-C", str(repo or cls.repo), *identity, *args], check=True, capture_output=True)

    def home(self, *, sees=True, protected=(), attached=None, knowledge=None, **config):
        home = super().home(**config)
        settings = json.loads((home / "config.json").read_text(encoding="utf-8"))
        for model in settings["local_models"]:
            model["vision"] = sees
        (home / "config.json").write_text(json.dumps(settings), encoding="utf-8")
        if protected:
            (home / "protected_paths.json").write_text(json.dumps({"components": protected}), encoding="utf-8")
        for name, text in (attached or {}).items():
            path = home / "adjuntos" / "0123456789abcdef" / name
            path.parent.mkdir(parents=True)
            path.write_text(text, encoding="utf-8")
        for name, text in (knowledge or {}).items():
            path = carpeta(home, "p") / "conocimiento" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
        return home

    def environment(self, home, **env):
        """Git has to be found next to the simulated clients."""
        import shutil
        found = super().environment(home, **env)
        return found | {"PATH": os.pathsep.join([found["PATH"], str(Path(shutil.which("git")).parent)])}

    def ask(self, command, home, args, before=None, **env):
        return super().ask(command, home, [arg.replace("{home}", str(home)) for arg in args], before, **env)

    def case(self, question, *args, provider="claude", files=(), images=(), **more):
        attached = [part for flag, names in (("-f", files), ("--image", images)) for name in names for part in (flag, name if "{" in name else str(self.folder / name))]
        repo = [] if "repo" not in more else ["--repo", str(more.pop("repo"))]
        return {"args": [question, "-p", provider, *attached, *repo, *args], **more}

    REFUSED = {"engine": True, "code": 2}

    def test_files_go_along(self):
        case = self.case
        self.compare([
            case("¿Qué hace?", files=["año.py"]),
            case("hola", files=["año.py:2-5", "windows.txt", "last.txt:1-1"], provider="agy", config={"language": "es"}),
            case("hola", "--effort", "high", files=["windows.txt:2-3"]),
            case("hola", "--json", files=["last.txt"], config={"context_effort": "medium"}),
            case("hola", files=["last.txt"], config={"context_effort": "huge"}, engine=True, code=3),
            case("hola", files=["last.txt"], provider="fake"),
            case("hola", "-p", "mine", files=["last.txt"], local=True),
            case("hola", files=["last.txt"], provider="mine", local=True),
            case("hola", "--exclude", "files", files=["key.txt", "nothing.txt"]),
            case("hola", "--exclude", "archivos", files=["nothing.txt"], provider="agy"),
            case("hola", "--and", "otra", files=["repo/src/a.py"]),
            case("hola", files=["long.txt"]),
            case("hola", files=["{home}/adjuntos/0123456789abcdef/nota.txt"], config={"attached": {"nota.txt": "lo adjunto\n"}}),
        ])

    def test_what_may_not_go_is_explained_by_the_engine(self):
        case, refused = self.case, self.REFUSED
        link = self.folder / "link.txt"
        links = []
        try:
            link.symlink_to(self.folder / "last.txt")
            links = [case("hola", files=["link.txt"])]
        except OSError:
            pass                                    # Windows may ask for a permission to make them
        self.compare([
            *(case("hola", files=[name], **refused) for name in ("nothing.txt", "repo", "empty.txt", "latin.txt", "key.txt", ".env", "my-token.txt", "repo/secrets/d.md",
                                                                 "año.py:0-2", "año.py:3-2", "año.py:1-99", "año.py:2")),
            case("hola", files=["{home}/config.json"], **refused),
            case("hola", files=["{home}/adjuntos/0123456789abcdef/my-token.txt"], config={"attached": {"my-token.txt": "x"}}, **refused),
            case("hola", files=["repo/taboo/c.md"], config={"protected": ["Taboo"]}, **refused),
            case("hola", files=["long.txt"], provider="agy", config={"context_char_budget": 24_000}, **refused),
            case("hola", files=["long.txt"], config={"context_char_budget": 24_000}, **refused),
            case("x" * 9000, files=["long.txt"], provider="agy", **refused),
            *links,
        ])

    def test_mentions_bring_what_they_name(self):
        case, repo = self.case, self.repo
        self.compare([
            case("mira @diff y @file:src/a.py:2-3", repo=repo),
            case("@diff @staged @diff", repo=repo, provider="agy", config={"language": "es"}),
            case("@staged", repo=self.staged),
            case("@diff @staged", repo=self.clean),
            case("correo a@diff (@staged) @file @diff:x", repo=repo),
            case("@file:src\\a.py, @file:./b.md", repo=repo, provider="fake") if os.name == "nt" else case("@file:./b.md", repo=repo, provider="fake"),
            case("@diffs", "--and", "@file:b.md", repo=repo),
            case("hola @file:b.md", files=["last.txt"], repo=repo),
            case("@map", repo=self.clean),
            case("mira @map:src y @map:./src @file:b.md", repo=repo, config={"language": "es"}),
            case("@map", repo=repo, provider="agy", config={"protected": ["taboo"]}),
            case("@map", repo=self.odd),
            case("@map", repo=self.deep, engine=True),
            case("@diff", "--exclude", "files", repo=self.leaks),
            case("@file:taboo/c.md", repo=repo),
        ])

    def test_a_mention_never_leaves_the_project(self):
        case, repo, refused = self.case, self.repo, self.REFUSED
        self.compare([
            *(case(question, repo=repo, **refused) for question in ("@file:../last.txt", "@file:nothing", "@file:src", "@file:.git/config", "@file:secrets/d.md", "@file:src/a.py:2-9",
                                                                    "@file:/etc/passwd", "@file:C:/x", "@map:nothing", "@map:../folder", "@map:b.md", "@map:.")),
            case("@diff", repo=self.leaks, **refused),
            case("@diff", repo=self.folder / "nowhere", **refused),
            case("@file:b.md", repo=repo, config={"protected": ["repo"]}, **refused),
            case("@file:taboo/c.md", repo=repo, config={"protected": ["taboo"]}, **refused),
            case("@map:taboo", repo=repo, config={"protected": ["taboo"]}, **refused),
            case("@diff", repo=repo, config={"context_char_budget": 100}, **refused),
            case("@file:b.md", files=["last.txt"], repo=repo, config={"context_char_budget": 100}, **refused),
        ])

    def test_images_go_along(self):
        case = self.case
        LocalServer.asked.clear()
        self.compare([
            case("¿Qué se ve?", images=["a.png"]),
            case("hola", "--imagen", str(self.folder / "c.webp"), images=["b.jpg"], files=["last.txt"], config={"language": "es"}),
            case("hola", images=["a.png", "b.jpg", "c.webp", "e.png"], provider="fake"),
            case("hola", images=["a.png", "b.jpg"], provider="mine", local=True),
            case("hola", images=["c.webp"], provider="other", local=True),
        ])
        asked = sorted(json.dumps(each) for each in LocalServer.asked)
        self.assertEqual((len(asked), asked[::2]), (4, asked[1::2]))
        self.assertTrue(all("base64," in each or '"images"' in each for each in asked), asked)

    def test_images_that_cannot_go_are_explained_by_the_engine(self):
        case, refused = self.case, self.REFUSED
        self.compare([
            *(case("hola", images=names, **refused) for names in (["d.gif"], ["nothing.png"], ["a.png", "same.png"], ["a.png", "b.jpg", "c.webp", "e.png", "f.png"], ["repo"])),
            case("hola", images=["a.png"], provider="agy", **refused),
            case("hola", "-p", "agy", images=["a.png"], **refused),
            case("hola", images=["a.png"], provider="mine", config={"sees": False}, **refused),
            case("hola", images=["a.png"], config={"image_max_bytes": 100}, **refused),
            case("hola", images=["a.png"], config={"protected": ["folder"]}, **refused),
        ])

    def test_the_automatic_choice_counts_them(self):
        case = self.case
        plans = {"auto_commercial": True}
        self.compare([
            case("hola", images=["a.png"], provider="auto", local=True),
            case("hola", images=["a.png"], provider="auto", config={"sees": False, **plans}),
            case("hola", images=["a.png"], provider="auto", config={"sees": False}, **self.REFUSED),
            case("hola @file:b.md", files=["long.txt"], repo=self.repo, provider="auto", config=plans),
            case("hola @diff", "--prefer", "commercial", files=["long.txt", "año.py"], repo=self.repo, provider="auto", config=plans),
        ])

    def test_a_chat_can_have_files(self):
        case, chat = self.case, ("--session", "s", "--project", "p")
        known = {"knowledge": {"colores.md": "# Colores\n\nEl color del barco pequeño es verde oscuro.\n"}}
        scoped = {"knowledge": {"colores.md": "<!-- scope: *.py -->\nEl color del barco pequeño es verde oscuro.\n"}}

        def before(home):
            with Store(home / "chorastra.db").tx() as c:
                c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES('T-chat','ask','antes','completed',1,1,?)",
                          (json.dumps({"project": "p", "session": "s", "data": "personal"}),))
                c.execute("INSERT INTO attempts(id,task_id,provider,status,prompt_chars,started_at,ended_at,output) VALUES('A-old-chat','T-chat','claude','succeeded',4,1,2,'sí')")
        question = "¿De qué color es el barco pequeño?"
        self.compare([
            case(question, *chat, files=["año.py"], images=["a.png"], config=known, before=before),
            case(question + " @file:b.md", *chat, "--memory", "p", repo=self.repo, provider="agy", config=known, before=before),
            case(question, *chat, files=["año.py"], config=scoped, engine=True),
            case(question, *chat, files=["last.txt"], config=scoped, engine=True),
            case(question, *chat, "--exclude", "files", files=["last.txt"], config=scoped, engine=True),
            case(question, *chat, config=scoped),
            case(question + " @diff", *chat, repo=self.repo, config=scoped),
        ])


if __name__ == "__main__":
    unittest.main()
