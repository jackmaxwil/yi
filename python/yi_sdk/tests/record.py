"""Record raw `yi acp` frame streams from the real binary on the stand-in model, for the fixtures.

Run from the repository root after `cargo build -p yi-cli` (it records target/debug/yi):
    python3 python/yi_sdk/tests/record.py
It writes tests/fixtures/<name>.jsonl, one `{"dir": "in"|"out", "frame": ...}` line per frame, with
no SDK code in the loop: the fixtures are the binary's own output, recorded before the parser."""
import contextlib, json, os, pathlib, shutil, signal, socket, subprocess, sys, time

import gateway

ROOT = pathlib.Path(__file__).resolve().parents[3]
FIXTURES = pathlib.Path(__file__).parent / "fixtures"
SCRATCH = ROOT / "target" / "yi-sdk-record"
BIN = str(ROOT / "target" / "debug" / "yi")
KEYS = ("ANTHROPIC_API_KEY", "OPENAI_API_KEY", "OPENROUTER_API_KEY", "EXA_API_KEY", "GEMINI_API_KEY")


def reply(text=None, tool=None, args=None, call="c1", spent=0, unknown=False):
    """`spent` gives the reply `spent` input and output tokens at a cent each."""
    content = [{"type": "toolCall", "id": call, "name": tool, "arguments": args or {}}] if tool \
        else [{"type": "text", "text": text}]
    cost = {"input": spent / 100, "output": spent / 100, "cacheRead": 0, "cacheWrite": 0, "total": spent / 50}
    usage = {"input": spent, "output": spent, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 2 * spent,
             "cost": cost, **({"unknown": True} if unknown else {})}
    return {"role": "assistant", "content": content, "api": "faux", "provider": "faux", "model": "faux-1",
            "usage": usage, "stopReason": "toolUse" if tool else "stop", "timestamp": 0}


