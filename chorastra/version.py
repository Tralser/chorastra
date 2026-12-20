"""Read the project version from a checkout or installed distribution metadata."""
from functools import cache
from importlib.metadata import PackageNotFoundError, version
from pathlib import Path
import tomllib


@cache
def project_version() -> str | None:
    pyproject = Path(__file__).resolve().parent.parent / "pyproject.toml"
    try:
        with pyproject.open("rb") as stream:
            project = tomllib.load(stream).get("project", {})
        if isinstance(project, dict) and project.get("name") == "chorastra":
            declared = project.get("version")
            if isinstance(declared, str) and declared:
                return declared
    except (OSError, tomllib.TOMLDecodeError):
        pass
    try:
        return version("chorastra")
    except PackageNotFoundError:
        return None
