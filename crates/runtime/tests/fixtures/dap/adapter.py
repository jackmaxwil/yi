"""A scripted debug adapter for tests, `$ROOT` standing for the folder the program runs in. `replay
<file>` plays a recorded exchange back over stdio and `serve <file> <socket>` over a server's
connections, naming itself as the program: the recorded number may be anyone's by now. `record <log>
<adapter...>` and `record-server <log> <server...> <socket>` sit before a real one and write the
exchange down. `act [pid]` is a small debugger with one paused program, its own or the one named."""
import json
import os
import socket
import subprocess
import sys
import threading
import time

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
            if "systemProcessId" in (msg.get("body") or {}):
                msg["body"]["systemProcessId"] = os.getpid()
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


class Act:
    """One thread in `take`, called by `main`, stopped at the first breakpoint of the file. It says
    no as `lldb-dap` does, with its reason in the body alone, and holds back what a test waits to have in flight."""

    def __init__(self, named=None):
        self.named = named and int(named)
        self.seq, self.held, self.n, self.runs, self.deaf = 0, [], 0, 0, False
        self.lines, self.path, self.asked, self.words, self.program = [], "probe.c", {}, {}, None
        self.vars = {"left": 0, "box": "{…}", "xs": "Array(200)"}

    def send(self, **msg):
        self.seq += 1
        write(sys.stdout.buffer, {"seq": self.seq, **msg})

    def event(self, event, **body):
        self.send(type="event", event=event, body=body)

    def answer(self, to, why=None, **body):
        told = {"message": None, "body": {"error": {"format": why, "id": 3, "showUser": True}}} if why else {"body": body}
        self.send(type="response", request_seq=to["seq"], command=to["command"], success=not why, **told)

    def stopped(self, reason):
        self.event("stopped", reason=reason, threadId=1, hitBreakpointIds=[1] if self.lines else [])

    def initialize(self, to):
        self.answer(to, supportsConfigurationDoneRequest=True, supportsLogPoints=True)

    def launch(self, to):
        self.asked = to
        self.event("initialized")

    attach = launch

    def setBreakpoints(self, to):
        """Line 1 has no code, so what is set there is on line 2; past line 29 there is none."""
        while self.held:
            asked, held = self.held.pop(0)
            self.answer(asked, variables=held)
        self.path = to["arguments"]["source"]["path"]
        self.lines = [max(2, mark["line"]) for mark in to["arguments"]["breakpoints"]]
        marks = [{"id": n, "verified": at < 30, "line": at} for n, at in enumerate(self.lines, 1)]
        self.answer(to, breakpoints=marks)

    def configurationDone(self, to):
        self.answer(to)
        self.answer(self.asked)
        pid = self.asked["arguments"].get("pid") or self.named
        if not pid:
            # Its own group, as `lldb` and `debugpy` give one, with a child of its own in it.
            far = {"stdin": subprocess.DEVNULL, "stdout": subprocess.PIPE, "start_new_session": True}
            self.program = subprocess.Popen(["sh", "-c", "sleep 600 & echo $!; wait"], **far)
            self.vars["child"], pid = int(self.program.stdout.readline()), self.program.pid
        self.event("process", name="probe", systemProcessId=pid)
        self.stopped("breakpoint")

    def threads(self, to):
        self.answer(to, threads=[{"id": 2, "name": "idle"}, {"id": 1, "name": "one"}, {"id": 3, "name": "ended"}])

    def stackTrace(self, to):
        if to["arguments"]["threadId"] == 3:
            return self.answer(to, "no such thread")
        line = self.lines[0] if self.lines else 9
        at = [("take", line), ("main::h0123456789abcdef", 3)]
        source = {"path": self.path}
        frames = [{"id": n, "name": name, "line": line, "source": source} for n, (name, line) in enumerate(at, 1)]
        self.answer(to, stackFrames=frames, totalFrames=2)

    def scopes(self, to):
        ref = to["arguments"]["frameId"]
        self.answer(to, scopes=[{"name": "Locals", "presentationHint": "locals", "variablesReference": ref}])

    def variables(self, to):
        ask = to["arguments"]
        ref, first = ask["variablesReference"], ask.get("start", 0)
        plain = lambda name, value: {"name": name, "value": str(value), "type": "kind", "variablesReference": 0}
        if ref == 1:
            held = [plain(name, value) for name, value in self.vars.items()]
            held[1]["variablesReference"] = 10
            held[2] |= {"variablesReference": 20, "indexedVariables": 200, "namedVariables": 1}
        elif ref == 2:
            held = [plain("left", 1000)]
        elif ref == 10:
            held = [plain("a", 1), {**plain("spend", "(...)"), "variablesReference": 11}]
            held[1]["presentationHint"] = {"lazy": True}
            if "hold" in self.words:
                return self.held.append((to, held))
        elif ref == 11:
            self.runs += 1
            held = [plain("got", 7)]
        elif ask.get("filter") == "named":
            held = [plain("label", "'mine'")]
        else:
            last = first + (ask.get("count") or 200)
            held = [{**plain(str(n), n), "evaluateName": f"xs[{n}]"} for n in range(first, min(200, last))]
        self.answer(to, variables=held)

    def evaluate(self, to):
        text = to["arguments"]["expression"]
        name, _, value = text.partition(" = ")
        said = {"runs": self.runs, "lines": self.lines, "ran": json.dumps(self.asked["arguments"], ensure_ascii=False)}
        said |= {f"xs[{n}]": n for n in range(200)}
        if text not in {**self.vars, **said, "flood": 0, "exit": 0} and not value:
            return self.answer(to, f"no {text} here")
        if value:
            self.vars[name] = self.words[name] = value
        elif text == "flood":
            for n in range(400):
                self.event("output", output=f"line {n} of one that never stops {'é' * 400}\n" * 20)
                time.sleep(0.002)
        elif text == "exit":
            self.event("exited", exitCode=0)
            self.event("terminated")
        self.answer(to, result=str({**self.vars, **said, "flood": "over", "exit": "bye"}.get(text, value)), variablesReference=0)

    def next(self, to):
        self.answer(to, "cannot step here")

    def stepIn(self, to):
        self.answer(to)
        self.stopped("step")

    def __getattr__(self, name):
        if name != "continue":
            raise AttributeError(name)
        return lambda to: (self.answer(to), self.stopped("breakpoint"))

    def disconnect(self, to):
        if "cwd" in self.asked["arguments"]:
            with open(self.asked["arguments"]["cwd"] + "/left", "w") as f:
                json.dump(to["arguments"], f)
        if "deaf" not in self.words:
            if self.program:
                self.program.kill()
                self.event("exited", exitCode=-self.program.wait())
                self.event("terminated")
            self.answer(to)
            sys.exit()


def act(*named):
    acts = Act(*named)
    while (to := read(sys.stdin.buffer)) is not None:
        getattr(acts, to["command"])(to)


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
    elif verb == "act":
        act(*args)
    elif verb == "record":
        record(args[0], args[1:])
    else:
        record_server(args[0], args[1:-1], args[-1])
