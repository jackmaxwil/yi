"""Record raw `yi acp` frame streams from the real binary on the stand-in model, for the fixtures.

Run from the repository root after `cargo build -p yi-cli` (it records target/debug/yi):
    python3 python/yi_sdk/tests/record.py
It writes tests/fixtures/<name>.jsonl, one `{"dir": "in"|"out", "frame": ...}` line per frame, with
no SDK code in the loop: the fixtures are the binary's own output, recorded before the parser."""
import json, os, pathlib, shutil, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parents[3]
FIXTURES = pathlib.Path(__file__).parent / "fixtures"
SCRATCH = ROOT / "target" / "yi-sdk-record"
BIN = str(ROOT / "target" / "debug" / "yi")
KEYS = ("ANTHROPIC_API_KEY", "OPENAI_API_KEY", "OPENROUTER_API_KEY", "EXA_API_KEY", "GEMINI_API_KEY")


def reply(text=None, tool=None, args=None, call="c1"):
    content = [{"type": "toolCall", "id": call, "name": tool, "arguments": args or {}}] if tool \
        else [{"type": "text", "text": text}]
    zero = {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}
    usage = {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0, "cost": zero}
    return {"role": "assistant", "content": content, "api": "faux", "provider": "faux", "model": "faux-1",
            "usage": usage, "stopReason": "toolUse" if tool else "stop", "timestamp": 0}


class Client:
    def __init__(self, place, log, flags=(), cassette=None):
        args = [BIN, "acp", "--model", "faux/faux-1", "--here", "--cwd", str(place / "repo"), *flags]
        if cassette is not None:
            path = place / "cassette.jsonl"
            path.write_text("".join(json.dumps(line) + "\n" for line in cassette))
            args += ["--faux", str(path)]
        env = {k: v for k, v in os.environ.items() if k not in KEYS}
        env["HOME"] = str(place / "home")
        self.p = subprocess.Popen(args, cwd=place / "repo", env=env, stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        self.log, self.n = log, 0

    def send(self, frame):
        self.log.append({"dir": "out", "frame": frame})
        self.p.stdin.write(json.dumps(frame) + "\n")
        self.p.stdin.flush()

    def call(self, method, params):
        self.n += 1
        rid = f"r{self.n}"
        self.send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
        return self.until(lambda f: f.get("id") == rid and "method" not in f)

    def until(self, stop, answer=None):
        while True:
            line = self.p.stdout.readline()
            if not line:
                raise RuntimeError("yi acp closed its stream")
            frame = json.loads(line)
            self.log.append({"dir": "in", "frame": frame})
            if frame.get("method") == "session/request_permission" and answer:
                self.send({"jsonrpc": "2.0", "id": frame["id"],
                           "result": {"outcome": {"outcome": "selected", "optionId": answer}}})
            if stop(frame):
                return frame

    def turn(self, sid, text, answer=None):
        self.n += 1
        self.send({"jsonrpc": "2.0", "id": f"r{self.n}", "method": "session/prompt",
                   "params": {"sessionId": sid, "prompt": [{"type": "text", "text": text}]}})
        ran = []

        def ended(f):
            u = (f.get("params") or {}).get("update") or {}
            if u.get("sessionUpdate") == "state_update":
                ran.append(u.get("state"))
                return u.get("state") == "idle" and "running" in ran
            return False
        self.until(ended, answer)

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


def save(name, log):
    FIXTURES.mkdir(exist_ok=True)
    text = "".join(json.dumps(e) + "\n" for e in log)
    (FIXTURES / f"{name}.jsonl").write_text(text.replace(str(SCRATCH), "/scratch"))


def record(name, body):
    how = SAY[name]
    log, where = [{"dir": "note", "frame": f"provenance: tests/record.py ran the real `yi acp` on faux/faux-1; {how}"}], place(name)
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


SAY = {
    "plain_turn": "one prompt on a new session, the stand-in's default reply",
    "two_turns": "two prompts on one session, a two-reply cassette",
    "resumed": "one turn, then a second process lists and resumes the session by id for another turn",
    "permission_denied": "--confirm, a cassette `write` call, the ask answered reject_once",
    "permission_allowed": "--confirm, a cassette `write` call, the ask answered allow_once",
    "ask_user": "a cassette `ask_user` call ends the turn; the next prompt answers it",
}

if __name__ == "__main__":
    scenarios = {"plain_turn": plain, "two_turns": two_turns, "resumed": resumed,
                 "permission_denied": permission("reject_once"), "permission_allowed": permission("allow_once"),
                 "ask_user": asked}
    for name in sys.argv[1:] or scenarios:
        record(name, scenarios[name])
        print("recorded", name)
