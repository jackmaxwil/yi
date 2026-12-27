"""A tape of one process's forge and git calls and model launches, and a replay of it that reaches none of them.

Off unless QUEUE_TAPE names a file. Each call `forge.fgj` or `gitrun.run` makes is appended as one JSON line, with
its answer, credentials scrubbed; a model launch is one line naming what was launched (`launch`), never its prompt or answer. Recording is passive: an append that fails or would pass CAP is dropped and counted,
never raised, and the answer the caller gets is the one the call gave."""
import atexit
import json
import os
import re
import subprocess
import sys
import time

VAR = "QUEUE_TAPE"
# Incident: a tick reads every open PR's comments and the round diffs; 64 MiB holds a tick of 100 open PRs.
CAP = 64 << 20
dropped = 0
stopped = None

HIDDEN = "[scrubbed]"
NAMED = re.compile(r"TOKEN|SECRET|PASSWORD|CREDENTIAL|AUTH|KEY|(?:^|_)PAT(?:_|$)", re.I)
# Incident: an unbounded `[^/\s@]+@` took 18 s on one 150,000-character word; every repeat here is bounded, so a scrub is linear.
# Incident: a PR body's `keys: \"Tab` lost its backslash to the hidden value, and the open listing no longer parsed; no value takes one.
PATTERNS = (
    (re.compile(r"([A-Za-z][\w+.-]{0,30}://)[^/\s@\\\"]{1,512}@"), rf"\1{HIDDEN}@"),
    (re.compile(r"(authorization[\"']?\s{0,8}[:=]\s{0,8}[\"']?)(?:(?:basic|bearer|token)\s{1,8})?[^\s\"',\\]{1,4096}", re.I), rf"\1{HIDDEN}"),
    (re.compile(r"((?<![\w-])[\w-]{0,40}(?:token|secret|auth|key)[\w-]{0,40}:\s{1,8})(?:(?:basic|bearer|token)\s{1,8})?[^\s\"',\\]{1,4096}", re.I),
     rf"\1{HIDDEN}"),
    (re.compile(r"([?&](?:access_token|private_token|token|api_key|key)=)[^&\s\"'#\\]{1,4096}", re.I), rf"\1{HIDDEN}"),
    (re.compile(r"(\[sha:\s{0,4})[^\]\s\\\"]{1,512}"), rf"\1{HIDDEN}"),
)
# Invariant: past this an answer is not scrubbed or kept but cut with a row field saying so, so no caller waits on a scrub.
FIELD_CAP = 16 << 20


def scrub(value, env=None):
    """`value` (a string, or a list of them) with every credential hidden: a URL's user part or token query, a header
    whose name says token, key, secret or auth, the forge's `[sha: …]` echo, and the value of any variable whose name
    says it is a secret, in this process's environment or the call's."""
    if isinstance(value, (list, tuple)):
        return [scrub(item, env) for item in value]
    if not isinstance(value, str):
        return value
    for source in (os.environ, env or {}):
        for name, secret in source.items():
            if NAMED.search(name) and len(secret) >= 8:
                value = value.replace(secret, HIDDEN)
    for pattern, hidden in PATTERNS:
        value = pattern.sub(hidden, value)
    return value


def as_text(data):
    """Bytes as text that encodes back to the same bytes, and whether they were bytes."""
    return (data.decode("latin-1"), True) if isinstance(data, bytes) else (data, False)


def taped(seam, command, given, call, env=None):
    """`call()`'s outcome, the call and its answer kept on the tape when QUEUE_TAPE is set."""
    path = os.environ.get(VAR)
    # Invariant: only a forge job tapes; QUEUE_TAPE left in a person's shell would keep what their own fgj echoes.
    if not path or os.environ.get("GITHUB_ACTIONS") != "true":
        return call()
    try:
        out = call()
    except BaseException as err:
        keep(path, seam, command, given, env, raised=err)
        raise
    keep(path, seam, command, given, env, out=out)
    return out


def launch(fields):
    """Put one model launch on the tape, `fields` its pull request, head, what it reads and its tier, as strings."""
    mark("ask", ["ask", str(fields.get("what", ""))], launch={k: scrub(str(v)) for k, v in fields.items()})


def ended(code):
    """Put the process's exit code on the tape: what a job's check shows for the call."""
    mark("exit", ["exit"], code=code if isinstance(code, int) else 1 if code else 0)


