#!/usr/bin/env python3
"""Records a far client listing the host's folders before it has a session, against a real `yi serve`.

Usage: far_folders.py WORK (keep it short: the socket lives there). The server's home holds
`src/` with `atlas-api/`, `Écoles/` and a hidden `.cache/`, `Documents/`, a hidden `.config/` and
a file `notes.txt`. One connection, no session: `_yi/folders` with no path (the home), of
`$HOME/src`, of `$HOME` again (the way back up) and of `$HOME/gone` (refused -32602). Every frame
both ways goes to fixtures/wire/far-folders.jsonl, the home replaced by `$HOME`.
"""
import json, shutil, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/journeys/daily"))
import run as daily  # noqa: E402


def main():
    work = Path(sys.argv[1])
    if work.exists():
        shutil.rmtree(work)
    home = work / "home"
    (home / ".yi").mkdir(parents=True)
    (home / ".yi/config.json").write_text(json.dumps({"lanes": {"enabled": False}}))
    for folder in ["src/atlas-api", "src/Écoles", "src/.cache", "Documents", ".config"]:
        (home / folder).mkdir(parents=True)
    (home / "notes.txt").write_text("a file is not a folder\n")
    server = daily.serve(work, home, work / "yi.sock", ["--confirm"])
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
        wire.__init__(work / "yi.sock")
        for params in [{}, {"path": str(home / "src")}, {"path": str(home)}, {"path": str(home / "gone")}]:
            n = wire.send("_yi/folders", params)
            wire.until(lambda f: f.get("id") == n and "method" not in f)
        wire.close()
    finally:
        daily.harness.stop_server(server)
    text = "\n".join(json.dumps(line, ensure_ascii=False) for line in log) + "\n"
    (ROOT / "fixtures/wire/far-folders.jsonl").write_text(text.replace(str(home), "$HOME"))


main()
