#!/usr/bin/env python3
"""Open a command in a real Ghostty window on macOS and screenshot that window.

    scripts/ghostty_shot.py --title yi-live --out /tmp/live.png --size 170x50 -- /path/script

Launches /Applications/Ghostty.app/Contents/MacOS/ghostty directly (never `open -na
Ghostty.app`: a LaunchServices-started instance leaves its /usr/bin/login child spinning at
100% CPU and renders a blank window). Finds the window by title through CoreGraphics and
captures it with `screencapture -l`, so the PNG is the grid Ghostty painted.
"""
from __future__ import annotations

import argparse
import hashlib
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path
import tui_see

GHOSTTY = Path("/Applications/Ghostty.app/Contents/MacOS/ghostty")
SWIFT = r"""
import CoreGraphics
import Foundation
let want = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : ""
if let info = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] {
  for w in info {
    let owner = w[kCGWindowOwnerName as String] as? String ?? ""
    let name = w[kCGWindowName as String] as? String ?? ""
    if owner.contains("Ghostty") && name == want {
      print(w[kCGWindowNumber as String] as? Int ?? 0); break
    }
  }
}
"""


def finder() -> Path:
    digest = hashlib.sha256(SWIFT.encode()).hexdigest()[:12]
    exe = Path(tempfile.gettempdir()) / f"ghostty-shot-window-{digest}"
    if not exe.exists():
        src = exe.with_suffix(".swift")
        src.write_text(SWIFT)
        subprocess.run(["swiftc", "-O", str(src), "-o", str(exe)], check=True,
                       stderr=subprocess.DEVNULL)
    return exe


def window_id(title: str) -> int:
    out = subprocess.run([str(finder()), title], capture_output=True, text=True).stdout.strip()
    return int(out) if out.isdigit() else 0


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--title", default="yi-shot")
    parser.add_argument("--out", required=True)
    parser.add_argument("--size", default="170x50")
    parser.add_argument("--wait", type=float, default=15.0)
    parser.add_argument("--keep", action="store_true")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    if not command:
        parser.error("a command to run is required after --")
    cols, rows = args.size.split("x")
    title = f"{args.title} {os.getpid()}"
    argv = tui_see.terminal_argv("ghostty", cols, rows, command)
    argv[0] = str(GHOSTTY)
    argv.insert(1, f"--title={title}")
    proc = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)  # nosemgrep: dangerous-subprocess-use-tainted-env-args Direct argv exec of the chosen command, no shell.
    try:
        deadline = time.time() + args.wait
        wid = 0
        while time.time() < deadline and not wid:
            time.sleep(0.4)
            wid = window_id(title)
        if not wid:
            print(f"ghostty_shot: no window titled {title!r}", file=sys.stderr)
            return 1
        time.sleep(2.0)
        subprocess.run(["screencapture", "-x", "-l", str(wid), args.out], check=True)
        print(f"{wid} {args.out}")
        if args.keep:
            proc.wait()
        return 0
    finally:
        if not args.keep:
            proc.terminate()


if __name__ == "__main__":
    sys.exit(main())
