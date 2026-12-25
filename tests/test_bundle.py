"""Tests for sanitized full-project export/import bundles (CLI + web endpoints + security filters)."""
from __future__ import annotations

import contextlib
import io
import json
import os
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path
from unittest.mock import patch

from chorastra import bundle, cli, brief, provider_setup, projects, term, ui
from chorastra.policy import DEFAULT_CONFIG, PolicyError, load_config
from chorastra.store import Store


def _seed_project(home: Path, store: Store, project: str = "demo", fake_user_home: Path | None = None):
    uh = str(fake_user_home or Path("/home/exampleuser"))
    fake_gh = "ghp_" + "A" * 34
    fake_sk = "sk-" + "b" * 26
    fake_aws = "AKIA" + "1234567890ABCDEF"

    brief.guardar(home, project, f"## Objetivo\nBuild feature from {uh}/work.\n\n## Reglas\nNever leak {fake_sk}.\n")
    projects.guardar_instrucciones(home, project, f"Keep code clean under {uh}/repo.\nToken: {fake_gh}")

    # Clean knowledge file (with personal path) + secret knowledge file (must be excluded)
    k_dir = projects.carpeta(home, project) / "conocimiento"
    k_dir.mkdir(parents=True, exist_ok=True)
    (k_dir / "architecture.md").write_text(f"Docs live at {uh}/docs/arch.md\n", encoding="utf-8")
    (k_dir / "leaked.md").write_text(f"aws_key = {fake_aws}\n", encoding="utf-8")
    (k_dir / "secret_tokens.txt").write_text("dummy\n", encoding="utf-8")

    # Active note (included) + closed note (excluded)
    store.add_note("decision", f"Use stdlib only; docs at {uh}/notes", project=project)
    closed_id = store.add_note("next", "Old completed item", project=project)
    store.close_note(closed_id)

    # Chat session with turn + attempt + title + pin
    now = time.time() - 60
    projects.renombrar(store, project, "2026-12-18 09:00", f"Design chat ({uh})")
    projects.fijar(store, project, "2026-12-18 09:00", True)
    tid, aids = store.create_task(
        "ask",
        f"Explain module at {uh}/app.py using {fake_sk}",
        [{"provider": "claude", "model": "sonnet", "simulated": False, "prompt_sha": "abc", "prompt_chars": 80}],
        meta={"data": "personal", "project": project, "session": "2026-12-18 09:00", "verdict": "aceptada", "verdict_by": "humano"},
    )
    with store.tx() as c:
        c.execute(
            "UPDATE attempts SET status='succeeded', started_at=?, ended_at=?, duration_s=1.2, usage=?, output=? WHERE id=?",
            (now, now + 1.2, json.dumps({"input_total": 3100, "output": 90, "raw": {"secret": fake_gh}}),
             f"Module at {uh}/app.py looks good (never print {fake_gh}).", aids[0]),
        )
        c.execute("UPDATE tasks SET status='completed', created_at=?, updated_at=? WHERE id=?", (now, now + 1.2, tid))
    return {"gh": fake_gh, "sk": fake_sk, "aws": fake_aws, "uh": uh}


def _run_cli(home: Path, argv: list[str]) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with (
        patch.dict(os.environ, {"CHORASTRA_HOME": str(home), "NO_COLOR": "1"}),
        contextlib.redirect_stdout(out),
        contextlib.redirect_stderr(err),
    ):
        rc = cli.main(["--plain", *argv])
    return rc, out.getvalue(), err.getvalue()