def mark(seam, command, **fields):
    """One row that is no call: passive as every append here, dropped and counted when it cannot be written."""
    global dropped
    path = os.environ.get(VAR)
    if not path or os.environ.get("GITHUB_ACTIONS") != "true":
        return
    try:
        if stopped == path or not append(path, json.dumps({"at": time.time(), "seam": seam, "command": command, "input": None, **fields}) + "\n", CAP):
            dropped += 1
    except Exception:
        dropped += 1


def keep(path, seam, command, given, env, out=None, raised=None):
    global dropped, stopped
    try:
        if stopped == path:
            dropped += 1
            return
        row = {"at": time.time(), "seam": seam, "command": scrub([str(part) for part in command], env), "input": scrub(as_text(given)[0], env)}
        if raised is not None:
            row["raised"] = type(raised).__name__
        else:
            row["bytes"] = isinstance(out.stdout, bytes) or isinstance(out.stderr, bytes)
            for name in ("stdout", "stderr"):
                text = as_text(getattr(out, name) or "")[0]
                row[name] = scrub(text, env) if len(text) <= FIELD_CAP else None
                if row[name] is None:
                    row[f"{name}_cut"] = f"{len(text)} characters not kept, past tape.FIELD_CAP {FIELD_CAP}; a replay of this call is untaped"
            row["exit"] = out.returncode
        line = json.dumps(row) + "\n"
        if not append(path, line, CAP):
            stopped, dropped = path, dropped + 1
            append(path, json.dumps({"at": time.time(), "capped": CAP, "said": f"the tape stopped here, at its cap of {CAP} bytes "
                                     f"(tape.CAP); the calls after this one are not on it"}) + "\n", None)
    except Exception:
        if not dropped:
            atexit.register(lambda: print(f"tape: {dropped} call(s) not recorded on {path}", file=sys.stderr))
        dropped += 1


def append(path, line, cap):
    """Append `line` unless the file would pass `cap` bytes; whether it was appended."""
    data = line.encode()
    fd = os.open(path, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o600)
    try:
        if cap is not None and os.fstat(fd).st_size + len(data) > cap:
            return False
        os.write(fd, data)
        return True
    finally:
        os.close(fd)


class Untaped(Exception):
    """A call the tape holds no answer to. Replay never makes the call instead."""


def key(seam, command, given):
    return json.dumps([seam, [str(part) for part in command], given])


class Replay:
    """The tape's answers to the same calls: the first answer per call, so the state before the run's own writes.
    `missed` lists every call the tape lacked; `again` every call the run made twice and was answered differently."""

    def __init__(self, path):
        self.first, self.missed, self.again, self.rows, self.capped = {}, [], set(), [], None
        with open(path, encoding="utf-8") as tape:
            for line in tape:
                row = json.loads(line)
                if "capped" in row:
                    self.capped = row
                    break
                self.rows.append(row)
                at = key(row["seam"], row["command"], row["input"])
                held = self.first.setdefault(at, row)
                if held is not row and [held.get(k) for k in ("stdout", "exit", "raised")] != [row.get(k) for k in ("stdout", "exit", "raised")]:
                    self.again.add(at)
        self.start = self.rows[0]["at"] if self.rows else time.time()

    def fgj(self, command, *, timeout, input=None, **options):
        return self.answer("fgj", command, input, options)

    def run(self, command, *, timeout, capture=True, **options):
        return self.answer("git", command, options.get("input"), options)

    def answer(self, seam, command, given, options):
        at = key(seam, scrub([str(part) for part in command], options.get("env")), scrub(as_text(given)[0], options.get("env")))
        row = self.first.get(at)
        if row is None or row.get("stdout_cut") or row.get("stderr_cut"):
            self.missed.append(at)
            raise Untaped(f"the tape holds no answer to {' '.join(map(str, command))[:200]}")
        if "raised" in row:
            raise subprocess.TimeoutExpired(command, 0) if row["raised"] == "TimeoutExpired" else OSError(f"{row['raised']} on the tape")
        text = options.get("text") or options.get("errors") or options.get("encoding")
        out = [row[name].encode("latin-1") if row["bytes"] else row[name] for name in ("stdout", "stderr")]
        out = [part.decode(errors="replace") if text and isinstance(part, bytes) else part if text else
               part if isinstance(part, bytes) else part.encode() for part in out]
        return subprocess.CompletedProcess(command, row["exit"], *out)
