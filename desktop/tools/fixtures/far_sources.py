#!/usr/bin/env python3
"""Records what a far client asks to fill Files, Code and Changes, against a real `yi serve`.

Usage: far_sources.py WORK (keep it short: the socket lives there). Makes the project the
phone's tests make again (fixed names and dates, so its commits keep their ids): `main` with a
seed, then `rate-limit` with one file changed, one added, one deleted, a file named with a space
and a 61,570-byte notes file, and an ignored `target/` left untracked; lanes are off, so the
session works in the project itself. Then one connection: `session/new` in it, `_yi/read` of
`.gitignore`, of every folder the phone walks, of the notes file in 51,200-byte pages as the phone
pages it, of a missing file, and `_yi/branch_diff`. Every frame both ways goes to
fixtures/wire/far-sources.jsonl, the paths replaced as that folder's README says.
"""
import json, os, shutil, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "fixtures/wire/far-sources.jsonl"
sys.path.insert(0, str(ROOT / "tests/journeys/daily"))
import run as daily  # noqa: E402

PAGE = 51_200
DATE = "2026-12-01T12:00:00Z"
# 61,570 bytes, its 51,200th byte inside an `é`: the first page ends a byte short of the cap.
NOTES = "# The log\n" + "".join(f"line {n:05}: rate limits é\n" for n in range(2_280))


def git(folder, *args):
    env = dict(os.environ, GIT_AUTHOR_DATE=DATE, GIT_COMMITTER_DATE=DATE)
    who = ["-c", "user.name=far", "-c", "user.email=far@example.invalid"]
    subprocess.run(["git", "-C", str(folder), *who, *args], check=True, env=env)


def project(work):
    folder = work / "project"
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
    (folder / "notes.txt").write_text(NOTES)
    git(folder, "add", "-A")
    git(folder, "commit", "-qm", "Limit uploads")
    (folder / "target").mkdir()
    (folder / "target/junk.o").write_text("x")
    return folder


def read(wire, session, address, offset=None, limit=None):
    params = {"sessionId": session, "address": address}
    if offset is not None:
        params |= {"offset": offset, "limit": limit}
    n = wire.send("_yi/read", params)
    answer = wire.until(lambda f: f.get("id") == n and "method" not in f)
    return answer.get("result", answer.get("error"))


def main():
    work = Path(sys.argv[1])
    if work.exists():
        shutil.rmtree(work)
    home = work / "home"
    (home / ".yi").mkdir(parents=True)
    # A lane would serve the session from a checkout of `main`, not the branch made here.
    (home / ".yi/config.json").write_text(json.dumps({"lanes": {"enabled": False}}))
    folder = project(work)
    sock = home / "yi.sock"
    server = daily.serve(work, home, sock, ["--confirm"])
    log = []
    try:
        wire = daily.Wire.__new__(daily.Wire)
        frame, send = daily.Wire.frame, daily.Wire.send

        def logged_frame(deadline):
            got = frame(wire, deadline)
            log.append({"dir": "recv", "frame": got})
            return got

        def logged_send(method, params):
            n = send(wire, method, params)
            log.append({"dir": "send", "frame": {"jsonrpc": "2.0", "id": n, "method": method, "params": params}})
            return n

        wire.frame, wire.send = logged_frame, logged_send
        wire.__init__(sock)
        session = wire.request("session/new", {"cwd": str(folder), "mcpServers": []})["sessionId"]
        read(wire, session, "local://.gitignore", 1, PAGE)
        folders = [""]
        while folders:
            here = folders.pop(0)
            listed = read(wire, session, f"local://{here or '.'}" + ("/" if here else ""))
            for name in listed["text"].split("\n"):
                if name.endswith("/") and name != "target/":
                    folders.append(here + ("/" if here else "") + name.rstrip("/"))
        offset = 1
        while offset is not None:
            offset = read(wire, session, "local://notes.txt", offset, PAGE).get("next")
        read(wire, session, "local://src/lib.rs", 1, PAGE)
        read(wire, session, "local://docs/read%20me.md", 1, PAGE)
        read(wire, session, "local://missing.txt", 1, PAGE)
        wire.request("_yi/branch_diff", {"sessionId": session})
        wire.close()
    finally:
        daily.harness.stop_server(server)
    text = "\n".join(json.dumps(line, ensure_ascii=False) for line in log) + "\n"
    text = text.replace(str(folder), "$PROJECT").replace(str(home), "$HOME")
    OUT.write_text(text)


main()
