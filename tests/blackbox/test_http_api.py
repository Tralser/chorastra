"""Black-box HTTP API tests covering auth exchange, foreign-origin rejection, and bundles."""
from __future__ import annotations

import json
import tempfile
import time
import unittest
import zipfile
from io import BytesIO
from pathlib import Path

from ._harness import clean_up, db_query, http_json, http_request, start_ui_server


class BlackBoxHttpApiTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        (self.home / "config.json").write_text(
            json.dumps({"language": "en", "allow_commercial": False, "auto_commercial": False}),
            encoding="utf-8",
        )
        self.proc, self.base_url, self.boot_code, self.token = start_ui_server(self.home)

    def tearDown(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except Exception:
                self.proc.kill()
        for stream in (self.proc.stdout, self.proc.stderr):
            if stream:
                stream.close()
        clean_up(self.tmp)

    def test_auth_exchange_and_foreign_origin_rejection(self):
        # Missing token rejected.
        code_unauth, _ = http_json(self.base_url, "/api/state")
        self.assertEqual(code_unauth, 403)

        # Startup bootstrap code is single-use.
        code_reuse, _ = http_json(self.base_url, "/api/auth/exchange", method="POST", body={"code": self.boot_code})
        self.assertEqual(code_reuse, 403)

        # Valid token succeeds.
        code_ok, state = http_json(self.base_url, "/api/state", token=self.token)
        self.assertEqual(code_ok, 200)
        self.assertIn("tasks", state)

        # Foreign Origin, cross-site Sec-Fetch-Site, and foreign Host are rejected.
        code_origin, _ = http_json(
            self.base_url, "/api/state", token=self.token,
            headers={"Origin": "https://evil.example"},
        )
        self.assertEqual(code_origin, 403)

        code_post_origin, _ = http_json(
            self.base_url, "/api/project", method="POST", token=self.token,
            body={"project": "demo", "instrucciones": "nope"},
            headers={"Origin": "https://evil.example"},
        )
        self.assertEqual(code_post_origin, 403)

        code_sfs, _ = http_json(
            self.base_url, "/api/state", token=self.token,
            headers={"Sec-Fetch-Site": "cross-site"},
        )
        self.assertEqual(code_sfs, 403)

        code_host, _ = http_json(
            self.base_url, "/api/state", token=self.token,
            headers={"Host": "evil.example"},
        )
        self.assertIn(code_host, (403, 421))

    def test_http_chat_and_bundle_export_import(self):
        code_save, _ = http_json(
            self.base_url, "/api/project", method="POST", token=self.token,
            body={"project": "demo", "instrucciones": "HTTP instructions marker."},
        )
        self.assertEqual(code_save, 200)

        code_get, proj = http_json(self.base_url, "/api/project?project=demo", token=self.token)
        self.assertEqual(code_get, 200)
        self.assertIn("HTTP instructions marker.", proj.get("instrucciones", ""))

        code_ask, ask_res = http_json(
            self.base_url, "/api/ask", method="POST", token=self.token,
            body={
                "prompt": "HTTP black-box question",
                "providers": ["fake-a"],
                "project": "demo",
                "session": "http-s1",
                "data": "personal",
            },
        )
        self.assertIn(code_ask, (200, 202), ask_res)

        deadline = time.monotonic() + 15
        done = False
        while time.monotonic() < deadline:
            rows = db_query(self.home, "SELECT status FROM tasks WHERE objective = ?", ("HTTP black-box question",))
            if rows and rows[0]["status"] == "completed":
                done = True
                break
            time.sleep(0.2)
        self.assertTrue(done, "HTTP /api/ask task did not complete in time")

        code_prev, prev = http_json(self.base_url, "/api/project-bundle/preview?project=demo", token=self.token)
        self.assertEqual(code_prev, 200)
        self.assertIsInstance(prev, dict)

        code_unconfirmed, _, _ = http_request(self.base_url, "/api/project-bundle?project=demo", token=self.token)
        self.assertEqual(code_unconfirmed, 400)

        code_zip, raw_zip, hdrs = http_request(self.base_url, "/api/project-bundle?project=demo&confirm=1", token=self.token)
        self.assertEqual(code_zip, 200)
        self.assertIn("zip", hdrs.get("content-type", ""))
        with zipfile.ZipFile(BytesIO(raw_zip)) as zf:
            self.assertIn("manifest.json", zf.namelist())

        code_imp, imp_res = http_json(
            self.base_url, "/api/project-bundle/import?project=demo-copy",
            method="POST", token=self.token,
            headers={"Content-Type": "application/zip"},
            body=raw_zip,
        )
        self.assertEqual(code_imp, 200, imp_res)
        self.assertEqual(imp_res.get("project"), "demo-copy")
        code_copy, copy_proj = http_json(self.base_url, "/api/project?project=demo-copy", token=self.token)
        self.assertEqual(code_copy, 200)
        self.assertIn("HTTP instructions marker.", copy_proj.get("instrucciones", ""))


if __name__ == "__main__":
    unittest.main()
