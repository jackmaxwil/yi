"""Read-only census of what stops a session: wall refusals and todos blocked on the user.

Answers one question with counts instead of opinion: how often does a session hand the user a
blocker that came from Yi itself, and did that move after the unblock and self-repair skills
landed? The 2026-12-07 baseline is ledger row 0089; rerun it over the same window later and
compare.

Prints counts only. No note, path or tool text from the corpus reaches stdout, so a sweep over
live sessions is safe to paste into a report.

    python3 evals/blocker_census.py [--corpus DIR] [--days N] [--selftest]
"""

import argparse
import collections
import contextlib
import io
import json
import os
import pathlib
import sys
import tempfile
import time

import judge_replay

CENSUS_VERSION = 1

REFUSAL = "denied in every mode"
# A block this many entries or fewer after a wall refusal counts as following it. Proposed, not
# fitted: it is a proxy for "the refusal caused the block", and reads high rather than low.
NEAR = 30
SKILLS = ("unblock", "self-repair")
PLANTED = "PLANTED-NOTE-TEXT"


def _on(arguments):
    on = arguments.get("on")
    if isinstance(on, dict):
        return next(iter(on), None)
    return on if isinstance(on, str) else None


def _refusal_kind(text):
    if ".git" not in text:
        return "other"
    return "git lock" if ".lock" in text else "git other"


def _block_ons(name, arguments):
    if name not in ("todo", "plan"):
        return []
    if arguments.get("op") == "block":
        return [_on(arguments)]
    todos = arguments.get("todos")
    if name == "plan" and arguments.get("op") == "set" and isinstance(todos, list):
        rows = [row for row in todos if isinstance(row, dict) and row.get("state") == "blocked"]
        return [_on(row) for row in rows]
    return []


def scan_file(path, result):
    last_refusal = None
    with open(path, errors="replace") as handle:
        for index, line in enumerate(handle):
            if '"message"' not in line:
                continue
            try:
                message = json.loads(line).get("message") or {}
            except ValueError:
                result["unreadable_lines"] += 1
                continue
            content = message.get("content")
            if not isinstance(content, list):
                continue
            for block in content:
                if not isinstance(block, dict):
                    continue
                kind = block.get("type")
                if kind == "text" and message.get("role") == "toolResult":
                    text = block.get("text") or ""
                    if REFUSAL in text:
                        result["refusals"][_refusal_kind(text)] += 1
                        result["refusal_sessions"].add(path)
                        last_refusal = index
                elif kind == "toolCall":
                    arguments = block.get("arguments")
                    if not isinstance(arguments, dict):
                        continue
                    name = block.get("name")
                    for on in _block_ons(name, arguments):
                        on = on or "other"
                        result["blocks"][on if on in ("user", "external", "child") else "other"] += 1
                        if on == "user":
                            result["block_sessions"].add(path)
                            if last_refusal is not None and index - last_refusal <= NEAR:
                                result["blocks_after_refusal"] += 1
                    if name == "read":
                        target = str(arguments.get("path") or "")
                        for skill in SKILLS:
                            if target.rstrip("/").split("#")[0] == "yi://skills/" + skill:
                                result["skill_reads"][skill] += 1
    result["files"] += 1


def scan(files):
    result = {
        "files": 0,
        "unreadable_lines": 0,
        "refusals": collections.Counter(),
        "refusal_sessions": set(),
        "blocks": collections.Counter(),
        "block_sessions": set(),
        "blocks_after_refusal": 0,
        "skill_reads": collections.Counter(),
    }
    for path in sorted(files):
        try:
            scan_file(path, result)
        except OSError:
            result["unreadable_lines"] += 1
    return result


def summary(result):
    return {
        "census": CENSUS_VERSION,
        "sessions": result["files"],
        "wall_refusals": dict(sorted(result["refusals"].items())),
        "sessions_with_a_wall_refusal": len(result["refusal_sessions"]),
        "blocks": dict(sorted(result["blocks"].items())),
        "sessions_blocked_on_user": len(result["block_sessions"]),
        "blocks_on_user_after_a_wall_refusal": result["blocks_after_refusal"],
        "skill_reads": {skill: result["skill_reads"][skill] for skill in SKILLS},
        "unreadable_lines": result["unreadable_lines"],
    }


