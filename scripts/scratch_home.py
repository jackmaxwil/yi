import fcntl
import json
import os
import shutil
import tempfile
import time
from pathlib import Path

_HELD = []


def temp_dir(prefix: str, root=None) -> Path:
    """A folder no later run clears while this process lives. What a killed run left goes first."""
    root = Path(root or tempfile.gettempdir())
    for left in root.glob(f"{prefix}*"):
        try:
            if left.is_symlink() or time.time() - left.stat().st_mtime < 3600:
                continue
            lock = os.open(left, os.O_RDONLY | os.O_DIRECTORY)
        except OSError:
            continue
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            shutil.rmtree(left, ignore_errors=True)
        except OSError:
            pass
        finally:
            os.close(lock)
    made = Path(tempfile.mkdtemp(prefix=prefix, dir=root))
    _HELD.append(os.open(made, os.O_RDONLY))
    fcntl.flock(_HELD[-1], fcntl.LOCK_SH)
    return made


def scratch_config(root: Path, extra=None) -> Path:
    home = root / "home"
    (home / ".yi").mkdir(parents=True)
    config = {"kernel": {"prewarm": False}, **(extra or {})}
    (home / ".yi/config.json").write_text(json.dumps(config, separators=(",", ":")))
    return home
