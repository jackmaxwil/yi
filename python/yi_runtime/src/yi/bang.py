"""``!cmd`` in a cell runs as a plain subprocess: ipykernel's pty reader cost about 120 ms a line
where ``%%bash`` paid 10. Output stays one merged stream, as the pty gave it; ``x = !cmd`` is
IPython's own ``getoutput`` and is left alone."""
from __future__ import annotations

import os
import subprocess
import sys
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
    argv = [_SH, "-c", expanded]
    proc = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        assert proc.stdout is not None
        for line in iter(proc.stdout.readline, b""):
            sys.stdout.write(line.decode("utf-8", "replace"))
        code = proc.wait()
    except BaseException:
        proc.kill()
        proc.wait()
        raise
    finally:
        if proc.stdout is not None:
            proc.stdout.close()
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
