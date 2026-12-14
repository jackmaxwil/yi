#!/usr/bin/env python3
"""Records what a far client asks to fill Files, Code and Changes, against a real `yi serve`.

Usage: far_sources.py WORK (keep it short: the socket lives there). Makes the two projects the
phone's tests make again (fixed names and dates, so their commits keep their ids), each served on
its own connection with lanes off, so the session works in the project itself.

far-sources.jsonl: `main` with a seed, then `rate-limit` with one file changed, one added, one
deleted, a file named with a space, a 61,570-byte notes file and a `docs/.gitignore`; then, left
uncommitted, an edit to `README`, an untracked `scratch.txt`, and `target/` and `docs/drafts/`,
which the two `.gitignore`s leave out. Calls: `_yi/read` of every folder the phone walks and of
each `.gitignore` one lists, of the notes file in 51,200-byte pages as the phone pages it and of
its last byte as the phone checks it, of a missing file, and `_yi/branch_diff` with `worktree`.

far-changes.jsonl: `main` with six files and `diff.renames=copies` set, then `topic` with an edited
rename, a pure rename, a rename under `d{1}/`, a copy of an edited file, a new `café.md`, a new
file named `a => b`, an edited `docs/naïve.txt` and an edited binary `pic.bin`; then, left
uncommitted, an edit to the renamed file and one untracked file. Calls: `_yi/branch_diff` with `worktree`, then without it, as a host older
than the parameter answers. Paths are replaced as fixtures/wire/README.md says.

far-commits.jsonl: the changes project again. Calls: `_yi/branch_diff` with `worktree`, as the
phone reads it first, `_yi/commits` for the first page, then with
`commit` naming the newest commit listed, for its patch.

A name after WORK records only that fixture: `far_sources.py WORK far-commits`.
"""
import json, os, shutil, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/journeys/daily"))
import run as daily  # noqa: E402

PAGE = 51_200
DATE = "2026-12-01T12:00:00Z"
# 61,570 bytes, its 51,200th byte inside an `é`: the first page ends a byte short of the cap.
NOTES = "# The log\n" + "".join(f"line {n:05}: rate limits é\n" for n in range(2_280))
LINES = "".join(f"line {n}\n" for n in range(1, 11))


