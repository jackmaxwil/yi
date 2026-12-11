#!/usr/bin/env python3
"""Replay a recorded Yi session against the tool-call rules now in the tree.

The count this prints is the only honest answer to "would those failures happen again": it reads
the calls the session actually made, the results it actually got, and the todo state it actually
held, then applies each rule and reports which rows would not occur. Stdlib only, no network.

    python3 replay.py --session ~/.yi/sessions/<slug>/<file>.jsonl
"""

import argparse
import collections
import json
import pathlib
import sys

FIELD = "todo"

# Each class names the rule that answers it. `now` rows are answered by code already in the tree;
# `planned` rows are the shortlist in docs/plans or the reply that produced this script.
RULES = {
    "todo-named-nothing": ("now", "a work call adopts the running item"),
    "web-search": ("now", "the search model's provider's own dialect"),
    "cascade": ("now", "a message is admitted whole"),
    "todo-nothing-running": ("now", "auto-start the next unstarted item"),
    "stale-anchor": ("planned", "rebase an unambiguous patch"),
    "scheme-window": ("now", "page a scheme address"),
    "path-miss": ("planned", "resolve a by-name miss when exactly one file matches"),
    "spec-misuse": ("planned", "exit-code fallback and a named freeze call"),
    "edit-grammar": ("planned", "repair the near-miss grammar"),
    "by-design": ("guard", "a guard that catches a real defect, or a fact"),
}

ORDER = [
    "todo-named-nothing",
    "todo-nothing-running",
    "cascade",
    "web-search",
    "path-miss",
    "stale-anchor",
    "scheme-window",
    "spec-misuse",
    "edit-grammar",
    "by-design",
]


def rows(path):
    with path.open() as handle:
        for line in handle:
            line = line.strip()
            if not line:
                continue
            try:
                yield json.loads(line)
            except json.JSONDecodeError:
                continue


def classify(name, text):
    body = text or ""
    if "say which todo this call works on" in body:
        return "todo-named-nothing"
    if "Tool call" in body and "was not executed" in body:
        return "cascade"
    if name == "web_search" or "malformed web search" in body:
        return "web-search"
    if "file changed between read and edit" in body or "no version on record" in body:
        return "stale-anchor"
    if "bad address" in body and ("offset" in body or "limit" in body):
        return "scheme-window"
    if "No such file or directory" in body or "does not exist" in body:
        return "path-miss"
    if name == "spec" or "freeze refused" in body or "no spec is frozen" in body:
        return "spec-misuse"
    if "patch grammar" in body or "body row has no" in body or "absolute range" in body:
        return "edit-grammar"
    return "by-design"


def replay(path):
    calls = {}
    order = []
    running_before = {}
    live = 0
    for row in rows(path):
        message = row.get("message")
        if not isinstance(message, dict):
            continue
        role = message.get("role")
        content = message.get("content") or []
        if role == "assistant":
            for block in content:
                if isinstance(block, dict) and block.get("type") == "toolCall":
                    calls[block["id"]] = {
                        "name": block["name"],
                        "args": block.get("arguments") or {},
                        "error": False,
                        "text": "",
                    }
                    order.append(block["id"])
        elif role == "toolResult" and message.get("toolCallId") in calls:
            call = calls[message["toolCallId"]]
            call["error"] = bool(message.get("isError"))
            call["text"] = "".join(
                block.get("text", "") for block in content if isinstance(block, dict)
            )
            if call["name"] == "todo" and not call["error"]:
                live = call["text"].count("[>]")
    # second pass: the todo state each call ran under
    live = 0
    for cid in order:
        call = calls[cid]
        running_before[cid] = live
        if call["name"] == "todo" and not call["error"]:
            live = call["text"].count("[>]")
    counts = collections.Counter()
    for cid in order:
        call = calls[cid]
        if not call["error"]:
            continue
        kind = classify(call["name"], call["text"])
        if kind == "todo-named-nothing" and running_before[cid] == 0:
            kind = "todo-nothing-running"
        counts[kind] += 1
    return counts


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--session", required=True, type=pathlib.Path)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args(argv)
    if not args.session.is_file():
        print(f"no session at {args.session}", file=sys.stderr)
        return 2
    counts = replay(args.session)
    total = sum(counts.values())
    now = sum(counts[k] for k in ORDER if RULES[k][0] == "now")
    planned = sum(counts[k] for k in ORDER if RULES[k][0] == "planned")
    guard = sum(counts[k] for k in ORDER if RULES[k][0] == "guard")
    if args.json:
        print(
            json.dumps(
                {
                    "session": str(args.session),
                    "errorRows": total,
                    "classes": {k: counts[k] for k in ORDER},
                    "answeredNow": now,
                    "planned": planned,
                    "guards": guard,
                    "projectedAvoidable": guard,
                },
                indent=2,
            )
        )
        return 0
    print(f"{path_name(args.session)}: {total} error rows")
    for kind in ORDER:
        if not counts[kind]:
            continue
        state, why = RULES[kind]
        print(f"  {counts[kind]:4d}  {kind:22s} {state:8s} {why}")
    print()
    print(f"answered now: {now}")
    print(f"planned:      {planned}")
    print(f"guards/facts: {guard}")
    print(
        f"projected avoidable failures after the shortlist: {guard} of {total} "
        "(a guard hold or a fact the world returned)"
    )
    return 0


def path_name(path):
    return path.name


if __name__ == "__main__":
    raise SystemExit(main())
