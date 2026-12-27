"""Print the root of the Rune checkout cargo fetched, from `cargo metadata` on stdin."""

import json
import pathlib
import sys

packages = json.load(sys.stdin)["packages"]
manifest = next(p["manifest_path"] for p in packages if p["name"] == "rune")
# <root>/crates/rune/Cargo.toml
print(pathlib.Path(manifest).parents[2])
