#!/usr/bin/env python3
"""The one place the bot scripts run git.

Every call names its timeout, and nothing here defaults to forever. A call that failed or did not answer is
never read as output: `run` hands back the whole outcome, `out` raises `Failed` on a nonzero exit, and a caller
that reads a failure as an answer says so where it calls. This module imports none of the bot scripts.
"""
import collections
import os
import signal
import subprocess
import sys

# The bots' and the gates' one limit on a git call; a person's hooked commit and push name their own.
SECS = 300
Ran = collections.namedtuple("Ran", "returncode stdout stderr")


class Failed(RuntimeError):
    """git exited nonzero; the words name the command and what it said."""


def run(command, *, timeout, capture=True, alone=None, **options):
    """`command` (it starts with git), bounded by `timeout` seconds: its exit, stdout and stderr, whatever the exit.
    TimeoutExpired when it did not answer. `capture=False` is a person's verb: output, stdin and prompts stay on the
    terminal, and a timeout kills git alone, since its hooks share the person's process group. `alone` cuts a
    captured call off from the terminal; unsaid, it is whether nobody is at one."""
    if command[0] != "git":
        raise TypeError(f"not a git command: {command[0]}")
    if timeout is None:
        raise TypeError(f"a git call names its timeout: {' '.join(map(str, command[:4]))}")
    data, piped = options.pop("input", None), subprocess.PIPE if capture else None
    alone = capture and (not sys.stdin.isatty() if alone is None else alone)
    if alone:
        # Invariant: no terminal and no stdin, so a credential prompt fails at once; its own session, so a timeout kills its hooks too.
        options = {**options, "env": {**(options.get("env") or os.environ), "GIT_TERMINAL_PROMPT": "0"}, "start_new_session": True}
    stdin = subprocess.PIPE if data is not None else subprocess.DEVNULL if alone else None
    with subprocess.Popen(command, stdin=stdin, stdout=piped, stderr=piped, **options) as child:
        try:
            stdout, stderr = child.communicate(data, timeout=timeout)
        except subprocess.TimeoutExpired:
            os.killpg(child.pid, signal.SIGKILL) if alone else child.kill()
            child.wait()
            raise
    return Ran(child.returncode, stdout, stderr)


def out(command, *, timeout, **options):
    """`command`'s stdout, or Failed naming the command and its stderr when it exited nonzero."""
    ran = run(command, timeout=timeout, text=True, errors="replace", **options)
    if ran.returncode:
        raise Failed(f"{' '.join(map(str, command[:6]))} exited {ran.returncode}: {(ran.stderr or '').strip()[-300:]}")
    return ran.stdout


def selfcheck():
    import pathlib
    import tempfile
    import time

    bad = []
    for call in (lambda: run(("git", "--version"), timeout=None), lambda: run(("ls",), timeout=5)):
        try:
            call()
            bad.append("a call with no timeout, or not git, ran")
        except TypeError:
            pass
    with tempfile.TemporaryDirectory() as tmp:
        ran = run(("git", "-C", tmp, "rev-parse", "HEAD"), timeout=30, text=True)
        if not isinstance(ran, Ran) or ran.returncode == 0 or not ran.stderr:
            bad.append(f"a failed call came back as {ran!r}")
        try:
            said = out(("git", "-C", tmp, "rev-parse", "HEAD"), timeout=30)
            bad.append(f"a failed call read as the output {said!r}")
        except Failed as err:
            if "rev-parse HEAD exited 128" not in str(err):
                bad.append(f"a failed call said {err}")
        run(("git", "init", "-q", tmp), timeout=30)
        if out(("git", "-C", tmp, "rev-parse", "--is-inside-work-tree"), timeout=30) != "true\n":
            bad.append("a call that answered was not read")
        pid = pathlib.Path(tmp) / "sleeper"
        try:
            run(("git", "-C", tmp, "-c", f"alias.slowhook=!sh -c 'sleep 30 & echo $! > {pid}; wait'", "slowhook"), timeout=1, alone=True)
            bad.append("a call past its timeout answered")
        except subprocess.TimeoutExpired:
            if not any(time.sleep(0.1) or subprocess.run(("ps", "-p", pid.read_text().strip()), capture_output=True).returncode for _ in range(30)):
                bad.append("a timed-out call left the hook it started running")
        said = run(("git", "-C", tmp, "-c", "alias.ask=!echo $GIT_TERMINAL_PROMPT; cat", "ask"), timeout=10, text=True, alone=True).stdout
        if said != "0\n":
            bad.append(f"an unattended call could prompt or read a terminal: it said {said!r}")
        if run(("git", "-C", tmp, "-c", "alias.ask=!echo ${GIT_TERMINAL_PROMPT:-unset}", "ask"), timeout=10, text=True, alone=False, env={k: v for k, v in os.environ.items() if k != "GIT_TERMINAL_PROMPT"}).stdout != "unset\n":
            bad.append("a person's captured call lost its prompt")
    for err in bad:
        print(f"FAIL gitrun selfcheck: {err}")
    if bad:
        return 1
    print("ok   gitrun selfcheck")
    return 0


if __name__ == "__main__":
    sys.exit(selfcheck() if "--selfcheck" in sys.argv[1:] else 2)
