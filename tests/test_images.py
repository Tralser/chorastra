"""Tests for image support. Synthetic images generated locally; no real service receives anything."""
import json
import os
import struct
import subprocess
import sys
import tempfile
import unittest
import zlib
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from support_env import LOCAL_MODELS, config_with_local_models

from chorastra import adapters as ad  # noqa: E402
from chorastra import httpcall, messages  # noqa: E402
from chorastra.images import load_images, prompt_note, read_image, sniff  # noqa: E402
from chorastra.policy import DEFAULT_CONFIG, PolicyError, admit  # noqa: E402
from chorastra.runner import run_task  # noqa: E402
from chorastra.store import Store  # noqa: E402


def synthetic_png(w=64, h=32, left=(220, 30, 30), right=(30, 60, 220)) -> bytes:
    """Dependency-free RGB PNG: left half one color, right half another."""
    row = bytes(left) * (w // 2) + bytes(right) * (w - w // 2)
    raw = b"".join(b"\x00" + row for _ in range(h))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name)
        self.png = self.home / "sintetica.png"
        self.png.write_bytes(synthetic_png())

    def tearDown(self):
        self.tmp.cleanup()

    def cfg(self):
        return json.loads(json.dumps(config_with_local_models(DEFAULT_CONFIG)))


class TestValidation(Base):
    def test_type_is_detected_by_content_not_extension(self):
        self.assertEqual(sniff(self.png.read_bytes()), "image/png")
        self.assertEqual(sniff(b"\xff\xd8\xff\xe0rest"), "image/jpeg")
        self.assertEqual(sniff(b"RIFF\x00\x00\x00\x00WEBPVP8 "), "image/webp")
        fake = self.home / "falsa.png"
        fake.write_bytes(b"GIF89a....")
        with self.assertRaisesRegex(PolicyError, "PNG, JPEG (ni|or) WebP"):
            load_images([str(fake)])

    def test_size_count_duplicates_and_protected_paths(self):
        with self.assertRaisesRegex(PolicyError, "(máximo por imagen|maximum per image)"):
            load_images([str(self.png)], max_bytes=10)
        others = []
        for i in range(3):
            p = self.home / f"o{i}.png"
            p.write_bytes(synthetic_png(left=(i, i, i)))
            others.append(str(p))
        with self.assertRaisesRegex(PolicyError, "(Máximo|No more than) 2"):
            load_images(others, max_count=2)
        with self.assertRaisesRegex(PolicyError, "repetida|twice"):
            load_images([str(self.png), str(self.png)])
        d = self.home / "Windows" / "System32"
        d.mkdir(parents=True)
        (d / "x.png").write_bytes(synthetic_png())
        with self.assertRaisesRegex(PolicyError, "protegida|Protected"):
            load_images([str(d / "x.png")])

    def test_refs_keep_hash_not_content_and_detect_changes(self):
        (ref,) = load_images([str(self.png)])
        self.assertEqual(set(ref), {"path", "name", "mime", "bytes", "sha256_16"})
        self.assertEqual(len(ref["sha256_16"]), 16)
        self.assertEqual(read_image(ref), self.png.read_bytes())
        self.assertIn(ref["sha256_16"], prompt_note([ref]))
        self.png.write_bytes(synthetic_png(left=(0, 0, 0)))
        with self.assertRaisesRegex(ValueError, "(cambió|changed)"):
            read_image(ref)


class TestVisionPolicy(Base):
    def test_vision_attribute_by_adapter(self):
        reg = ad.registry({"local_models": LOCAL_MODELS})
        vision = {n for n, x in reg.items() if x.vision}
        self.assertEqual(vision, {"ollama", "qwen-4b", "claude", "codex"})   # Strata: no vision encoder

    def test_admit_refuses_without_vision_and_keeps_data_rules(self):
        cfg, reg = self.cfg(), ad.registry({"local_models": LOCAL_MODELS})
        admit(cfg, reg["ollama"], "work", images=1)          # local with vision: allows work data
        admit(cfg, reg["gpt-oss"], "work", images=0)
        for name in ("gpt-oss", "agy", "agy-claude"):
            with self.assertRaisesRegex(PolicyError, messages.text("policy_err_no_vision", cfg, provider=name), msg=name):
                admit(cfg, reg[name], "public", images=1)
        cfg["allow_commercial"] = True
        admit(cfg, reg["claude"], "synthetic", images=2)
        with self.assertRaises(PolicyError):                  # 'work' data never goes to commercial providers, with or without images
            admit(cfg, reg["claude"], "work", images=1)

    def test_router_excludes_non_vision_with_reason(self):
        from chorastra.router import route
        cfg = self.cfg()
        reg = {"ciego": ad.Fake("ciego", vision=False), "vidente": ad.Fake("vidente")}
        cfg["providers"].update({n: {"enabled": True, "data": ["public"]} for n in reg})
        store = Store(self.home / "r.db")
        with mock.patch("chorastra.router.local_up", return_value=True):
            chosen, why = route(store, cfg, reg, "public", images=1)
            self.assertEqual([x.name for x in chosen], ["vidente"])
            self.assertIn(f"ciego: {messages.text('policy_err_no_vision', cfg, provider='ciego')}", why)
            no_prov_prefix = messages.text("router_err_no_provider", cfg, reasons="").rstrip(": ")
            with self.assertRaisesRegex(PolicyError, no_prov_prefix):
                route(store, cfg, {"ciego": reg["ciego"]}, "public", images=1)
            chosen, _ = route(store, cfg, reg, "public")         # without images, both are valid
            self.assertEqual(len(chosen), 1)