class TestProjectBundle(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.src_home = Path(self.tmp.name) / "src_home"
        self.dst_home = Path(self.tmp.name) / "dst_home"
        self.src_home.mkdir()
        self.dst_home.mkdir()
        provider_setup.configure_language(self.src_home, "en")
        provider_setup.configure_language(self.dst_home, "en")
        self.src_store = Store(self.src_home / "chorastra.db")
        self.dst_store = Store(self.dst_home / "chorastra.db")
        self.fake_user_home = Path("C:/Users/ExampleProfile" if os.name == "nt" else "/home/exampleprofile")
        self.secrets = _seed_project(self.src_home, self.src_store, "demo", self.fake_user_home)

    def tearDown(self):
        self.tmp.cleanup()

    def test_export_scrubs_all_secrets_tokens_and_personal_paths(self):
        preview, raw_zip = bundle.build_bundle_bytes(
            self.src_home, self.src_store, "demo", cfg=load_config(self.src_home), user_home=self.fake_user_home
        )
        self.assertTrue(preview["brief"]["present"])
        self.assertTrue(preview["instructions"]["present"])
        self.assertEqual([k["name"] for k in preview["knowledge"]], ["architecture.md"])
        excl_names = {x["name"] for x in preview["excluded_knowledge"]}
        self.assertEqual(excl_names, {"leaked.md", "secret_tokens.txt"})
        self.assertEqual(preview["notes"]["count"], 1)
        self.assertEqual(preview["chats"]["sessions"], 1)
        self.assertEqual(preview["chats"]["turns"], 1)
        self.assertGreater(preview["redactions"]["secrets"], 0)
        self.assertGreater(preview["redactions"]["paths"], 0)

        # Inspect every single file inside the ZIP: zero leaked secrets, paths, or config.json
        with zipfile.ZipFile(io.BytesIO(raw_zip), "r") as zf:
            names = set(zf.namelist())
            self.assertIn("manifest.json", names)
            self.assertIn("brief.md", names)
            self.assertIn("instructions.md", names)
            self.assertIn("knowledge/architecture.md", names)
            self.assertIn("notes.json", names)
            self.assertIn("chats.json", names)
            self.assertNotIn("config.json", names)
            self.assertNotIn("knowledge/leaked.md", names)
            self.assertNotIn("knowledge/secret_tokens.txt", names)
            for name in names:
                content = zf.read(name).decode("utf-8")
                for marker in (self.secrets["gh"], self.secrets["sk"], self.secrets["aws"],
                               self.secrets["uh"], str(self.src_home)):
                    self.assertNotIn(marker, content, f"Leaked {marker!r} inside {name}")
            chats = json.loads(zf.read("chats.json").decode("utf-8"))
            self.assertNotIn("raw", chats[0]["turns"][0]["attempts"][0]["usage"])

    def test_cli_preview_writes_nothing_and_yes_exports_then_imports_idempotently(self):
        dest = Path(self.tmp.name) / "demo-bundle.zip"
        # 1. Preview without --yes writes nothing
        rc, out, err = _run_cli(self.src_home, ["project", "demo", "--export-bundle", str(dest)])
        self.assertEqual(rc, 0, err)
        self.assertFalse(dest.exists())
        self.assertIn("--yes", out)
        self.assertIn("architecture.md", out)
        self.assertIn("leaked.md", out)

        # 2. Export with --yes writes archive; refusing overwrite if run again
        rc, out, err = _run_cli(self.src_home, ["project", "demo", "--export-bundle", str(dest), "--yes"])
        self.assertEqual(rc, 0, err)
        self.assertTrue(dest.is_file())
        rc_dup, _, err_dup = _run_cli(self.src_home, ["project", "demo", "--export-bundle", str(dest), "--yes"])
        self.assertEqual(rc_dup, 2)
        self.assertIn("already exists", " ".join(err_dup.split()))

        # 3. Import into fresh CHORASTRA_HOME under a new project name via Spanish hidden alias
        rc, out, err = _run_cli(self.dst_home, ["proyecto", "restored", "--importar-paquete", str(dest)])
        self.assertEqual(rc, 0, err)
        self.assertIn("restored", out)
        self.assertTrue(brief.leer(self.dst_home, "restored"))
        self.assertTrue(projects.leer_instrucciones(self.dst_home, "restored"))
        self.assertEqual([k["nombre"] for k in projects.listar_conocimiento(self.dst_home, "restored")], ["architecture.md"])
        notes = self.dst_store.query("SELECT kind, text FROM notes WHERE project='restored' AND state='active'")
        self.assertEqual(len(notes), 1)
        meta = projects.meta_sesiones(self.dst_store).get(("restored", "2026-12-18 09:00"))
        self.assertIsNotNone(meta)
        self.assertTrue(meta["pinned"])
        self.assertFalse(load_config(self.dst_home)["auto_commercial"])

        # 4. Re-importing is idempotent (no duplicate notes or turns)
        res2 = bundle.import_bundle(self.dst_home, self.dst_store, dest, target_project="restored")
        self.assertEqual(res2["notes_added"], 0)
        self.assertEqual(res2["notes_skipped"], 1)
        self.assertEqual(res2["turns_added"], 0)
        self.assertEqual(res2["turns_skipped"], 1)

    def test_files_keep_their_ends_of_line(self):
        content = b"one\r\ntwo\nthree\r\n"
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as zf:
            zf.writestr("manifest.json", json.dumps({"format": bundle.BUNDLE_FORMAT, "schema_version": 1, "project": "ends"}))
            zf.writestr("knowledge/ends.md", content)
        bundle.import_bundle(self.dst_home, self.dst_store, buf.getvalue())
        self.assertEqual((projects.carpeta(self.dst_home, "ends") / "conocimiento" / "ends.md").read_bytes(), content)

    def test_import_rejects_zip_slip_bad_manifest_and_tampered_secrets(self):
        # Zip slip
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as zf:
            zf.writestr("../escape.txt", "bad")
            zf.writestr("manifest.json", json.dumps({"format": bundle.BUNDLE_FORMAT, "schema_version": 1, "project": "p"}))
        with self.assertRaises(PolicyError):
            bundle.import_bundle(self.dst_home, self.dst_store, buf.getvalue())

        # Wrong format
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as zf:
            zf.writestr("manifest.json", json.dumps({"format": "other", "schema_version": 1, "project": "p"}))
        with self.assertRaises(PolicyError):
            bundle.import_bundle(self.dst_home, self.dst_store, buf.getvalue())

        # Tampered knowledge file with secret is skipped cleanly on import
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as zf:
            zf.writestr("manifest.json", json.dumps({"format": bundle.BUNDLE_FORMAT, "schema_version": 1, "project": "safe"}))
            zf.writestr("knowledge/bad.md", "token = " + ("sk-" + "z" * 28))
            zf.writestr("knowledge/good.md", "clean note")
        res = bundle.import_bundle(self.dst_home, self.dst_store, buf.getvalue())
        self.assertEqual(res["knowledge_added"], 1)
        self.assertEqual(res["knowledge_skipped"], 1)
        self.assertEqual([k["nombre"] for k in projects.listar_conocimiento(self.dst_home, "safe")], ["good.md"])

        # ZIP symlink entry (mode 0o120000) is rejected
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as zf:
            zf.writestr("manifest.json", json.dumps({"format": bundle.BUNDLE_FORMAT, "schema_version": 1, "project": "sym"}))
            zi = zipfile.ZipInfo("knowledge/link.md")
            zi.external_attr = 0o120777 << 16
            zf.writestr(zi, "/etc/passwd")
        with self.assertRaises(PolicyError):
            bundle.import_bundle(self.dst_home, self.dst_store, buf.getvalue())

        # Too many entries rejected
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as zf:
            zf.writestr("manifest.json", json.dumps({"format": bundle.BUNDLE_FORMAT, "schema_version": 1, "project": "many"}))
            for i in range(bundle.MAX_ENTRIES + 1):
                zf.writestr(f"knowledge/f{i}.md", "x")
        with self.assertRaises(PolicyError):
            bundle.import_bundle(self.dst_home, self.dst_store, buf.getvalue())

        # Declared uncompressed size above MAX_UNCOMPRESSED_BYTES rejected
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            zf.writestr("manifest.json", json.dumps({"format": bundle.BUNDLE_FORMAT, "schema_version": 1, "project": "bomb"}))
            zf.writestr("knowledge/big.md", b"a" * (bundle.MAX_UNCOMPRESSED_BYTES + 1024))
        with self.assertRaises(PolicyError):
            bundle.import_bundle(self.dst_home, self.dst_store, buf.getvalue())

    def test_preview_renderer_fits_80_and_120_cols_en_es_ascii(self):
        preview = bundle.preview_export(self.src_home, self.src_store, "demo", user_home=self.fake_user_home)
        for lang in ("en", "es"):
            cfg = {**DEFAULT_CONFIG, "language": lang}
            for width in (80, 120):
                for unicode_ok in (True, False):
                    th = term.Theme(color_mode="none", unicode_ok=unicode_ok, width=width, plain=True)
                    out = bundle.render_preview(preview, "demo.zip", cfg=cfg, theme=th)
                    self.assertNotIn("\x1b[", out)
                    self.assertNotIn("…", out)
                    if not unicode_ok:
                        out.encode("ascii" if lang == "en" else "cp1252")
                    for line in out.splitlines():
                        self.assertLessEqual(term.visible_len(line), width, f"Overflow: {line!r}")

    def test_web_bundle_endpoints_preview_download_and_import(self):
        srv, _ = ui.make_server(0, self.src_home)
        base = f"http://127.0.0.1:{srv.server_address[1]}"
        token = srv.token
        th = threading.Thread(target=srv.serve_forever, daemon=True)
        th.start()
        try:
            def raw_req(path, body=None, headers=None, with_token=True):
                h = dict(headers or {})
                if with_token:
                    h["X-Chorastra-Token"] = token
                req = urllib.request.Request(base + path, data=body, headers=h)
                try:
                    with urllib.request.urlopen(req, timeout=10) as resp:
                        return resp.status, resp.read()
                except urllib.error.HTTPError as err:
                    data = err.read()
                    err.close()
                    return err.code, data

            # Preview requires token
            code, _ = raw_req("/api/project-bundle/preview?project=demo", with_token=False)
            self.assertEqual(code, 403)

            # Preview succeeds
            code, body = raw_req("/api/project-bundle/preview?project=demo")
            self.assertEqual(code, 200)
            prev = json.loads(body.decode("utf-8"))
            self.assertEqual(prev["project"], "demo")
            self.assertEqual(prev["notes"]["count"], 1)

            # Download requires confirm=1
            code, _ = raw_req("/api/project-bundle?project=demo")
            self.assertEqual(code, 400)

            # Download returns valid zip
            code, zip_bytes = raw_req("/api/project-bundle?project=demo&confirm=1")
            self.assertEqual(code, 200)
            self.assertTrue(zipfile.is_zipfile(io.BytesIO(zip_bytes)))

            # Import via POST into a new project on the same server
            code, imp_body = raw_req(
                "/api/project-bundle/import?project=cloned",
                body=zip_bytes,
                headers={"Content-Type": "application/zip"},
            )
            self.assertEqual(code, 200)
            res = json.loads(imp_body.decode("utf-8"))
            self.assertEqual(res["project"], "cloned")
            self.assertTrue(res["brief"])
            self.assertEqual(res["knowledge_added"], 1)
            self.assertEqual(res["notes_added"], 1)
            self.assertEqual(res["turns_added"], 1)
        finally:
            srv.shutdown()
            srv.server_close()


if __name__ == "__main__":
    unittest.main()
