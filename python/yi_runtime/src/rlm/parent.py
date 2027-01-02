"""The kernel's watch on the process that started it, which a SIGKILL gives no time to clean up."""

from __future__ import annotations

import contextlib
import os
import threading
import time

_POLL_S = 0.5


def watch() -> None:
    """Started as the kernel boots, before any cell."""
    host = os.environ.pop("RLM_PARENT_PID", "")
    if host.isdigit():
        threading.Thread(target=_watch, args=(int(host),), name="yi-parent", daemon=True).start()


def _watch(host: int) -> None:
    while os.getppid() == host:
        time.sleep(_POLL_S)
    end()


def end() -> None:
    """Ends every program this kernel started, then the kernel: once it is gone they are nobody's."""
    try:
        import psutil

        for program in psutil.Process().children(recursive=True):
            with contextlib.suppress(psutil.Error):
                program.kill()
    finally:
        os._exit(1)
