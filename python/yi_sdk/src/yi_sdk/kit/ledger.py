#!/usr/bin/env python3
"""The bots' record rows on pull requests: one writer and one parser for every kind.

A row is one line, `<!-- yi-<kind>-meta k=v k=v -->`, under the comment's marker line `<!-- yi-<kind> -->`
(a round's marker carries its number). The rows are the durable record the caps, the retries and the rounds
are counted from, on live pull requests, so their bytes never change: scripts/fixtures/ledger/rows.json holds rows the
bots wrote, read back from the forge. This module imports none of the bot scripts, which import it.
"""
import json
import pathlib
import re
import sys

KINDS = ("yi-round", "yi-round-void", "yi-autofix")
INTAKE = "<!-- yi-intake -->"


def recorded():
    """The rows the bots wrote, which only a Yi checkout holds: an installed kit has no repository above it."""
    here = pathlib.Path(__file__).resolve()
    found = here.parents[5] / "scripts/fixtures/ledger/rows.json" if len(here.parents) > 5 else None
    if found is None or not found.is_file():
        raise SystemExit(f"ledger: no scripts/fixtures/ledger/rows.json in a Yi checkout above {here.parent}")
    return found


def head(kind, n=None):
    return f"<!-- {kind} -->" if n is None else f"<!-- {kind} {n} -->"


def line(kind, *parts):
    """The row; `parts` are joined by one space each, as written since the first row, an empty one included."""
    return f"<!-- {kind}-meta {' '.join(parts)} -->"


def fields(text, kind, off=""):
    """The fields of `text` when it is a row of `kind`, else None. `off` names a rule a selfcheck turns off."""
    start, end = f"<!-- {kind}-meta ", " -->"
    if off != "start" and not text.startswith(start) or off != "end" and not text.endswith(end):
        return None
    if off != "whole" and len(text) < len(start) + len(end):
        return None
    return dict(part.split("=", 1) for part in text[len(start):-len(end)].split() if "=" in part)


def found(body, lines=3):
    """(kind, fields) of every row in a comment's first `lines` lines, where the bots write them."""
    return [(kind, got) for text in (body or "").splitlines()[:lines] for kind in KINDS if (got := fields(text, kind)) is not None]


def findings_row(findings):
    """The line a round's comment ends on; a `-->` in a claim is escaped so the line stays one HTML comment."""
    return "<!-- yi-round-findings " + json.dumps(findings).replace("-->", "--\\u003e") + " -->"


def findings_of(body):
    """The findings a round's comment recorded, on whichever line it sits; [] when none parse."""
    found = re.search(r"^<!-- yi-round-findings (.*) -->$", body or "", re.M)
    try:
        return json.loads(found.group(1).replace("--\\u003e", "-->")) if found else []
    except json.JSONDecodeError:
        return []


def repoint(sha):
    """The queue's marker that it said a child's base merged, once per head."""
    return f"<!-- yi-repoint {sha} -->"


def cases(off=""):
    """What the parser must hold, against rows the bots wrote and a reading that did not come from it."""
    bad = []
    rows = json.loads(recorded().read_text())["rows"]
    for row in rows:
        kind = row["row"][5:].split("-meta ", 1)[0]
        reference = dict(re.findall(r"(?:^| )([^ =]+)=(\S*)", row["row"][len(f"<!-- {kind}-meta "):-4]))
        if fields(row["row"], kind, off) != reference:
            bad.append(f"#{row['pr']}'s {kind} row read {fields(row['row'], kind, off)}, not {reference}")
        if line(kind, row["row"][len(f"<!-- {kind}-meta "):-4]) != row["row"]:
            bad.append(f"#{row['pr']}'s {kind} row was not written back byte for byte")
        if [k for k, _ in found(f"{row['marker']}\n{row['row']}\n")] != [kind]:
            bad.append(f"#{row['pr']}'s comment read as {found(row['marker'] + chr(10) + row['row'])}")
    # Invariant: the bots write a row on a comment's second line; a person's paste below the third is no row (the old parsers' cut).
    row = "<!-- yi-autofix-meta cost=7 -->"
    if [len(found("\n".join(["x"] * at + [row]))) for at in (2, 3)] != [1, 0]:
        bad.append("a row on a comment's third line went unread, or one on its fourth was read")
    data = json.loads(recorded().read_text())
    for row in data["findings"]:
        if findings_row(findings_of(f"x\n{row['row']}\n")) != row["row"]:
            bad.append(f"#{row['pr']}'s findings row was not written back byte for byte")
        if findings_of(row["row"]) != json.loads(row["row"][len("<!-- yi-round-findings "):-4]):
            bad.append(f"#{row['pr']}'s findings row read otherwise than its JSON")
    quoted = [{"claim": "a `-->` in a claim"}]
    if "-->" in findings_row(quoted)[5:-4] or findings_of(findings_row(quoted)) != quoted:
        bad.append(f"a claim holding `-->` wrote {findings_row(quoted)!r}")
    for text, why in (("prose that mentions <!-- yi-autofix-meta cost=7 --> later", "a row quoted mid-line"),
                      ("<!-- yi-autofix-meta cost=7 -->x", "a row with text after it"),
                      ("said <!-- yi-autofix-meta cost=7 -->", "a row after prose on its line"),
                      ("<!-- yi-autofix-meta -->", "a row too short to hold a field"),
                      ("<!-- yi-autofix-meta cost=7 stray -->", "a word that is no field")):
        got = fields(text, "yi-autofix", off)
        if got not in (None, {"cost": "7"}) or (got is not None) != (why == "a word that is no field"):
            bad.append(f"{why} read as {got}")
    return bad


def selfcheck():
    bad = cases()
    bad += [f"the `{rule}` rule turned off and every case still passes, so it refutes nothing"
            for rule in ("start", "end", "whole") if not cases(rule)]
    for err in bad:
        print(f"FAIL ledger selfcheck: {err}")
    if bad:
        return 1
    print("ok   ledger selfcheck")
    return 0


if __name__ == "__main__":
    sys.exit(selfcheck() if "--selfcheck" in sys.argv[1:] else 2)
