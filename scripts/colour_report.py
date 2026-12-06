"""Print what a paint did: the counts a frame dump leaves in paint.json, one line a number."""

import json
import pathlib
import sys

FIELDS = [
    ("grammarRows", "rows painted by a grammar"),
    ("proseRows", "rows painted as prose"),
    ("parses", "lines parsed"),
    ("cacheHits", "cards served from the cache"),
    ("cacheMisses", "cards painted"),
    ("cappedLines", "lines past the cap"),
    ("foldedRows", "rows the card folded"),
    ("cutCards", "cards cut by the row budget"),
]


def main(argv):
    if len(argv) != 2:
        print("usage: colour_report.py <frames-dir-or-paint.json>", file=sys.stderr)
        return 2
    path = pathlib.Path(argv[1])
    if path.is_dir():
        nested = path / "styles" / "paint.json"
        sibling = path.parent / "styles" / "paint.json"
        path = nested if nested.exists() else sibling if sibling.exists() else path / "paint.json"
    try:
        counts = json.loads(path.read_text())
    except FileNotFoundError:
        print(f"no paint counts at {path}; a drive run writes them beside its frames", file=sys.stderr)
        return 1
    width = max(len(label) for _, label in FIELDS)
    for key, label in FIELDS:
        print(f"{counts.get(key, 0):>8}  {label:<{width}}")
    grammar = counts.get("grammarRows", 0)
    total = grammar + counts.get("proseRows", 0)
    if total:
        print(f"{grammar * 100.0 / total:>7.1f}%  of rows carried a grammar")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
