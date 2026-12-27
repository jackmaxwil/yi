#!/usr/bin/env python3
"""Records a turn that writes files, against a real `yi serve` on faux/faux-1.

Usage: chat_edits.py WORK [answer|turns|spec] (keep it short: the socket lives there). A git project and a
checkout of it beside it; the project's worker is swapped for one fed a cassette whose turn writes
notes.txt, writes it again changed, and writes lane.txt in the checkout. Every frame of the turn's
connection goes to fixtures/wire/chat-edits.jsonl, the paths replaced as that folder's README says.
With `answer` the turn is one `answer` call, and the frames go to answer-call.jsonl. With `turns`
three prompts write a file, change it with `edit`, and read it and the README, which only has a
namesake written in a folder; the frames go to edit-turns.jsonl. With `spec` one prompt lists a TODO in three groups and freezes a
spec of four requests, turned down once for a file outside the project, then checks it with one
request missing; the frames go to spec-todo.jsonl.
"""
import json, shutil, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
KIND = "".join(sys.argv[2:])
NAMES = {"": "chat-edits", "answer": "answer-call", "turns": "edit-turns", "spec": "spec-todo"}
OUT = ROOT / "fixtures/wire" / f"{NAMES[KIND]}.jsonl"
sys.path.insert(0, str(ROOT / "tests/journeys/daily"))
import run as daily  # noqa: E402

USAGE = {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0,
         "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}}


def reply(content, stop):
    return {"role": "assistant", "content": content, "api": "faux", "provider": "faux",
            "model": "faux-1", "usage": USAGE, "stopReason": stop, "timestamp": 0}


def call(id, name, arguments):
    return reply([{"type": "toolCall", "id": id, "name": name, "arguments": arguments}], "toolUse")


def write(id, path, content):
    return call(id, "write", {"path": path, "content": content})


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
        if got.get("method") == "session/request_permission":
            answer = {"outcome": {"outcome": "selected", "optionId": "allow_once"}}
            line = {"jsonrpc": "2.0", "id": got["id"], "result": answer}
            self.sock.sendall(json.dumps(line).encode() + b"\n")
            self.log.append({"dir": "send", "frame": line})
        return got


CHECKS = [("Threads:", "both threads at the cut named, with the staged count and both agent ids"),
          ("Finished:", "finished work named: the PRs, the combined build, the shared-feeds head, both decisions"),
          ("To do:", "outstanding work itemised, including what was never started"),
          ("Unsure:", "unverified PR state, the unpushed head, the unclaimed settle line, the unchecked issue")]


def spec():
    """The turn of `spec`: every step a tool call, the slow ones asleep long enough to be timed."""
    lines = [f'grep -q "{word}" report.md 2>/dev/null && echo "ok {n} - R{n} {says}" || echo "not ok {n} - R{n} {says}"'
             for n, (word, says) in enumerate(CHECKS, 1)]
    phases = [{"name": "Locate", "items": ["Find the session", "Find its last commit"]},
              {"name": "Reconstruct", "items": ["Read the end of the session", "Read the staged files",
                                                "List what was finished", "List what was left"]},
              {"name": "Report", "items": ["Hand back the four items with evidence and ambiguities named",
                                           "Freeze the spec check and land the report artifact"]},
              {"name": "Land", "items": ["Commit the report"]}]
    asked = ["The task in progress at the end", "What was finished before that", "What was still to do",
             "Anything ambiguous about the stopping point, such as an edit that may have been applied "
             "without being confirmed"]

    def freeze(id, path):
        return call(id, "spec", {"op": "freeze", "requirements": asked, "artifacts": [path], "check": "sh check.sh"})

    report = "Threads: two.\nTo do: three things.\nUnsure: one edit.\n"
    return [call("t1", "todo", {"op": "init", "phases": phases}),
            call("b1", "bash", {"command": "sleep 2; git log --oneline | head -1"}),
            call("t2", "todo", {"op": "done", "phase": "Locate", "evidence": "`git log` names the commit"}),
            write("w1", "check.sh", "#!/bin/sh\n" + "\n".join(lines) + "\n"),
            freeze("s1", "../report.md"), freeze("s2", "report.md"),
            call("b2", "bash", {"command": "sleep 3; git status --short"}),
            call("t3", "todo", {"op": "done", "phase": "Reconstruct", "evidence": "`git status` lists the files"}),
            write("w2", "report.md", report),
            call("t4", "todo", {"op": "done", "label": phases[2]["items"][0], "evidence": "`report.md` holds them"}),
            call("s3", "spec", {"op": "run"}),
            reply([{"type": "text", "text": "One of the four is still missing from the report: the finished work."}], "stop"),
            write("w3", "report.md", report + "Finished: the build.\n"),
            call("s4", "spec", {"op": "run"}),
            reply([{"type": "text", "text": "All four are in the report."}], "stop")]


def main():
    work = Path(sys.argv[1])
    if work.exists():
        shutil.rmtree(work)
    home = work / "home"
    home.mkdir(parents=True)
    folder = daily.project(work)
    lane = work / "lane"
    subprocess.run(["git", "-C", str(folder), "worktree", "add", "-q", "-b", "yi/lane", str(lane)], check=True)
    cassette = work / "cassette.jsonl"
    turn = [write("w1", "notes.txt", "one\ntwo\n"), write("w2", "notes.txt", "one\nthree\n"),
            write("w3", str(lane / "lane.txt"), "kept apart\n"), reply([{"type": "text", "text": "done"}], "stop")]
    prompts = ["write the notes"]
    if KIND == "turns":
        done = turn[-1]
        turn = [write("w1", "größe.txt", "one\ntwo\n"), done,
                call("e1", "edit", {"patch": "[größe.txt]\nPUT >$:\n+three"}), done,
                call("r1", "read", {"path": "größe.txt"}), call("r2", "read", {"path": "README"}),
                write("w2", "sub/README", "another\n"), done]
        prompts += ["add a line", "read it back"]
    if KIND == "answer":
        text = "The `retry` gate waits **two** seconds, then asks again.\n\n- It gives up after five tries.\n- Café ☕ is kept whole."
        turn = [call("a1", "answer", {"summary": "Done: the retry gate is in.", "text": text})]
    if KIND == "spec":
        turn, prompts = spec(), ["Hand back, item by item: the task in progress at the end, what was finished "
                                 "before that, what was still to do, and anything ambiguous about the stopping point."]
    cassette.write_text("\n".join(json.dumps(line) for line in turn) + "\n")
    worker = work / "worker.sh"
    worker.write_text(f'#!/bin/sh\nexec yi "$@" --faux "{cassette}"\n')
    worker.chmod(0o755)
    sock = home / "yi.sock"
    server = daily.serve(work, home, sock, [])
    log = []
    try:
        rig = daily.Wire(sock)
        daily.WORKER = worker
        daily.rig(rig, folder)
        rig.close()
        wire = Logged(sock, log)
        session = wire.request("session/new", {"cwd": str(folder), "mcpServers": []})["sessionId"]
        for words in prompts:
            wire.send("session/prompt", {"sessionId": session, "prompt": [{"type": "text", "text": words}]})
            wire.until(daily.idle)
        wire.close()
    finally:
        daily.harness.stop_server(server)
    text = "\n".join(json.dumps(line, ensure_ascii=False) for line in log) + "\n"
    text = text.replace(str(lane), "$LANE").replace(str(folder), "$PROJECT").replace(str(home), "$HOME")
    OUT.write_text(text)


main()
