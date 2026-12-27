#!/usr/bin/env python3
"""A scripted language server for the lsp source's tests: replays the exchange in a JSON file.

The script maps a method to a list of steps; each message of that method takes the next one
(the last repeats). A step may hold: "result" (answer it), "echo" (answer a hover with the
position it asked for), "hold" (answer nothing yet), "release" (first answer every held
request with this result), "notify" (messages to send after), "progress" (so many reports of it
0.3 s apart, before its answer), "raw" (bytes to write), "exit",
"ignore". A top-level "linger" outlives its input closing; "helper" starts a process of its own,
in a group of its own for "apart", and writes its pid to .fake.helper; "say" is its last line of errors. It writes its pid to
.fake.pid and at the end of .fake.pids, and the initializationOptions it was given to .fake.init;
in the restricted box all of these are in its own temporary folder.
"$ROOT" in what is sent is the root uri the client gave, and "$READ" what the file a step names
in "read" holds, or "refused".
"""

import json
import os
import subprocess
import sys
import time


def read():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        name, _, value = line.decode().partition(":")
        if name.lower() == "content-length":
            length = int(value)
    return json.loads(sys.stdin.buffer.read(length))


ROOT = [""]
READ = ["refused"]


def write(message):
    body = json.dumps(message).replace("$ROOT", ROOT[0]).replace("$READ", READ[0]).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


def leave(name, text, mode="w"):
    """What a test reads back; a server in the restricted box cannot write to the folder."""
    try:
        with open(name, mode) as f:
            f.write(text)
    except PermissionError:
        with open(os.path.join(os.environ["TMPDIR"], name), mode) as f:
            f.write(text)


def main():
    with open(sys.argv[1]) as f:
        script = json.load(f)
    leave(".fake.pid", str(os.getpid()))
    leave(".fake.pids", "%d\n" % os.getpid(), "a")
    if script.get("say"):
        print(script["say"], file=sys.stderr, flush=True)
    if script.get("helper"):
        helper = subprocess.Popen(["sleep", "600"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                  start_new_session=script["helper"] == "apart")
        leave(".fake.helper", str(helper.pid))
    taken, held = {}, []
    while True:
        message = read()
        if message is None:
            if script.get("linger"):
                time.sleep(60)
            return 0
        method = message.get("method")
        leave(".fake.methods", (method or "") + "\n", "a")
        if method == "initialize":
            ROOT[0] = message["params"]["rootUri"]
            leave(".fake.init", json.dumps(message["params"].get("initializationOptions")))
        if method == "textDocument/didChange":
            leave(".fake.changes", json.dumps(message) + "\n", "a")
        steps = script.get(method)
        if method == "exit" and not steps:
            return 0
        if not steps:
            if "id" in message and method == "textDocument/diagnostic":
                write({"jsonrpc": "2.0", "id": message["id"],
                       "error": {"code": -32601, "message": "method not found"}})
            elif "id" in message and method is not None:
                write({"jsonrpc": "2.0", "id": message["id"], "result": None})
            continue
        n = taken.get(method, 0)
        taken[method] = n + 1
        step = steps[min(n, len(steps) - 1)]
        if step.get("record"):
            leave(".fake.requests", json.dumps(message) + "\n", "a")
        if step.get("ignore"):
            continue
        if "read" in step:
            try:
                with open(step["read"]) as f:
                    READ[0] = f.read()
            except OSError:
                READ[0] = "refused"
        if "exit" in step:
            return step["exit"]
        if "raw" in step:
            sys.stdout.buffer.write(step["raw"].encode())
            sys.stdout.buffer.flush()
        if "release" in step:
            for old in held:
                write({"jsonrpc": "2.0", "id": old, "result": step["release"]})
            held.clear()
        for _ in range(step.get("progress", 0)):
            time.sleep(0.3)
            token = message["params"].get("workDoneToken")
            write({"jsonrpc": "2.0", "method": "$/progress",
                   "params": {"token": token, "value": {"kind": "report"}}})
        if step.get("hold"):
            held.append(message["id"])
        elif step.get("echo"):
            at = message["params"]["position"]
            text = "line %d character %d" % (at["line"], at["character"])
            write({"jsonrpc": "2.0", "id": message["id"],
                   "result": {"contents": {"kind": "markdown", "value": text}}})
        elif "error" in step:
            write({"jsonrpc": "2.0", "id": message["id"], "error": step["error"]})
        elif "result" in step and "id" in message:
            write({"jsonrpc": "2.0", "id": message["id"], "result": step["result"]})
        for note in step.get("notify", []):
            write(note)


if __name__ == "__main__":
    sys.exit(main())
