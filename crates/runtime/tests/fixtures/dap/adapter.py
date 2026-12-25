"""A scripted debug adapter for tests, `$ROOT` standing for the folder the program runs in. `replay <file>` plays a recorded exchange back over stdio and
`serve <file> <socket>` over a server's connections; `record <log> <adapter...>` and
`record-server <log> <server...> <socket>` sit before a real one and write the exchange down."""
import json
import os
import socket
import subprocess
import sys
import threading

# js-debug names every file Node loads, some 170 of them before the first stop.
NOISE = {"loadedSource", "module", "debugpySockets"}


def read(stream):
    length = None
    while True:
        line = stream.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        name, _, value = line.partition(b":")
        if name.strip().lower() == b"content-length":
            length = int(value)
    if length is None:
        return None
    body = stream.read(length)
    return json.loads(body) if len(body) == length else None


def write(stream, msg):
    body = json.dumps(msg).encode()
    stream.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    stream.flush()


def same(key, want, got, root):
    """Whether the client sent the argument the recording has; interpreters are found per machine."""
    if key in ("python", "runtimeExecutable"):
        return True
    want = json.loads(json.dumps(want["arguments"][key]).replace("$ROOT", root))
    return want == got.get("arguments", {}).get(key)


def play(path, link):
    """Each sent step waits for the client's own; an answer carries the number the client used."""
    with open(path, encoding="utf-8") as f:
        steps = [json.loads(line) for line in f if line.strip()]
    asked, root = {}, "$ROOT"
    for n, step in enumerate(steps, 1):
        kind, conn = step["dir"], step.get("conn", 0)
        if kind == "send":
            got, want = read(link(conn)[0]), step["msg"]
            names = [m and (m["type"], m.get("command")) for m in (got, want)]
            if names[0] != names[1]:
                sys.stderr.write(f"step {n}: wanted {want}, got {got}\n")
                sys.exit(3)
            asked[conn, want["seq"]] = got["seq"]
            root = got.get("arguments", {}).get("cwd", root)
            differs = [k for k in want.get("arguments", {}) if not same(k, want, got, root)]
            if differs:
                sys.stderr.write(f"step {n}: {differs} differ: wanted {want}, got {got}\n")
                sys.exit(3)
        elif kind == "recv":
            msg = json.loads(json.dumps(step["msg"]).replace("$ROOT", root))
            if "request_seq" in msg:
                msg["request_seq"] = asked[conn, msg["request_seq"]]
            write(link(conn)[1], msg)
        elif kind == "raw":
            link(conn)[1].write(step["text"].encode())
            link(conn)[1].flush()
        elif kind == "exit":
            sys.exit(step.get("code", 1))
    while read(link(0)[0]) is not None:
        pass


def serve(path, at):
    server = socket.socket(socket.AF_UNIX)
    server.bind(at)
    server.listen()
    print(f"Debug server listening at {at}", flush=True)
    links = []

    def link(conn):
        while len(links) <= conn:
            taken = server.accept()[0]
            links.append((taken.makefile("rb"), taken.makefile("wb"), taken))
        return links[conn]

    play(path, link)
    threading.Event().wait()


class Log:
    def __init__(self, path):
        self.file, self.lock, self.root = open(path, "w"), threading.Lock(), None

    def note(self, kind, conn, msg):
        if msg.get("event") in NOISE:
            return
        with self.lock:
            self.root = self.root or msg.get("arguments", {}).get("cwd")
            line = json.dumps({"dir": kind, "conn": conn, "msg": msg})
            self.file.write(line.replace(self.root or "$ROOT", "$ROOT") + "\n")
            self.file.flush()

    def pump(self, kind, conn, source, sink):
        while (msg := read(source)) is not None:
            self.note(kind, conn, msg)
            write(sink, msg)


def record(path, command):
    child, log = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE), Log(path)
    up = (("recv", 0, child.stdout, sys.stdout.buffer),)
    threading.Thread(target=log.pump, args=up[0], daemon=True).start()
    log.pump("send", 0, sys.stdin.buffer, child.stdin)
    child.stdin.close()
    child.wait(5)


def record_server(path, command, at):
    real = at + ".real"
    child, log = subprocess.Popen([*command, real], stdout=subprocess.PIPE), Log(path)
    child.stdout.readline()
    server = socket.socket(socket.AF_UNIX)
    server.bind(at)
    server.listen()
    print(f"Debug server listening at {at}", flush=True)
    conn = 0
    while True:
        near = server.accept()[0]
        far = socket.socket(socket.AF_UNIX)
        far.connect(real)
        for kind, a, b in (("send", near, far), ("recv", far, near)):
            ends = (kind, conn, a.makefile("rb"), b.makefile("wb"))
            threading.Thread(target=log.pump, args=ends, daemon=True).start()
        conn += 1


if __name__ == "__main__":
    verb, *args = sys.argv[1:]
    if verb == "replay":
        ends = (sys.stdin.buffer, sys.stdout.buffer)
        play(args[0], lambda _: ends)
    elif verb == "serve":
        serve(*args)
    elif verb == "record":
        record(args[0], args[1:])
    else:
        record_server(args[0], args[1:-1], args[-1])