class TestAdapterPayloads(Base):
    def ref(self):
        return load_images([str(self.png)])

    def test_ollama_and_openai_style_messages(self):
        refs = self.ref()
        spec = ad.registry({"local_models": LOCAL_MODELS})["ollama"].spec("¿Qué ves?", None, images=refs)
        payload = json.loads(spec.stdin)
        self.assertEqual(payload["images"][0]["mime"], "image/png")
        msg = httpcall.user_message(payload)
        self.assertEqual(msg["content"], "¿Qué ves?")
        self.assertEqual(len(msg["images"]), 1)
        payload["style"] = "openai"
        parts = httpcall.user_message(payload)["content"]
        self.assertEqual([p["type"] for p in parts], ["image_url", "text"])
        self.assertTrue(parts[0]["image_url"]["url"].startswith("data:image/png;base64,"))
        plain = json.loads(ad.registry({"local_models": LOCAL_MODELS})["ollama"].spec("hola", None).stdin)
        self.assertEqual(httpcall.user_message(plain), {"role": "user", "content": "hola"})

    def test_claude_sends_stream_json_user_event_only_with_images(self):
        refs = self.ref()
        with mock.patch.object(ad, "native_exe", lambda n: n):
            plain = ad.Claude().spec("hola", "sonnet")
            spec = ad.Claude().spec("¿Qué ves?", "sonnet", images=refs)
        self.assertNotIn("--input-format", plain.argv)
        self.assertEqual(plain.stdin, "hola")
        i = spec.argv.index("--input-format")
        self.assertEqual(spec.argv[i + 1], "stream-json")
        self.assertIn("--tools", spec.argv)                     # still without tools
        ev = json.loads(spec.stdin)
        self.assertEqual(ev["type"], "user")
        blocks = ev["message"]["content"]
        self.assertEqual([b["type"] for b in blocks], ["image", "text"])
        self.assertEqual(blocks[0]["source"]["media_type"], "image/png")
        self.assertEqual(blocks[1]["text"], "¿Qué ves?")

    def test_codex_passes_paths_and_refuses_images_on_resume(self):
        refs = self.ref()
        with mock.patch.object(ad, "native_exe", lambda n: n):
            argv = ad.Codex().spec("x", None, images=refs).argv
            self.assertEqual(argv[-3:], ["-i", refs[0]["path"], "-"])
            with self.assertRaisesRegex(ValueError, "(reanudar|resumes)"):
                ad.Codex().spec("x", None, resume="thread-1", images=refs)


