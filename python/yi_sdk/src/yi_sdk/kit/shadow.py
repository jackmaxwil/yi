"""A bot's writes beside its program's, compared on wire bytes: what a shadow run of any bot reports, whatever it decides.

A write is a row: (method, path, payload) for a forge call, ("fgj", ...) for a verb, ("push", ..., spec) for a push, or a
bot's own normalised row (kind, key, payload) for what it cannot render to bytes, like a model launch."""
import contextlib
import itertools
import json
import re

SHA = re.compile(r"\b[0-9a-f]{40}\b")


def clip(text, size=90):
    text = SHA.sub(lambda sha: sha.group(0)[:10], " ".join(str(text).split()))
    return text if len(text) <= size else text[:size - 1] + "…"


def status_of(at, payload):
    return json.loads(payload) if at[0] == "POST" and "/statuses/" in at[1] and payload is not None else None


def keyed(row):
    """A write's key and its payload bytes: (method, path) and the JSON sent, a status by its context too, a push by the
    ref it moves, an fgj verb whole."""
    if row[0] == "push":
        return ("push", row[-1].rpartition(":")[2]), " ".join(row)
    if row[0] == "fgj":
        return row, ""
    if status_of(row[:2], row[2]) is not None:
        return (row[0], row[1], status_of(row[:2], row[2]).get("context")), row[2]
    return (row[0], row[1]), row[2] or ""


def differences(live, program):
    """(key, live payload, program payload) for each write not on both sides, in the live tick's write order and the
    program's own after: a write on both sides in any order is none, and the rest pair in order by key.
    A side that did not write has None; a write with no body, a DELETE, has "", so it is never read as absent."""
    theirs, ours = [keyed(row) for row in program], []
    for row in live:
        if (pair := keyed(row)) in theirs:
            theirs.remove(pair)
        else:
            ours.append(pair)
    found = []
    for at, payload in ours:
        mate = next((i for i, (key, _) in enumerate(theirs) if key == at), None)
        found.append((at, payload, None if mate is None else theirs.pop(mate)[1]))
    return found + [(at, None, payload) for at, payload in theirs]


def field(ours, theirs, said, plain=lambda key, side: side[key]):
    """Where one differing write parts, as each side holds it: the first JSON key or line that differs, or `absent` on the
    side with no such write, the program's last printed line beside its own absence; `plain` renders a key's value."""
    if ours is None or theirs is None:
        return ["absent" if ours is None else "", (f"absent; the program last said: {said}" if said else "absent") if theirs is None else ""]
    with contextlib.suppress(ValueError):
        a, b = json.loads(ours or "{}"), json.loads(theirs or "{}")
        if isinstance(a, dict) and isinstance(b, dict) and (key := next((k for k in {**a, **b} if (k in a, a.get(k)) != (k in b, b.get(k))), None)):
            return [f"{key}: {json.dumps(plain(key, side)) if key in side else 'absent'}" for side in (a, b)]
    lines = [ours.splitlines(), theirs.splitlines()]
    at = next(i for i in itertools.count() if i >= min(map(len, lines)) or lines[0][i] != lines[1][i])
    return [f"line {at + 1}: {side[at] if at < len(side) else 'absent'}" for side in lines]


ORDER = ("matched", "explained", "unread", "differed")


def cells(at, ours, theirs, verdict, earlier, act, said, named=field):
    """One difference's (live cell, program cell) and verdict as the report shows them: `act` renders a write, and a
    difference names the field it parts at on both sides. `earlier` holds the rows before it, in write order, so the
    first difference reads `differed: first`."""
    out = [act(at, payload, verdict.startswith("explained")) for payload in (ours, theirs)]
    if verdict != "differed":
        return out, verdict
    verdict = "differed" if any(row[4].startswith("differed") for row in earlier) else "differed: first"
    return [clip(why, 120) if payload is None else f"{cell} · {clip(why, 120)}" if why else cell
            for cell, why, payload in zip(out, named(ours, theirs, said), (ours, theirs))], verdict


def verdict_of(rows):
    return max((row[4].split(":")[0] for row in rows), key=ORDER.index, default="matched")
