"""``!cmd`` in a cell runs on a pty of its own: ipykernel's pexpect reader cost about 120 ms a
line where ``%%bash`` paid 10. A pty, not a pipe, so a child still line-buffers and streams as it
did under pexpect; ``x = !cmd`` is IPython's own ``getoutput`` and is left alone."""
from __future__ import annotations

import codecs
import contextlib
import fcntl
import os
import pty
import select
import signal
import struct
import subprocess
import sys
import termios
from typing import Any

import rlm

_PIPED: Any = None
_SH = "/bin/bash" if os.path.exists("/bin/bash") else "/bin/sh"


def system(cmd: str) -> None:
    shell = rlm.get_ipython() if rlm.get_ipython is not None else None
    if cmd.rstrip().endswith("&") and _PIPED is not None:
        return _PIPED(cmd)
    expanded = shell.var_expand(cmd, depth=1) if shell is not None else cmd
    sys.stdout.flush()
    sys.stderr.flush()
    # Incident: macOS drops what the pty still holds once its last slave closes, so a fast
    # command printed nothing; this process keeps the slave open until the read is done.
    master, slave = pty.openpty()
    try:
        # Invariant: no "\r\n" for each "\n"; the cell's output is text, not a terminal screen.
        mode = termios.tcgetattr(slave)
        mode[1] &= ~termios.ONLCR
        termios.tcsetattr(slave, termios.TCSANOW, mode)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
        # A session of its own, so a password prompt finds no terminal rather than the user's.
        proc = subprocess.Popen(
            [_SH, "-c", expanded], stdin=subprocess.DEVNULL, stdout=slave, stderr=slave, start_new_session=True
        )
    except BaseException:
        os.close(master)
        os.close(slave)
        raise
    decoder = codecs.getincrementaldecoder("utf-8")("replace")
    try:
        while True:
            # The shell's exit ends the read once the pty is drained, even while a background
            # child holds it; exit is judged before the wait, so its last output is still read.
            exited = proc.poll() is not None
            if not select.select([master], [], [], 0 if exited else 0.01)[0]:
                if exited:
                    break
                continue
            sys.stdout.write(decoder.decode(os.read(master, 65536)))
        sys.stdout.write(decoder.decode(b"", final=True))
        code = proc.wait()
    except BaseException:
        with contextlib.suppress(ProcessLookupError):
            os.killpg(proc.pid, signal.SIGKILL)
        proc.wait()
        raise
    finally:
        os.close(master)
        os.close(slave)
    if shell is not None:
        shell.user_ns["_exit_code"] = code
        if getattr(shell, "system_raise_on_error", False) and code != 0:
            raise subprocess.CalledProcessError(code, cmd)
    return None


def _install() -> None:
    global _PIPED
    shell = rlm.get_ipython() if rlm.get_ipython is not None else None
    if shell is not None and getattr(shell, "system", None) is not system:
        _PIPED = shell.system
        shell.system = system


_install()