def git(folder, *args):
    env = dict(os.environ, GIT_AUTHOR_DATE=DATE, GIT_COMMITTER_DATE=DATE,
               GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1")
    who = ["-c", "user.name=far", "-c", "user.email=far@example.invalid"]
    subprocess.run(["git", "-C", str(folder), *who, *args], check=True, env=env)


def files_project(folder):
    (folder / "src").mkdir(parents=True)
    (folder / "docs").mkdir()
    git(folder, "init", "-q", "-b", "main")
    (folder / ".gitignore").write_text("target/\n")
    (folder / "README").write_text("seed\n")
    (folder / "src/lib.rs").write_text("pub fn one() -> u32 {\n    1\n}\n")
    (folder / "docs/old.md").write_text("# Old\n\ngone soon\n")
    git(folder, "add", "-A")
    git(folder, "commit", "-qm", "Seed")
    git(folder, "checkout", "-qb", "rate-limit")
    (folder / "src/lib.rs").write_text("pub fn one() -> u32 {\n    2\n}\n\npub mod limit;\n")
    (folder / "src/limit.rs").write_text("pub const PER_MINUTE: u32 = 60;\n")
    (folder / "docs/old.md").unlink()
    (folder / "docs/read me.md").write_text("Uploads are limited.\n")
    (folder / "docs/.gitignore").write_text("drafts/\n")
    (folder / "notes.txt").write_text(NOTES)
    git(folder, "add", "-A")
    git(folder, "commit", "-qm", "Limit uploads")
    (folder / "README").write_text("seed\nand more\n")
    (folder / "scratch.txt").write_text("loose\n")
    (folder / "target").mkdir()
    (folder / "target/junk.o").write_text("x")
    (folder / "docs/drafts").mkdir()
    (folder / "docs/drafts/wip.md").write_text("not yet\n")


def changes_project(folder):
    (folder / "src").mkdir(parents=True)
    (folder / "docs").mkdir()
    git(folder, "init", "-q", "-b", "main")
    git(folder, "config", "diff.renames", "copies")
    (folder / "d{1}").mkdir()
    (folder / "src/a.rs").write_text(LINES)
    (folder / "src/same.rs").write_text("unchanged\n")
    (folder / "src/keep.rs").write_text(LINES.replace("line", "kept"))
    (folder / "d{1}/x.txt").write_text(LINES.replace("line", "row"))
    (folder / "pic.bin").write_bytes(bytes([0, 1, 2, 0]))
    (folder / "docs/naïve.txt").write_text("hi\n")
    git(folder, "add", "-A")
    git(folder, "commit", "-qm", "Seed")
    git(folder, "checkout", "-qb", "topic")
    git(folder, "mv", "src/a.rs", "src/b.rs")
    (folder / "src/b.rs").write_text(LINES.replace("line 5\n", "line five\n"))
    git(folder, "mv", "src/same.rs", "src/moved.rs")
    (folder / "café.md").write_text("neu\n")
    git(folder, "mv", "d{1}/x.txt", "d{1}/y.txt")
    (folder / "src/copy.rs").write_text(LINES.replace("line", "kept"))
    (folder / "src/keep.rs").write_text(LINES.replace("line", "kept") + "kept 11\n")
    (folder / "a => b").write_text("odd\n")
    (folder / "pic.bin").write_bytes(bytes([0, 3, 4, 0]))
    (folder / "docs/naïve.txt").write_text("hi\nbye\n")
    git(folder, "add", "-A")
    git(folder, "commit", "-qm", "Rename and add")
    (folder / "src/b.rs").write_text(LINES.replace("line 5\n", "line five\n") + "line 11\n")
    (folder / "loose.txt").write_text("untracked\n")


def read(wire, session, address, offset=None, limit=None):
    params = {"sessionId": session, "address": address}
    if offset is not None:
        params |= {"offset": offset, "limit": limit}
    n = wire.send("_yi/read", params)
    answer = wire.until(lambda f: f.get("id") == n and "method" not in f)
    return answer.get("result", answer.get("error"))


def walk(wire, session):
    """Every folder the phone reads and each `.gitignore` one lists; the ignored are known here."""
    folders = [""]
    while folders:
        here = folders.pop(0)
        listed = read(wire, session, f"local://{here}/" if here else "local://.")
        names = listed["text"].split("\n")
        if ".gitignore" in names:
            read(wire, session, f"local://{here}/.gitignore" if here else "local://.gitignore", 1, PAGE)
        for name in names:
            if name.endswith("/") and name not in ("target/", "drafts/"):
                folders.append(f"{here}/{name.rstrip('/')}" if here else name.rstrip("/"))


def files_calls(wire, session):
    walk(wire, session)
    offset = 1
    while offset is not None:
        offset = read(wire, session, "local://notes.txt", offset, PAGE).get("next")
    read(wire, session, "local://notes.txt", len(NOTES.encode()), 4)
    read(wire, session, "local://src/lib.rs", 1, PAGE)
    read(wire, session, "local://docs/read%20me.md", 1, PAGE)
    read(wire, session, "local://missing.txt", 1, PAGE)
    wire.request("_yi/branch_diff", {"sessionId": session, "worktree": True})


def changes_calls(wire, session):
    wire.request("_yi/branch_diff", {"sessionId": session, "worktree": True})
    wire.request("_yi/branch_diff", {"sessionId": session})


def commits_calls(wire, session):
    wire.request("_yi/branch_diff", {"sessionId": session, "worktree": True})
    listed = wire.request("_yi/commits", {"sessionId": session, "skip": 0})
    wire.request("_yi/commits", {"sessionId": session, "commit": listed["commits"][0]["sha"]})


def record(work, home, sock, name, make, calls):
    folder = work / name
    make(folder)
    log = []
    wire = daily.LoggedWire(sock, log)
    session = wire.request("session/new", {"cwd": str(folder), "mcpServers": []})["sessionId"]
    calls(wire, session)
    wire.close()
    text = "\n".join(json.dumps(line, ensure_ascii=False) for line in log) + "\n"
    text = text.replace(str(folder), "$PROJECT").replace(str(home), "$HOME")
    (ROOT / f"fixtures/wire/{name}.jsonl").write_text(text)


def main():
    work = Path(sys.argv[1])
    if work.exists():
        shutil.rmtree(work)
    home = work / "home"
    (home / ".yi").mkdir(parents=True)
    # A lane would serve the session from a checkout of `main`, not the branch made here.
    (home / ".yi/config.json").write_text(json.dumps({"lanes": {"enabled": False}}))
    sock = home / "yi.sock"
    server = daily.serve(work, home, sock, ["--confirm"])
    fixtures = [
        ("far-sources", files_project, files_calls),
        ("far-changes", changes_project, changes_calls),
        ("far-commits", changes_project, commits_calls),
    ]
    only = sys.argv[2:]
    try:
        for name, make, calls in fixtures:
            if not only or name in only:
                record(work, home, sock, name, make, calls)
    finally:
        daily.harness.stop_server(server)


main()
