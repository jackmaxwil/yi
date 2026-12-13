#!/usr/bin/env python3
"""The size census behind the subagent pane budgets: transcript bytes and entries in a store.

    scripts/subagent_sizes.py [--dir ~/.yi/sessions] [--json]
"""

import argparse
import json
import os
import sys


def sizes(paths: list[str]) -> dict:
    got = sorted(os.path.getsize(p) for p in paths)
    return numbers(got)


def numbers(ordered: list[int]) -> dict:
    if not ordered:
        return {"n": 0}
    at = lambda f: ordered[min(len(ordered) - 1, int(len(ordered) * f))]
    return {
        "n": len(ordered),
        "bytes": {
            "median": at(0.5),
            "p90": at(0.9),
            "p99": at(0.99),
            "max": ordered[-1],
        },
    }


def entries(paths: list[str]) -> dict:
    counts, largest = [], []
    for path in paths:
        rows = 0
        top = 0
        with open(path, "rb") as handle:
            for line in handle:
                rows += 1
                top = max(top, len(line))
        counts.append(rows)
        largest.append(top)
    return {"entries": numbers(sorted(counts)), "largest_entry": numbers(sorted(largest))}


def main() -> int:
    root = os.path.expanduser("~/.yi/sessions")
    parser = argparse.ArgumentParser()
    parser.add_argument("--dir", default=root)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    if not os.path.isdir(args.dir):
        print(f"no store at {args.dir}", file=sys.stderr)
        return 1
    sessions, children = [], []
    for where, _, files in os.walk(args.dir):
        for name in files:
            if not name.endswith(".jsonl"):
                continue
            path = os.path.join(where, name)
            sessions.append(path)
            if f"{os.sep}children{os.sep}" in path:
                children.append(path)
    report = {
        "store": args.dir,
        "sessions": sizes(sessions),
        "parents": sizes([p for p in sessions if p not in set(children)]),
        "children": sizes(children),
        "children_detail": entries(children),
    }
    if args.json:
        print(json.dumps(report, indent=2))
        return 0
    for name, part in report.items():
        print(name, part)
    return 0


if __name__ == "__main__":
    sys.exit(main())
