#!/usr/bin/env python3
"""The one place the bot scripts run git.

Every call names its timeout, and nothing here defaults to forever. A call that failed or did not answer is
never read as output: `run` hands back the whole outcome, `out` raises `Failed` on a nonzero exit, and a caller
that reads a failure as an answer says so where it calls. This module imports none of the bot scripts.
"""
import collections
import subprocess
import sys

Ran = collections.namedtuple("Ran", "returncode stdout stderr")


class Failed(RuntimeError):
    """git exited nonzero; the words name the command and what it said."""


def run(command, *, timeout, capture=True, **options):
    """`command` (it starts with git), bounded by `timeout` seconds: its exit, stdout and stderr, whatever the exit.
    TimeoutExpired when it did not answer. `capture=False` leaves the output on the terminal, for a person's verb."""
    if command[0] != "git":
        raise TypeError(f"not a git command: {command[0]}")
    if timeout is None:
        raise TypeError(f"a git call names its timeout: {' '.join(map(str, command[:4]))}")
    done = subprocess.run(command, capture_output=capture, check=False, timeout=timeout, **options)
    return Ran(done.returncode, done.stdout, done.stderr)


def out(command, *, timeout, **options):
    """`command`'s stdout, or Failed naming the command and its stderr when it exited nonzero."""
    ran = run(command, timeout=timeout, text=True, errors="replace", **options)
    if ran.returncode:
        raise Failed(f"{' '.join(map(str, command[:6]))} exited {ran.returncode}: {(ran.stderr or '').strip()[-300:]}")
    return ran.stdout


def selfcheck():
    import tempfile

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
    try:
        run(("git", "--version"), timeout=1e-9)
        bad.append("a call past its timeout answered")
    except subprocess.TimeoutExpired:
        pass
    for err in bad:
        print(f"FAIL gitrun selfcheck: {err}")
    if bad:
        return 1
    print("ok   gitrun selfcheck")
    return 0


if __name__ == "__main__":
    sys.exit(selfcheck() if "--selfcheck" in sys.argv[1:] else 2)
