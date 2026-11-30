"""The package version has one source, pyproject.toml: read from the installed metadata, or from the checkout's own pyproject when run from source."""
import importlib.metadata, pathlib, tomllib



def written(pyproject=pathlib.Path(__file__).parents[2] / "pyproject.toml"):
    """The version a checkout's pyproject.toml says, which is what a release tag is checked against."""
    return tomllib.loads(pathlib.Path(pyproject).read_text("utf-8"))["project"]["version"]


try:
    VERSION = importlib.metadata.version("yi-sdk")
except importlib.metadata.PackageNotFoundError:
    VERSION = written()
