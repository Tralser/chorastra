"""The Android app: its texts, what it may do on a phone, and the part that runs without one."""
import os
import re
import shutil
import subprocess
import sys
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "mobile" / "android"
NAME = "{http://schemas.android.com/apk/res/android}"
# Other tests leave few programs within reach, so the place of the JDK is found before them.
JAVAC = shutil.which("javac")


def texts(folder: str) -> dict[str, str]:
    found = {}
    for one in ET.parse(APP / "res" / folder / "strings.xml").getroot():
        if one.get("translatable") != "false":
            found[one.get("name")] = "".join(one.itertext())
    return found


class TestAndroidApp(unittest.TestCase):
    def test_every_text_is_in_both_languages_and_used(self):
        english, spanish = texts("values"), texts("values-es")
        self.assertEqual(list(english), list(spanish))
        for name, text in english.items():
            self.assertEqual(set(re.findall(r"%\d\$[sd]", text)), set(re.findall(r"%\d\$[sd]", spanish[name])), name)
        code = "\n".join(path.read_text(encoding="utf-8") for path in (APP / "src").rglob("*.java"))
        named = "\n".join(path.read_text(encoding="utf-8") for path in [APP / "AndroidManifest.xml", *(APP / "res").rglob("*.xml")])
        used = set(re.findall(r"R\.(?:string|plurals)\.(\w+)", code)) | set(re.findall(r"@string/(\w+)", named)) - {"app_name"}
        self.assertEqual(used, set(english))

    def test_it_asks_the_phone_for_very_little(self):
        manifest = ET.parse(APP / "AndroidManifest.xml").getroot()
        asked = {one.get(f"{NAME}name").rsplit(".", 1)[1] for one in manifest.iter("uses-permission")}
        self.assertEqual(asked, {"INTERNET", "CAMERA", "POST_NOTIFICATIONS", "FOREGROUND_SERVICE", "FOREGROUND_SERVICE_DATA_SYNC",
                                 "USE_BIOMETRIC"})
        self.assertEqual(manifest.find("application").get(f"{NAME}allowBackup"), "false")

    @unittest.skipUnless(JAVAC, "it needs a JDK")
    def test_codes_and_keys(self):
        build = [sys.executable, "-B", str(ROOT / "packaging" / "android" / "build.py"), "--check"]
        around = os.environ | {"PATH": os.pathsep.join([str(Path(JAVAC).parent), os.environ["PATH"]])}
        done = subprocess.run(build, env=around, capture_output=True, text=True, encoding="utf-8", timeout=120)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)


if __name__ == "__main__":
    unittest.main()
