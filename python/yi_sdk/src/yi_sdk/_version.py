"""The package version has one source, pyproject.toml: read from the installed metadata, or from the checkout's own pyproject when run from source."""
import importlib.metadata, pathlib, tomllib

try:
    VERSION = importlib.metadata.version("yi-sdk")
except importlib.metadata.PackageNotFoundError:
    VERSION = tomllib.loads((pathlib.Path(__file__).parents[2] / "pyproject.toml").read_text("utf-8"))["project"]["version"]
