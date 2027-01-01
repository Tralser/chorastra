"""Build the Android app with the tools of the Android SDK and a JDK, without Gradle and without downloading anything.

    python packaging/android/build.py [output file] [--check] [--key KEYSTORE]

It needs a JDK 17 or later and an Android SDK with build tools and a platform, found through `ANDROID_HOME` or in its usual place.
`--check` only runs the tests that need no phone. Without `--key` the app is signed with the debug key of the SDK, which is enough
for a phone of your own; with it, `apksigner` asks for the password.
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[2]
APP = ROOT / "mobile" / "android"
DEFAULT_OUT = ROOT / "dist" / "Chorastra.apk"
MIN_SDK, TARGET_SDK = 33, 36            # 33 is the first one with the X25519 keys of the channel
PLAIN = ("Channel.java", "CodeReader.java", "Constellation.java")     # what runs in any Java


def run(*command: object, cwd: Path = ROOT) -> None:
    done = subprocess.run([str(part) for part in command], cwd=cwd, capture_output=True, text=True, encoding="utf-8", errors="replace")
    if done.returncode:
        raise SystemExit(f"{Path(str(command[0])).name} failed:\n{done.stdout}{done.stderr}")


def tool(name: str) -> str:
    """A program of the JDK."""
    home = os.environ.get("JAVA_HOME")
    found = shutil.which(name, path=str(Path(home) / "bin")) if home else None
    found = found or shutil.which(name)
    if not found:
        raise SystemExit(f"{name} was not found. Install a JDK 17 or later.")
    return found


def newest(folder: Path) -> Path:
    def number(path: Path) -> list[int]:
        return [int(part) for part in path.name.removeprefix("android-").split(".") if part.isdigit()]
    found = [path for path in folder.glob("*") if number(path)]
    if not found:
        raise SystemExit(f"Nothing in {folder}. Install it with the SDK Manager of Android Studio.")
    return max(found, key=number)


def sdk() -> Path:
    usual = [Path(os.environ.get("LOCALAPPDATA", "")) / "Android" / "Sdk", Path.home() / "Android" / "Sdk", Path.home() / "Library/Android/sdk"]
    for place in [*map(Path, filter(None, [os.environ.get("ANDROID_HOME"), os.environ.get("ANDROID_SDK_ROOT")])), *usual]:
        if (place / "build-tools").is_dir():
            return place
    raise SystemExit("The Android SDK was not found. Set ANDROID_HOME.")


def check() -> None:
    sources = [next(APP.rglob(name)) for name in PLAIN]
    with tempfile.TemporaryDirectory(prefix="chorastra-android-") as place:
        run(tool("javac"), "-encoding", "UTF-8", "-d", place, *sources, APP / "test" / "AppTest.java")
        run(tool("java"), "-cp", place, "io.github.tralser.chorastra.AppTest", APP / "test" / "codes.txt")


def version() -> tuple[str, int]:
    """The version of the program, and the number that Android compares."""
    name = tomllib.loads((ROOT / "rust" / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    major, minor, patch = (int(part) for part in name.split("-")[0].split("."))
    return name, major * 1_000_000 + minor * 1000 + patch + 1


def build(out: Path, key: Path | None) -> None:
    place, java = sdk(), tool("java")
    tools, platform = newest(place / "build-tools"), newest(place / "platforms") / "android.jar"
    end = ".exe" if os.name == "nt" else ""
    name, code = version()
    with tempfile.TemporaryDirectory(prefix="chorastra-android-") as folder:
        work = Path(folder)
        run(tools / f"aapt2{end}", "compile", "--dir", APP / "res", "-o", work / "res.zip")
        run(tools / f"aapt2{end}", "link", "-o", work / "bare.apk", "-I", platform, "--manifest", APP / "AndroidManifest.xml",
            "--java", work / "made", "--min-sdk-version", MIN_SDK, "--target-sdk-version", TARGET_SDK,
            "--version-code", code, "--version-name", name, work / "res.zip")
        sources = [*sorted((APP / "src").rglob("*.java")), *(work / "made").rglob("*.java")]
        run(tool("javac"), "-encoding", "UTF-8", "--release", 17, "-Xlint:all,-options,-serial", "-Werror", "-cp", platform, "-d", work / "classes", *sources)
        with zipfile.ZipFile(work / "classes.jar", "w") as jar:
            for one in sorted((work / "classes").rglob("*.class")):
                jar.write(one, one.relative_to(work / "classes").as_posix())
        run(java, "-cp", tools / "lib" / "d8.jar", "com.android.tools.r8.D8", "--release", "--min-api", MIN_SDK, "--lib", platform,
            "--output", work, work / "classes.jar")
        with zipfile.ZipFile(work / "bare.apk", "a", zipfile.ZIP_DEFLATED) as apk:
            apk.write(work / "classes.dex", "classes.dex")
            apk.write(ROOT / "LICENSE", "assets/LICENSE")
        run(tools / f"zipalign{end}", "-f", 4, work / "bare.apk", work / "even.apk")
        out.parent.mkdir(parents=True, exist_ok=True)
        sign = [java, "-jar", tools / "lib" / "apksigner.jar", "sign", "--v1-signing-enabled", "false", "--out", out]
        if key:
            subprocess.run([str(part) for part in [*sign, "--ks", key, work / "even.apk"]], check=True)
        else:
            debug = Path.home() / ".android" / "debug.keystore"
            if not debug.is_file():
                raise SystemExit("There is no debug key yet: Android Studio makes it, or give one with --key.")
            run(*sign, "--ks", debug, "--ks-pass", "pass:android", "--ks-key-alias", "androiddebugkey", work / "even.apk")
    Path(f"{out}.idsig").unlink(missing_ok=True)
    print(f"{out} ({out.stat().st_size // 1024} KB), version {name}")


def main() -> int:
    ask = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ask.add_argument("out", nargs="?", type=Path, default=DEFAULT_OUT)
    ask.add_argument("--check", action="store_true", help="only run the tests that need no phone")
    ask.add_argument("--key", type=Path, help="the keystore to sign with")
    asked = ask.parse_args()
    check()
    if not asked.check:
        build(asked.out.resolve(), asked.key)
    return 0


if __name__ == "__main__":
    sys.exit(main())
