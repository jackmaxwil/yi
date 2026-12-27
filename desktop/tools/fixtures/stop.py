#!/usr/bin/env python3
"""Records a turn stopped while its approval waits, against a real `yi serve`.

Usage: stop.py WORK. Starts `yi serve --model faux/faux-1 --confirm` in WORK (keep it short: the
socket lives there), swaps the project's worker for the daily journeys' cassette worker, then on a
fresh connection: session/new, a prompt whose bash call asks, `session/cancel` as the app sends it
(a call), the ask answered `cancelled`, and the stream until the thread is idle. Every frame both
ways goes to fixtures/wire/stop.jsonl, the paths replaced as that folder's README says.
"""
import json, shutil, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "fixtures/wire/stop.jsonl"
sys.path.insert(0, str(ROOT / "tests/journeys/daily"))
import run as daily  # noqa: E402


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
        daily.rig(daily.Wire(sock), folder)
        wire = daily.LoggedWire(sock, log)
        session = wire.request("session/new", {"cwd": str(folder), "mcpServers": []})["sessionId"]
        wire.send("session/prompt", {"sessionId": session,
                                     "prompt": [{"type": "text", "text": "run the command"}]})
        ask = wire.until(lambda f: f.get("method") == "session/request_permission")
        waits = lambda f: f.get("params", {}).get("update", {}).get("state") == "requires_action"
        wire.until(waits)
        wire.send("session/cancel", {"sessionId": session})
        answer = {"jsonrpc": "2.0", "id": ask["id"], "result": {"outcome": {"outcome": "cancelled"}}}
        wire.sock.sendall(json.dumps(answer).encode() + b"\n")
        log.append({"dir": "send", "frame": answer})
        wire.until(daily.idle)
        wire.close()
    finally:
        daily.harness.stop_server(server)
    text = "\n".join(json.dumps(line, ensure_ascii=False) for line in log) + "\n"
    text = text.replace(str(folder), "$PROJECT").replace(str(home), "$HOME")
    OUT.write_text(text)


main()