class Client:
    """A raw client of `yi acp` on stdio, or of a running daemon when `socket` is given."""

    def __init__(self, place, log, flags=(), cassette=None, socket_path=None):
        self.log, self.n = log, 0
        if socket_path is not None:
            self.sock = socket.socket(socket.AF_UNIX)
            self.sock.settimeout(30)
            self.sock.connect(str(socket_path))
            self.r, self.w = self.sock.makefile("r", encoding="utf-8"), self.sock.makefile("w", encoding="utf-8")
            return
        args = [BIN, "acp", "--model", "faux/faux-1", "--here", "--cwd", str(place / "repo"), *flags]
        if cassette is not None:
            path = place / "cassette.jsonl"
            path.write_text("".join(json.dumps(line) + "\n" for line in cassette))
            args += ["--faux", str(path)]
        env = {k: v for k, v in os.environ.items() if k not in KEYS}
        env["HOME"] = str(place / "home")
        env["YI_KERNEL_VENV"] = str(ROOT / "target" / "tmp" / "drive-kernel-venv")
        self.p = subprocess.Popen(args, cwd=place / "repo", env=env, stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        self.r, self.w = self.p.stdout, self.p.stdin

    def send(self, frame):
        self.log.append({"dir": "out", "frame": frame})
        self.w.write(json.dumps(frame) + "\n")
        self.w.flush()

    def call(self, method, params):
        self.n += 1
        rid = f"r{self.n}"
        self.send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
        return self.until(lambda f: f.get("id") == rid and "method" not in f)

    def until(self, stop, answer=None):
        while True:
            line = self.r.readline()
            if not line:
                raise RuntimeError("yi acp closed its stream")
            frame = json.loads(line)
            self.log.append({"dir": "in", "frame": frame})
            if frame.get("method") == "session/request_permission" and answer:
                option = answer(frame["params"]) if callable(answer) else answer
                self.send({"jsonrpc": "2.0", "id": frame["id"],
                           "result": {"outcome": {"outcome": "selected", "optionId": option}}})
            if stop(frame):
                return frame

    def turn(self, sid, text, answer=None):
        self.ask(sid, text)
        ran = []

        def ended(f):
            u = (f.get("params") or {}).get("update") or {}
            if u.get("sessionUpdate") == "state_update":
                ran.append(u.get("state"))
                return u.get("state") == "idle" and "running" in ran
            return False
        self.until(ended, answer)

    def hang_up(self):
        for stream in (self.r, self.w, self.sock):
            stream.close()

    def ask(self, sid, text):
        self.n += 1
        self.send({"jsonrpc": "2.0", "id": f"r{self.n}", "method": "session/prompt",
                   "params": {"sessionId": sid, "prompt": [{"type": "text", "text": text}]}})

    def open(self):
        self.call("initialize", {"protocolVersion": 2})
        return self.call("session/new", {"cwd": self.p.args[6]})["result"]["sessionId"]

    def close(self, sid):
        self.call("session/close", {"sessionId": sid})
        self.p.stdin.close()
        try:
            self.p.wait(timeout=20)
        except subprocess.TimeoutExpired:
            self.p.kill()


def place(name):
    where = SCRATCH / name
    shutil.rmtree(where, ignore_errors=True)
    (where / "home" / ".yi").mkdir(parents=True)
    (where / "home" / ".yi" / "config.json").write_text('{"kernel":{"prewarm":false}}')
    (where / "repo").mkdir()
    (where / "repo" / "README.md").write_text("A scratch repository for the SDK fixtures.\n")
    git = ["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-C", str(where / "repo")]
    subprocess.run([*git, "init", "-q"], check=True)
    subprocess.run([*git, "add", "."], check=True)
    subprocess.run([*git, "commit", "-qm", "base"], check=True)
    return where


@contextlib.contextmanager
def serve(where):
    """A real `yi serve` on a private socket and home, its workers' model the loopback gateway."""
    server, providers = gateway.serve()
    config = {"kernel": {"prewarm": False}, "model": "loop/m1", "lanes": {"enabled": False}, "providers": providers}
    (where / "home" / ".yi" / "config.json").write_text(json.dumps(config))
    env = {k: v for k, v in os.environ.items() if k not in KEYS}
    env["HOME"] = str(where / "home")
    path = where / "yi.sock"
    daemon = subprocess.Popen([BIN, "serve", "--socket", str(path), "--session-dir", str(where / "sessions")],
                              env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL, start_new_session=True)
    try:
        for _ in range(500):
            with contextlib.suppress(OSError), socket.socket(socket.AF_UNIX) as probe:
                probe.connect(str(path))
                break
            time.sleep(0.01)
        yield path
    finally:
        os.killpg(daemon.pid, signal.SIGKILL)
        daemon.wait()
        server.shutdown()
        server.server_close()


def joined(sid):
    return {"jsonrpc": "2.0", "id": "j1", "method": "session/resume", "params": {"sessionId": sid}}


def started(socket_path, where, mode="ask"):
    """A person's client: a new session in `mode`, which a program then joins."""
    person = Client(where, [], socket_path=socket_path)
    person.call("initialize", {"protocolVersion": 2})
    sid = person.call("session/new", {"cwd": str(where / "repo"), "mcpServers": []})["result"]["sessionId"]
    person.call("session/set_config_option", {"sessionId": sid, "configId": "mode", "type": "id", "value": mode})
    return person, sid


def answered(person, option="allow_once", about=""):
    """The person answers the ask the program left, the first whose description holds `about`."""
    asked = person.until(lambda f: f.get("method") == "session/request_permission"
                         and about in f["params"].get("description", ""))
    person.send({"jsonrpc": "2.0", "id": asked["id"],
                 "result": {"outcome": {"outcome": "selected", "optionId": option}}})


def attach_ask(where, log):
    with serve(where) as path:
        person, sid = started(path, where)
        program = Client(where, log, socket_path=path)
        program.call("initialize", {"protocolVersion": 2})
        program.call("session/list", {})
        program.call("session/resume", {"sessionId": sid})
        person.ask(sid, "run touch made")
        program.until(lambda f: f.get("method") == "session/request_permission")
        program.call("_yi/pending", {"sessionId": sid})
        answered(person)
        program.until(lambda f: (f.get("params") or {}).get("update", {}).get("state") == "idle")


def attach_held(where, log):
    with serve(where) as path:
        person, sid = started(path, where)
        person.ask(sid, "run touch held")
        person.until(lambda f: f.get("method") == "session/request_permission")
        program = Client(where, log, socket_path=path)
        program.call("initialize", {"protocolVersion": 2})
        program.call("session/resume", {"sessionId": sid})
        program.call("_yi/pending", {"sessionId": sid})


def update(frame):
    return (frame.get("params") or {}).get("update") or {}


def created(path, where, log, mode):
    """The program creates a session in `mode`; a person's client then joins it."""
    program = Client(where, log, socket_path=path)
    program.call("initialize", {"protocolVersion": 2})
    sid = program.call("session/new", {"cwd": str(where / "repo"), "mcpServers": []})["result"]["sessionId"]
    program.call("session/set_config_option", {"sessionId": sid, "configId": "mode", "type": "id", "value": mode})
    person = Client(where, [], socket_path=path)
    person.call("initialize", {"protocolVersion": 2})
    person.call("session/resume", {"sessionId": sid})
    return program, person, sid


def attach_created_turn(where, log):
    with serve(where) as path:
        program, person, sid = created(path, where, log, "ask")
        person.ask(sid, "the person's prompt")
        program.ask(sid, "the program's prompt")
        program.until(lambda f: update(f).get("sessionUpdate") == "user_message"
                      and "program" in json.dumps(update(f).get("content")))
        program.until(lambda f: update(f).get("state") == "idle")


def attach_dropped(where, log):
    with serve(where) as path:
        program, person, sid = created(path, where, log, "yolo")
        person.ask(sid, "run sleep 3")
        program.until(lambda f: (update(f).get("event") or {}).get("type") == "tool_execution_start")
        program.ask(sid, "the program's queued prompt")
        program.until(lambda f: f.get("id") == f"r{program.n}" and "method" not in f)
        log.append({"dir": "note", "frame": "the person cancels the run ahead of the program's queued prompt"})
        person.send({"jsonrpc": "2.0", "id": "c1", "method": "session/cancel", "params": {"sessionId": sid}})
        program.until(lambda f: update(f).get("state") == "idle")
        time.sleep(1)
        program.sock.settimeout(1)
        with contextlib.suppress(OSError):
            program.until(lambda f: False)


def attach_shared(where, log):
    with serve(where) as path:
        program, person, sid = created(path, where, log, "yolo")
        program.ask(sid, "run sleep 2")
        program.until(lambda f: (update(f).get("event") or {}).get("type") == "tool_execution_start")
        log.append({"dir": "note", "frame": "the person prompts while the program's run is in its tool"})
        person.ask(sid, "the person's prompt")
        program.until(lambda f: update(f).get("state") == "idle")


def attach_own_ask(where, log):
    with serve(where) as path:
        program, person, sid = created(path, where, log, "ask")
        program.turn(sid, "run touch mine", answer="allow_once")
        log.append({"dir": "note", "frame": "the person prompts; the program leaves the person's ask, the person rejects it"})
        person.ask(sid, "run echo theirs")
        program.until(lambda f: f.get("method") == "session/request_permission")
        answered(person, "reject_once", "echo theirs")
        program.until(lambda f: update(f).get("state") == "idle")


def attach_since(where, log):
    with serve(where) as path:
        program = Client(where, log, socket_path=path)
        program.call("initialize", {"protocolVersion": 2})
        launch = {"scope": ["notes/**"], "denyRead": ["secret.txt"]}
        new = {"cwd": str(where / "repo"), "mcpServers": [], "_meta": {"yi": {"turns": True, "launch": launch}}}
        sid = program.call("session/new", new)["result"]["sessionId"]
        person = Client(where, [], socket_path=path)
        person.call("initialize", {"protocolVersion": 2})
        person.call("session/resume", {"sessionId": sid})
        program.turn(sid, "say one")
        cursor = [e["frame"] for e in log if e["dir"] == "in" and kind(e["frame"]) == "_yi/committed"][-1]
        program.turn(sid, "say two")
        log.append({"dir": "note", "frame": "the program resumes after the first turn's last committed entry"})
        meta = {"turns": True, "replayUpdates": False, "replayAfter": cursor["params"]["update"]["entry"]["id"]}
        program.call("session/resume", {"sessionId": sid, "replayFrom": 0, "_meta": {"yi": meta}})


def save(name, log):
    FIXTURES.mkdir(exist_ok=True)
    text = "".join(json.dumps(e) + "\n" for e in log)
    (FIXTURES / f"{name}.jsonl").write_text(text.replace(str(SCRATCH), "/scratch"))


def record(name, body):
    how = SAY[name]
    model = "`yi serve` with the loopback gateway as its model" if name.startswith("attach") else "`yi acp` on faux/faux-1"
    log, where = [{"dir": "note", "frame": f"provenance: tests/record.py ran the real {model}; {how}"}], place(name)
    try:
        body(where, log)
    finally:
        save(name, log)


def plain(where, log):
    c = Client(where, log)
    sid = c.open()
    c.turn(sid, "What does this repository do?")
    c.close(sid)


def two_turns(where, log):
    c = Client(where, log, cassette=[reply("First, the auth module."), reply("Then rate limiting.")])
    sid = c.open()
    c.turn(sid, "Read the auth module.")
    c.turn(sid, "Now add rate limiting.")
    c.close(sid)


def resumed(where, log):
    c = Client(where, log, cassette=[reply("Planned."), reply("Step one done.")])
    sid = c.open()
    c.turn(sid, "Plan the migration.")
    c.close(sid)
    log.append({"dir": "note", "frame": "a second yi acp process resumes the session by id"})
    c = Client(where, log, cassette=[reply("Step one done.")])
    c.call("initialize", {"protocolVersion": 2})
    c.call("session/list", {})
    c.call("session/resume", {"sessionId": sid, "cwd": str(where / "repo")})
    c.turn(sid, "Go ahead with step 1.")
    c.close(sid)


def permission(answer):
    def body(where, log):
        script = [reply(tool="write", args={"path": "note.txt", "content": "tidy\n"}), reply("wrote the note")]
        c = Client(where, log, flags=["--confirm"], cassette=script)
        sid = c.open()
        c.turn(sid, "Tidy the note.", answer=answer)
        c.close(sid)
    return body


def asked(where, log):
    question = {"question": "Which driver?", "options": [{"label": "postgres"}, {"label": "sqlite"}]}
    c = Client(where, log, cassette=[reply(tool="ask_user", args=question), reply("Using postgres.")])
    sid = c.open()
    c.turn(sid, "Upgrade the database driver.")
    c.turn(sid, "postgres")
    c.close(sid)


def paced(replies):
    """Cassette entries that replay each reply `lag` ms after the message that prompted it."""
    lines, at = [], 0
    for index, (message, lag) in enumerate(replies):
        at += 100
        lines.append({"kind": "entry", "lane": "main", "type": "message", "id": f"u{index}", "parentId": None,
                      "seq": 1, "timestamp": at, "message": {"role": "user", "content": "prompt", "timestamp": at}})
        at += lag
        lines.append({"kind": "entry", "lane": "main", "type": "message", "id": f"a{index}", "parentId": None,
                      "seq": 1, "timestamp": at, "message": message})
    return lines


def child(where, log):
    code = "h = await rlm.run('Tidy the note.', name='kid', role='worker')\nr = await h.result()\nprint(r['text'])"
    script = [reply(tool="ipython", args={"code": code}, call="root1", spent=3),
              reply(tool="write", args={"path": "kid.txt", "content": "k\n"}, call="k1", spent=5),
              reply("kid done", spent=7), reply("root done", spent=11)]
    c = Client(where, log, flags=["--confirm"], cassette=script)
    sid = c.open()
    asker = lambda p: "reject_once" if ((p.get("_meta") or {}).get("yi") or {}).get("asker") else "allow_once"
    c.turn(sid, "Delegate the tidy.", answer=asker)
    c.close(sid)


def usage(where, log):
    c = Client(where, log, cassette=[reply(tool="read", args={"path": "README.md"}, spent=10), reply("Read it.", spent=20),
                                     reply("No usage reported.", unknown=True)])
    sid = c.open()
    c.turn(sid, "Read the readme.")
    c.turn(sid, "Again.")
    c.close(sid)


def guard(where, log):
    same = [reply(tool="read", args={"path": "README.md"}, call=f"g{i}") for i in range(30)]
    c = Client(where, log, cassette=[reply("All done, tests pass."), *same])
    sid = c.open()
    c.turn(sid, "Finish.")
    c.turn(sid, "Check again.")
    c.close(sid)


def bash_ask(where, log):
    c = Client(where, log, flags=["--confirm"], cassette=[reply(tool="bash", args={"command": "echo hi"}, call="b1"),
                                                         reply("said hi")])
    sid = c.open()
    c.turn(sid, "Say hi.", answer="allow_once")
    c.close(sid)


def self_started(where, log):
    code = "h = await rlm.run('Slow job.', name='bg', role='worker')\nimport asyncio\nawait asyncio.sleep(0.5)"
    script = paced([(reply(tool="ipython", args={"code": code}, call="root1"), 0), (reply("bg done", spent=2), 2500),
                    (reply("started it"), 0), (reply("woke on the child", spent=3), 2500),
                    (reply("answer to next", spent=4), 0)])
    c = Client(where, log, flags=["--yolo"], cassette=script)
    sid = c.open()
    c.turn(sid, "Start the slow job.")
    c.until(lambda f: ((f.get("params") or {}).get("update") or {}).get("state") == "running")
    log.append({"dir": "note", "frame": "the root woke on its own, then the program prompted"})
    c.n += 1
    c.send({"jsonrpc": "2.0", "id": f"r{c.n}", "method": "session/prompt",
            "params": {"sessionId": sid, "prompt": [{"type": "text", "text": "next"}]}})
    c.until(lambda f: ((f.get("params") or {}).get("update") or {}).get("state") == "idle")
    c.close(sid)


HOLD = reply(tool="bash", args={"command": "until [ -f go ]; do sleep 0.05; done"}, call="h1")


def kind(f):
    return ((f.get("params") or {}).get("update") or {}).get("sessionUpdate")


def opened(c, where):
    c.call("initialize", {"protocolVersion": 2})
    params = {"cwd": str(where / "repo"), "mcpServers": [], "_meta": {"yi": {"turns": True}}}
    return c.call("session/new", params)["result"]["sessionId"]


def held(c, sid):
    """Prompts a turn whose `bash` waits for the file `go`, read up to that tool's start."""
    c.ask(sid, "Wait for go.")
    c.until(lambda f: kind(f) == "_yi/event" and f["params"]["update"]["event"].get("type") == "tool_execution_start")


def ended(c, message_id):
    record = lambda f: ((f.get("params") or {}).get("update") or {}).get("_meta", {}).get("yi", {}).get("turn") or {}
    c.until(lambda f: message_id in record(f).get("messageIds", ()))


def queued(where, log):
    c = Client(where, log, flags=["--yolo"], cassette=[HOLD, reply("first done"), reply("second done"),
                                                       reply("third done")])
    sid = opened(c, where)
    held(c, sid)
    ids = []
    for text in ("Then this.", "And this."):
        ids.append(c.call("_yi/queue", {"sessionId": sid, "prompt": [{"type": "text", "text": text}]})["result"]["messageId"])
    (where / "repo" / "go").write_text("")
    ended(c, ids[-1])
    c.close(sid)


def since(where, log):
    c = Client(where, log, flags=["--yolo"], cassette=[reply("one done"), HOLD, reply("two done")])
    sid = opened(c, where)
    c.turn(sid, "One.")
    cursor = [e["frame"] for e in log if e["dir"] == "in" and kind(e["frame"]) == "_yi/committed"][-1]
    cursor = cursor["params"]["update"]["entry"]["id"]
    held(c, sid)
    log.append({"dir": "note", "frame": "mid-turn, the program resumes from the first turn's last committed entry"})
    meta = lambda after: {"_meta": {"yi": {"turns": True, "replayUpdates": False, "replayAfter": after}}}
    c.call("session/resume", {"sessionId": sid, "cwd": str(where / "repo"), "replayFrom": 0, **meta(cursor)})
    (where / "repo" / "go").write_text("")
    c.until(lambda f: (((f.get("params") or {}).get("update") or {}).get("_meta", {}).get("yi", {}).get("turn")))
    log.append({"dir": "note", "frame": "an unknown cursor, then a full replay from 0 as the store's own order"})
    c.call("session/resume", {"sessionId": sid, "cwd": str(where / "repo"), "replayFrom": 0, **meta("no-such-entry")})
    c.call("session/resume", {"sessionId": sid, "cwd": str(where / "repo"), "replayFrom": 0,
                              "_meta": {"yi": {"turns": True, "replayUpdates": False}}})
    c.close(sid)


def capped(where, log):
    """512 model changes during one held tool call, so the answer's commit carries more ancestors
    than one replay frame holds; only that frame is kept (the 512 changes are not the subject)."""
    scratch = []
    c = Client(where, scratch, flags=["--yolo"], cassette=[HOLD, reply("finished")])
    sid = opened(c, where)
    held(c, sid)
    for n in range(512):
        model = "openrouter/anthropic/claude-opus-5" if n % 2 == 0 else "openrouter/anthropic/claude-sonnet-5"
        c.call("session/set_config_option", {"sessionId": sid, "configId": "model", "type": "id", "value": model})
    (where / "repo" / "go").write_text("")
    frame = c.until(lambda f: kind(f) == "_yi/committed" and f["params"]["update"].get("ancestors_notice"))
    log.append({"dir": "in", "frame": frame})
    c.close(sid)


SAY = {
    "plain_turn": "one prompt on a new session, the stand-in's default reply",
    "two_turns": "two prompts on one session, a two-reply cassette",
    "resumed": "one turn, then a second process lists and resumes the session by id for another turn",
    "permission_denied": "--confirm, a cassette `write` call, the ask answered reject_once",
    "permission_allowed": "--confirm, a cassette `write` call, the ask answered allow_once",
    "ask_user": "a cassette `ask_user` call ends the turn; the next prompt answers it",
    "child": "--confirm, the root's ipython starts a worker child whose `write` asks; the root's ask allowed, the child's rejected",
    "usage": "two turns whose replies report tokens and cost, the last with no usage reported (`unknown`)",
    "guard": "a text reply then thirty identical `read` calls: the second turn is stopped by the loop guard",
    "bash_ask": "--confirm, a cassette `bash` call whose ask has no subject, answered allow_once",
    "attach_ask": "a person's client starts a session in ask mode; the program lists and joins it, the person "
                  "prompts `run touch made`, the program sees the ask and lists it pending, the person allows it",
    "attach_held": "the person's prompt is asking already when the program joins; the daemon sends the held ask, "
                   "then the program lists it pending",
    "attach_created_turn": "the program creates a session in ask mode and a person joins; the person prompts, then "
                           "the program prompts; the program reads its own turn",
    "attach_own_ask": "the program creates a session in ask mode and a person joins; the program's `run touch mine` "
                      "asks and the program allows it; then the person's `run echo theirs` asks and the person rejects it",
    "attach_dropped": "the program creates a yolo session and a person joins; the person runs `run sleep 3`, "
                      "the program prompts behind it, then the person cancels the run ahead",
    "attach_shared": "the program creates a yolo session and a person joins; the program runs `run sleep 2` and "
                     "the person prompts during its tool",
    "queued": "--yolo; a turn whose bash waits on a file, two `_yi/queue` prompts sent during it, then the file "
              "written and the last queued run's record read",
    "since": "--yolo; one turn, then a turn whose bash waits on a file; mid-turn a resume with replayAfter the first "
             "turn's last committed entry, the file written, then an unknown cursor and a full replay",
    "capped": "--yolo; a turn whose bash waits on a file, 512 model changes sent during it, then the file written; "
              "only the answer's `_yi/committed` frame, whose ancestry the replay frame cap cut, is kept",
    "attach_since": "the program creates a session with launch words (scope, deny_read) and a person joins; the "
                    "program runs `say one` and `say two`, then resumes after the first turn's last committed entry",
    "self_started": "a background child wakes the root on its own; the program prompts during that run (queuePlace 1)",
}

if __name__ == "__main__":
    scenarios = {"plain_turn": plain, "two_turns": two_turns, "resumed": resumed,
                 "permission_denied": permission("reject_once"), "permission_allowed": permission("allow_once"),
                 "ask_user": asked, "child": child, "usage": usage, "guard": guard, "bash_ask": bash_ask,
                 "self_started": self_started, "attach_ask": attach_ask, "attach_held": attach_held,
                 "attach_created_turn": attach_created_turn, "attach_dropped": attach_dropped,
                 "attach_shared": attach_shared, "attach_own_ask": attach_own_ask,
                 "queued": queued, "since": since, "capped": capped, "attach_since": attach_since}
    for name in sys.argv[1:] or scenarios:
        record(name, scenarios[name])
        print("recorded", name)