def report(result, corpus):
    facts = summary(result)
    refusals = sum(facts["wall_refusals"].values())
    lines = [
        "blocker census v%d over %s" % (CENSUS_VERSION, corpus),
        "sessions scanned: %d" % facts["sessions"],
        "wall refusals (\"%s\"): %d in %d sessions %s"
        % (REFUSAL, refusals, facts["sessions_with_a_wall_refusal"], facts["wall_refusals"]),
        "todos blocked: %s" % facts["blocks"],
        "blocked on user: %d in %d sessions"
        % (facts["blocks"].get("user", 0), facts["sessions_blocked_on_user"]),
        "blocked on user within %d entries of a wall refusal: %d"
        % (NEAR, facts["blocks_on_user_after_a_wall_refusal"]),
        "skill reads: %s" % facts["skill_reads"],
    ]
    if facts["unreadable_lines"]:
        lines.append("[%d lines or files unreadable and skipped]" % facts["unreadable_lines"])
    return "\n".join(lines)


def corpus_files(corpus, days, now=None):
    files = [str(path) for path in judge_replay.corpus_files(corpus)]
    if days is None:
        return files
    floor = (time.time() if now is None else now) - days * 86400
    return [path for path in files if os.path.getmtime(path) >= floor]


def _entry(role, content, tool=None):
    message = {"role": role, "content": content}
    if tool:
        message["toolName"] = tool
    return json.dumps({"type": "message", "message": message})


def _call(name, arguments):
    return _entry("assistant", [{"type": "toolCall", "name": name, "arguments": arguments}])


def write_fixtures(directory):
    project = directory / "--project--"
    project.mkdir(parents=True)
    refused = _entry(
        "toolResult",
        [{"type": "text", "text": "Permission denied: command targets a protected path (/r/.git/worktrees/18/index.lock); this is %s." % REFUSAL}],
        tool="bash",
    )
    filler = _entry("assistant", [{"type": "text", "text": "thinking"}])
    lock = [
        json.dumps({"kind": "session", "version": 4, "id": "a"}),
        refused,
        _call("todo", {"op": "block", "id": "t1", "on": "user", "note": PLANTED}),
        _call("read", {"path": "yi://skills/unblock"}),
        "not json",
    ]
    far = [refused.replace("worktrees/18/index.lock", "config")] + [filler] * (NEAR + 1) + [
        _call("plan", {"op": "set", "goal": "g", "todos": [{"label": "c", "state": "blocked", "on": {"user": None}, "note": PLANTED}]}),
        _call("todo", {"op": "block", "id": "t2", "on": "external", "note": PLANTED}),
        _call("read", {"path": "yi://skills/self-repair#L1-L9"}),
        _call("read", {"path": "yi://skills/unblocked"}),
    ]
    files = []
    for name, rows in (("1_a.jsonl", lock), ("2_b.jsonl", far)):
        path = project / name
        path.write_text("\n".join(rows) + "\n")
        files.append(str(path))
    return files


def selftest():
    with tempfile.TemporaryDirectory() as scratch:
        directory = pathlib.Path(scratch)
        files = write_fixtures(directory)
        assert sorted(corpus_files(str(directory), None)) == sorted(files)
        old = time.time() + 3 * 86400
        assert corpus_files(str(directory), 1, now=old) == [], "the window kept an old file"
        facts = summary(scan(files))
        assert facts["sessions"] == 2, facts
        assert facts["wall_refusals"] == {"git lock": 1, "git other": 1}, facts
        assert facts["sessions_with_a_wall_refusal"] == 2, facts
        assert facts["blocks"] == {"external": 1, "user": 2}, facts
        assert facts["sessions_blocked_on_user"] == 2, facts
        # One block sits right after its refusal; the other is NEAR + 2 entries past its own.
        assert facts["blocks_on_user_after_a_wall_refusal"] == 1, facts
        assert facts["skill_reads"] == {"unblock": 1, "self-repair": 1}, facts
        assert facts["unreadable_lines"] == 0, facts
        text = report(scan(files), "fixtures")
        assert PLANTED not in text and "/r/.git" not in text, "the census leaked corpus text"
        assert "blocked on user: 2 in 2 sessions" in text, text
        os.utime(files[0], (time.time() - 60 * 86400,) * 2)
        with contextlib.redirect_stdout(io.StringIO()) as out:
            main(["--corpus", str(directory)])
        assert "sessions scanned: 1" in out.getvalue() and "last 21 days" in out.getvalue(), out.getvalue()
        with contextlib.redirect_stdout(io.StringIO()) as out:
            main(["--corpus", str(directory), "--days", "365"])
        assert "sessions scanned: 2" in out.getvalue(), out.getvalue()
    return 11


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--corpus", default=os.path.expanduser("~/.yi/sessions"))
    parser.add_argument("--days", type=int, default=21, help="files changed in the last N days")
    parser.add_argument("--selftest", action="store_true")
    args = parser.parse_args(argv)
    if args.selftest:
        print("blocker_census selftest: %d checks passed" % selftest())
        return 0
    result = scan(corpus_files(args.corpus, args.days))
    print(report(result, "%s, last %d days" % (args.corpus, args.days)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
