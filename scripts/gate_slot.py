#!/usr/bin/env python3
"""gate_slot.py <command...>: run the command holding one of this machine's gate slots, waiting while all are held.

A slot is a lock file the kernel frees when this process exits, so a killed run never leaves one held.
"""
import fcntl
import os
import signal
import subprocess
import sys
import tempfile
import time

# Incident: eight full checks and four commit checks ran at once on 16 cores, load 300, and a 2 s commit check took 24 minutes.
ROOT = f"/tmp/yi-gate-slots-{os.getuid()}"
# ponytail: a quarter of the cores, since each run starts a thread per core; GATE_SLOTS is the knob if a machine wants another count.
SLOTS = int(os.environ.get("GATE_SLOTS") or max(1, (os.cpu_count() or 4) // 4))


def take(root, count, wait=time.sleep, say=print):
    os.makedirs(root, exist_ok=True)
    told = False
    while True:
        for number in range(count):
            fd = os.open(os.path.join(root, str(number)), os.O_CREAT | os.O_RDWR, 0o600)
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                return fd
            except BlockingIOError:
                os.close(fd)
        if not told:
            say(f"gate: all {count} slots on this machine are held ({root}); waiting for one", flush=True)
            told = True
        wait(2)


def slotted(env):
    return not env.get("CI") and not env.get("GATE_SLOT")


def run(argv, env, root=ROOT, count=SLOTS):
    held = take(root, count) if slotted(env) else None
    # A worktree's first gate run would compile every dependency again; a sibling's build is a clone away.
    if held is not None and root == ROOT and not os.path.exists("target/debug"):
        subprocess.run([sys.executable, os.path.join(os.path.dirname(os.path.abspath(__file__)), "warm_worktree.py")])
    # The lock stays in this process alone: a daemon the command leaves behind would otherwise inherit it and hold the slot.
    child = subprocess.Popen(argv, env={**env, "GATE_SLOT": "1"})
    for sig in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(sig, lambda number, _frame: child.send_signal(number))
    code = child.wait()
    if held is not None:
        os.close(held)
    return code if code >= 0 else 128 - code


def selfcheck():
    with tempfile.TemporaryDirectory() as root:
        first = take(root, 1)
        said, waits = [], []

        def wait(_secs):
            waits.append(1)
            if len(waits) == 2:
                os.close(first)

        second = take(root, 1, wait=wait, say=lambda text, **_: said.append(text))
        assert len(waits) == 2 and len(said) == 1 and "all 1 slots" in said[0], "a held slot is waited for, and said once"
        third = take(root, 2)
        assert third != second, "a second slot is free while the first is held"
        os.close(second), os.close(third)
        assert slotted({}) and not slotted({"CI": "true"}) and not slotted({"GATE_SLOT": "1"}), "CI and a nested run take no slot"
        held = take(root, 1)
        probe = "import fcntl,os,sys\nfd=os.open(sys.argv[1],os.O_RDWR)\ntry: fcntl.flock(fd,fcntl.LOCK_EX|fcntl.LOCK_NB)\nexcept BlockingIOError: sys.exit(1)"
        free = [sys.executable, "-c", probe, os.path.join(root, "0")]
        assert subprocess.run(free, capture_output=True).returncode != 0, "another process cannot take a held slot"
        assert run(free, {**os.environ, "GATE_SLOT": "1"}, root, 1) != 0, "a nested run leaves the outer slot held"
        os.close(held)
        assert run([sys.executable, "-c", "import os,sys; sys.exit(0 if os.environ.get('GATE_SLOT') else 4)"], dict(os.environ, CI="", GATE_SLOT=""), root, 1) == 0, "the command is told it holds a slot"
        assert run([sys.executable, "-c", "raise SystemExit(7)"], dict(os.environ), root, 1) == 7, "the command's exit code is the run's"
        assert subprocess.run(free, capture_output=True).returncode == 0, "the slot is free once the run ends"
    print("ok gate_slot selfcheck")


if __name__ == "__main__":
    if sys.argv[1:] == ["--selfcheck"]:
        selfcheck()
    elif len(sys.argv) < 2:
        sys.exit("gate_slot.py <command...>")
    else:
        sys.exit(run(sys.argv[1:], dict(os.environ)))
