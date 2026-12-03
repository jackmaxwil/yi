#!/usr/bin/env python3
"""The one place the bot scripts run git.

Every call names its timeout, and nothing here defaults to forever. A call that failed or did not answer is
never read as output: `run` hands back the whole outcome, `out` raises `Failed` on a nonzero exit, and a caller
that reads a failure as an answer says so where it calls. This module imports none of the bot scripts.
"""
import os
import signal
import subprocess
import sys

try:
    from . import tape
except ImportError:
    import tape

# The bots' and the gates' one limit on a git call; a person's hooked commit and push name their own.
SECS = 300


class Failed(RuntimeError):
    """git exited nonzero; the words name the command and what it said."""


def run(command, *, timeout, capture=True, **options):
    """`command` (it starts with git), bounded by `timeout` seconds: its exit, stdout and stderr, whatever the exit.
    TimeoutExpired when it did not answer. `capture=False` is a person's verb: output, stdin and prompts stay on the
    terminal, and a timeout kills git alone, since its hooks share the person's process group. A captured call is cut
    off from the terminal when nobody is at one."""
    if command[0] != "git":
        raise TypeError(f"not a git command: {command[0]}")
    if timeout is None:
        raise TypeError(f"a git call names its timeout: {' '.join(map(str, command[:4]))}")
    data, piped = options.pop("input", None), subprocess.PIPE if capture else None
    alone = capture and not sys.stdin.isatty()
    if alone:
        # Invariant: no terminal and no stdin, so a credential prompt fails at once; its own session, so a timeout kills its hooks too.
        options = {**options, "env": {**(options.get("env") or os.environ), "GIT_TERMINAL_PROMPT": "0"}, "start_new_session": True}
    stdin = subprocess.PIPE if data is not None else subprocess.DEVNULL if alone else None

    def call():
        with subprocess.Popen(command, stdin=stdin, stdout=piped, stderr=piped, **options) as child:
            try:
                stdout, stderr = child.communicate(data, timeout=timeout)
            except subprocess.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL) if alone else child.kill()
                child.wait()
                raise
        return subprocess.CompletedProcess(command, child.returncode, stdout, stderr)
    return tape.taped("git", command, data, call, options.get("env"))


def out(command, *, timeout, **options):
    """`command`'s stdout, or Failed naming the command and its stderr when it exited nonzero."""
    ran = run(command, timeout=timeout, text=True, errors="replace", **options)
    if ran.returncode:
        raise Failed(f"{' '.join(map(str, command[:6]))} exited {ran.returncode}: {(ran.stderr or '').strip()[-300:]}")
    return ran.stdout


def drop_worktree(tree):
    """Remove the worktree `tree`; a failure is printed, never raised over what the caller's block raised."""
    try:
        ran = run(("git", "-C", str(tree), "worktree", "remove", "--force", str(tree)), timeout=SECS, text=True, errors="replace")
        why = ran.returncode and ran.stderr.strip()
    except (subprocess.TimeoutExpired, OSError) as err:
        why = err
    if why:
        print(f"worktree {tree} not removed: {why}"[:300])


def selfcheck():
    import pathlib
    import tempfile
    import time
    import types
    from unittest import mock

    def alive(pid):
        # Invariant: a zombie has exited; a container whose pid 1 is no init never reaps the hook a timeout killed.
        if pathlib.Path("/proc/self").is_dir():
            try:
                return pathlib.Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0] != "Z"
            except FileNotFoundError:
                return False
        return subprocess.run(("ps", "-o", "stat=", "-p", pid), capture_output=True, text=True).stdout.strip()[:1] not in ("", "Z")

    bad = []
    for call in (lambda: run(("git", "--version"), timeout=None), lambda: run(("ls",), timeout=5)):
        try:
            call()
            bad.append("a call with no timeout, or not git, ran")
        except TypeError:
            pass
    with tempfile.TemporaryDirectory() as tmp:
        ran = run(("git", "-C", tmp, "rev-parse", "HEAD"), timeout=30, text=True)
        if not isinstance(ran, subprocess.CompletedProcess) or ran.returncode == 0 or not ran.stderr:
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
        with mock.patch.object(sys, "stdin", types.SimpleNamespace(isatty=lambda: False)):
            try:
                run(("git", "-C", tmp, "-c", f"alias.slowhook=!sh -c 'sleep 30 & echo $! > {pid}; wait'", "slowhook"), timeout=1)
                bad.append("a call past its timeout answered")
            except subprocess.TimeoutExpired:
                if all(time.sleep(0.1) or alive(pid.read_text().strip()) for _ in range(30)):
                    bad.append("a timed-out call left the hook it started running")
            said = run(("git", "-C", tmp, "-c", "alias.ask=!echo $GIT_TERMINAL_PROMPT; cat", "ask"), timeout=10, text=True).stdout
        if said != "0\n":
            bad.append(f"an unattended call could prompt or read a terminal: it said {said!r}")
        with mock.patch.object(sys, "stdin", types.SimpleNamespace(isatty=lambda: True)):
            said = run(("git", "-C", tmp, "-c", "alias.ask=!echo ${GIT_TERMINAL_PROMPT:-unset}", "ask"), timeout=10, text=True,
                       env={k: v for k, v in os.environ.items() if k != "GIT_TERMINAL_PROMPT"}).stdout
        if said != "unset\n":
            bad.append("a person's captured call lost its prompt")
    for err in bad:
        print(f"FAIL gitrun selfcheck: {err}")
    if bad:
        return 1
    print("ok   gitrun selfcheck")
    return 0


if __name__ == "__main__":
    sys.exit(selfcheck() if "--selfcheck" in sys.argv[1:] else 2)
