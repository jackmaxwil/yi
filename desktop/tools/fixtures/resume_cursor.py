#!/usr/bin/env python3
"""Records a resume that starts past zero, against a real `yi serve` on faux/faux-1.

Usage: resume_cursor.py WORK (keep it short: the socket lives there). Four connections, each
opened with `initialize`: the first makes a session in a git project and prompts `first question`;
the second resumes it from 0 as Desktop does, prompts `second question`, and closes the session so
the worker lets it go, as it does after an idle gap; the third resumes from the second's
`replayedTo`; the fourth resumes from 0, the whole branch to check the third against. Every frame
both ways goes to fixtures/wire/resume-cursor.jsonl, the paths replaced as that folder's README says.
"""
import json, shutil, sys, time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "fixtures/wire/resume-cursor.jsonl"
sys.path.insert(0, str(ROOT / "tests/journeys/daily"))
import run as daily  # noqa: E402


class Logged(daily.Wire):
    def __init__(self, path, log):
        self.log = log
        super().__init__(path)

    def send(self, method, params):
        n = super().send(method, params)
        self.log.append({"dir": "send", "frame": {"jsonrpc": "2.0", "id": n, "method": method, "params": params}})
        return n

    def frame(self, deadline):
        got = super().frame(deadline)
        self.log.append({"dir": "recv", "frame": got})
        return got


def resume(wire, session, folder, start):
    meta = {"yi": {"replayUpdates": False, "shows": True}}
    params = {"sessionId": session, "cwd": str(folder), "replayFrom": start, "_meta": meta}
    return wire.request("session/resume", params)["_meta"]["yi"]["replayedTo"]


def prompt(wire, session, text):
    wire.send("session/prompt", {"sessionId": session, "prompt": [{"type": "text", "text": text}]})
    wire.until(daily.idle)


def main():
    work = Path(sys.argv[1])
    if work.exists():
        shutil.rmtree(work)
    home = work / "home"
    home.mkdir(parents=True)
    folder = daily.project(work)
    sock = home / "yi.sock"
    server = daily.serve(work, home, sock, ["--confirm"])
    log = []
    try:
        wire = Logged(sock, log)
        session = wire.request("session/new", {"cwd": str(folder), "mcpServers": []})["sessionId"]
        prompt(wire, session, "first question")
        wire.close()
        wire = Logged(sock, log)
        cursor = resume(wire, session, folder, 0)
        prompt(wire, session, "second question")
        wire.request("session/close", {"sessionId": session})
        wire.close()
        for start in [cursor, 0]:
            wire = Logged(sock, log)
            resume(wire, session, folder, start)
            time.sleep(0.2)
            wire.close()
    finally:
        daily.harness.stop_server(server)
    text = "\n".join(json.dumps(line, ensure_ascii=False) for line in log) + "\n"
    text = text.replace(str(folder), "$PROJECT").replace(str(home), "$HOME")
    OUT.write_text(text)


main()
