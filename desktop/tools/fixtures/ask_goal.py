#!/usr/bin/env python3
"""Records a goal and a turn that ends on two ask_user calls, against a real `yi serve`.

Usage: ask_goal.py WORK. Starts `yi serve --model faux/faux-1` in WORK (keep it short: the socket
lives there), swaps the project's worker for the real `yi acp` fed
fixtures/wire/ask-goal.reply.jsonl, then on a fresh connection: session/new, a prompt the cassette
answers with three read-only calls and two `ask_user` calls, both answers as the next prompt, then
`_yi/goal` create. The goal comes last: an active goal turned the answer's prompt into its own
continuation, and the answer was lost. Every frame both ways goes to fixtures/wire/ask-goal.jsonl,
the paths replaced as that folder's README says.
"""
import json, shutil, sys, time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
REPLY = ROOT / "fixtures/wire/ask-goal.reply.jsonl"
OUT = ROOT / "fixtures/wire/ask-goal.jsonl"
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


def main():
    work = Path(sys.argv[1])
    if work.exists():
        shutil.rmtree(work)
    home = work / "home"
    home.mkdir(parents=True)
    daily.WORKER = work / "worker.sh"
    daily.WORKER.write_text(f'#!/bin/sh\nexec yi "$@" --faux "{REPLY}"\n')
    daily.WORKER.chmod(0o755)
    folder = daily.project(work)
    (folder / "notes.md").write_text("the reader caches each page for a second\n")
    sock = home / "yi.sock"
    server = daily.serve(work, home, sock, ["--confirm"])
    try:
        daily.rig(daily.Wire(sock), folder)
        log = []
        wire = Logged(sock, log)
        session = wire.request("session/new", {"cwd": str(folder), "mcpServers": []})["sessionId"]
        # The second prompt is what the app's question card sends for two answers.
        answer = ("Keep the reader's cache, or drop it? → Keep the cache\n"
                  "How stale may a read be? → One second")
        for prompt in ["find what slows the reader", answer]:
            wire.send("session/prompt", {"sessionId": session,
                                         "prompt": [{"type": "text", "text": prompt}]})
            wire.until(daily.idle)
        wire.request("_yi/goal", {"sessionId": session, "action": "create",
                                  "objective": "Make the reader keep up with the notebook",
                                  "tokenBudget": 200000})
        time.sleep(0.5)
        wire.close()
    finally:
        daily.harness.stop_server(server)
    text = "\n".join(json.dumps(line, ensure_ascii=False) for line in log) + "\n"
    text = text.replace(str(folder), "$PROJECT").replace(str(home), "$HOME")
    OUT.write_text(text)


main()