class TestRunnerAndCli(Base):
    def run_one(self, adapter, refs):
        store = Store(self.home / "s.db")
        tid, aids = store.create_task("ask", "p", [{"provider": adapter.name, "simulated": True}])
        _, (att,) = run_task(store, tid, [(aids[0], adapter, None)], "hola", self.home / "runs",
                             timeout_s=30, opts={"images": refs, "effort": None})
        return att

    def test_runner_sends_images_and_blocks_blind_or_changed(self):
        refs = load_images([str(self.png)])
        att = self.run_one(ad.Fake("vidente"), refs)
        self.assertEqual(att["status"], "succeeded")
        self.assertIn(f"[1 img {refs[0]['bytes']} B]", att["output"])
        att = self.run_one(ad.Fake("ciego", vision=False), refs)
        self.assertEqual((att["status"], att["error_class"]), ("failed", "admission"))
        self.png.write_bytes(synthetic_png(left=(1, 2, 3)))
        att = self.run_one(ad.Fake("vidente"), refs)
        self.assertEqual((att["status"], att["error_class"]), ("failed", "admission"))
        self.assertRegex(att["error"], "cambió|changed")
        self.assertEqual(self.run_one(ad.Fake("sin"), [])["status"], "succeeded")   # empty list = omitted key

    def cli(self, *args):
        env = {**os.environ, "CHORASTRA_HOME": str(self.home / "cli"), "PYTHONPATH": str(ROOT)}
        return subprocess.run([sys.executable, "-B", "-m", "chorastra", *args], cwd=ROOT, env=env,
                              capture_output=True, text=True, encoding="utf-8")

    def test_cli_records_hash_and_never_stores_image_bytes(self):
        p = self.cli("ask", "describe", "-p", "fake", "--imagen", str(self.png), "--json")
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertIn(messages.text("cli_images_attached", {}, items="sintetica.png image/png"), p.stderr)
        store = Store(self.home / "cli" / "chorastra.db")
        (row,) = store.query("SELECT meta FROM tasks")
        meta = json.loads(row["meta"])
        (ref,) = meta["images"]
        self.assertEqual(ref["path"], str(self.png.resolve()))
        self.assertIn(ref["sha256_16"], meta["prompt"])
        import base64
        blob = (self.home / "cli" / "chorastra.db").read_bytes()
        self.assertNotIn(base64.b64encode(self.png.read_bytes())[:40], blob)
        self.assertNotIn(self.png.read_bytes()[16:48], blob)

    def test_cli_rejects_before_any_call(self):
        home = self.home / "cli"
        home.mkdir(exist_ok=True)
        (home / "config.json").write_text(json.dumps(self.cfg()), encoding="utf-8")
        p = self.cli("ask", "x", "-p", "gpt-oss", "--imagen", str(self.png))
        self.assertNotEqual(p.returncode, 0)
        self.assertIn(messages.text("policy_err_no_vision", self.cfg(), provider="gpt-oss"), p.stderr)
        txt = self.home / "nota.png"
        txt.write_text("no soy imagen", encoding="utf-8")
        p = self.cli("ask", "x", "-p", "fake", "--imagen", str(txt))
        self.assertNotEqual(p.returncode, 0)
        self.assertRegex(p.stderr, "(ni|or) WebP")
        self.assertFalse((self.home / "cli" / "runs").exists())



class TestUiUpload(Base):
    def test_upload_saves_by_hash_and_ask_resolves_it(self):
        import threading
        import urllib.error
        import urllib.request
        from http.server import ThreadingHTTPServer
        from chorastra import ui
        srv = ThreadingHTTPServer(("127.0.0.1", 0), ui.Handler)
        port = srv.server_address[1]
        srv.home, srv.token, srv.children = self.home, "tok-img", []
        srv.allowed_hosts = {f"127.0.0.1:{port}"}
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

        def up(data, token="tok-img"):
            req = urllib.request.Request(f"http://127.0.0.1:{port}/api/image", data=data,
                                         headers={"Content-Type": "image/png", "X-Chorastra-Token": token})
            try:
                with opener.open(req, timeout=10) as r:
                    return r.status, json.loads(r.read())
            except urllib.error.HTTPError as e:
                return e.code, json.loads(e.read())
        try:
            raw = self.png.read_bytes()
            self.assertEqual(up(raw, token="otro")[0], 403)
            self.assertFalse((self.home / "adjuntos").exists())          # without a token nothing is written
            self.assertEqual(up(b"GIF89a no")[0], 400)                    # type detected by content
            code, ref = up(raw)
            self.assertEqual((code, ref["mime"], ref["bytes"]), (200, "image/png", len(raw)))
            saved = self.home / "adjuntos" / (ref["sha256_16"] + ".png")
            self.assertEqual(saved.read_bytes(), raw)
            self.assertEqual(up(raw)[1], ref)                              # idempotent by hash
        finally:
            srv.shutdown()
        argv = ui.ask_argv({"prompt": "¿qué ves?", "providers": ["qwen-4b"], "images": [ref["sha256_16"]]}, self.home)
        i = argv.index("--image")
        self.assertEqual(Path(argv[i + 1]), saved)
        self.assertLess(i, argv.index("--"))
        for bad in (["../../x"], ["0" * 16], "abc", [ref["sha256_16"]] * 5):
            with self.assertRaises(ValueError, msg=bad):
                ui.ask_argv({"prompt": "x", "providers": ["qwen-4b"], "images": bad}, self.home)
        with self.assertRaises(ValueError):                               # cannot resolve without a state directory
            ui.ask_argv({"prompt": "x", "providers": ["qwen-4b"], "images": [ref["sha256_16"]]})


if __name__ == "__main__":
    unittest.main()
