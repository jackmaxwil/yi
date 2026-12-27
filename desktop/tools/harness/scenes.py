#!/usr/bin/env python3
"""Scene runner: render every registered scene headless, in parallel, and check parity scenes.

Usage: scenes.py [--only PREFIX] [--jobs N]. Writes target/scenes/<pane>/<state>.png and
.tree.json. Exit 0 when every scene rendered (and every parity check passed), 1 otherwise.
"""

import argparse
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BIN = ROOT / "target/debug/yi-desktop"
OUT = ROOT / "target/scenes"
PARITY = ROOT / "tools/parity/parity.py"
TIMEOUT = 120
# A scene of a whole window is compared with the whole mockup frame it draws, bars and panes together.
WHOLE = {"shell/everything": "1"}
# The scenes drawn at a phone's size, not the default window's.
PHONE = ["thread-list", "narrow", "narrow-approval", "narrow-keyboard", "narrow-all", "narrow-all-fed"]
# The iPhone 17 Pro the owner read real sessions on.
PRO = ["narrow-tools", "narrow-told", "narrow-bar", "narrow-list", "narrow-kernel", "narrow-switch"]
PRO += ["narrow-changes", "narrow-commit", "narrow-bring", "narrow-work-trail", "narrow-work-trail-thinking"]
PRO += [f"narrow-file{more}" for more in ("", "-typed", "-long", "-menu")]
PRO += ["narrow-work-going", "narrow-work-done", "narrow-work-open", "narrow-work-rows", "narrow-page"]
PRO += ["narrow-again", "narrow-menu", "narrow-list-setting", "narrow-servers", "narrow-settings", "narrow-secret", "narrow-limits", "narrow-skills", "narrow-asked", "narrow-projects", "narrow-update", "narrow-watching"]
PRO += ["narrow-spec-missing", "narrow-plan-needs-you", "narrow-plan-groups"]
SIZES = {f"shell/{name}": "390x844" for name in PHONE}
SIZES |= {f"shell/{name}": "402x874" for name in PRO}
# An iPad's window a point under the grid's floor, and at its full width.
# The owner's iPhone 17 Pro, where the composer's row ran out of room, and a file changed under words.
SIZES |= {"shell/narrow-composer": "402x874", "code/changed-under-phone": "402x874"}
SIZES |= {"code/settle-phone": "402x874", "code/settled-phone": "402x874"}
SIZES |= {f"code/{name}-phone": "402x874" for name in ["timeline", "timeline-change", "timeline-renamed", "who-wrote"]}
SIZES |= {f"code/{name}-phone": "402x874" for name in ("carded", "outlined", "trust", "changes")}
SIZES |= {f"search/{name}-phone": "402x874" for name in ("chosen", "replaced")}
SIZES |= {f"{name}-phone": "402x874" for name in ["debugger/mockup", "debugger/not-started", "code/breakpoints", "code/margin"]}
SIZES |= {f"tests/{name}-phone": "402x874" for name in ("listed", "failed")}
SIZES |= {name: "402x874" for name in ("code/test-signs-phone", "code/test-signs-unbuilt-phone")}
SIZES["code/margin-narrow"] = "320x640"
SIZES |= {"shell/ipad-narrow": "719x1024", "shell/ipad-wide": "1024x768"}
SIZES |= {"shell/ipad-list-setting": "1024x768", "shell/ipad-update": "1366x1024"}


def run(cmd):
    """(exit code, last output lines) of a command run from the lane root."""
    try:
        done = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, timeout=TIMEOUT)
    except subprocess.TimeoutExpired:
        return 124, f"timed out after {TIMEOUT} s"
    lines = (done.stdout + done.stderr).strip().splitlines()
    # A layout Rune itself reports as broken (a scroll area with no height) fails the render.
    warned = [line for line in lines if line.startswith("rune: scroll viewport") or line.startswith("rune: growth stack")]
    if warned and done.returncode == 0:
        return 3, warned[0][:300]
    return done.returncode, "\n".join(lines[-5:])


def render(name):
    """One problem line, or None when the scene rendered (and matched the mockup, if it is one)."""
    png, tree = OUT / f"{name}.png", OUT / f"{name}.tree.json"
    png.parent.mkdir(parents=True, exist_ok=True)
    size = ["--size", SIZES[name]] if name in SIZES else []
    code, tail = run([str(BIN), "--scene", name, *size, "--snap", str(png), "--tree", str(tree)])
    if code != 0:
        return f"{name}: exit {code}: {tail}"
    if not (png.is_file() and png.stat().st_size and tree.is_file() and tree.stat().st_size):
        return f"{name}: no picture or tree written"
    slug, _, state = name.partition("/")
    if name in WHOLE:
        against = ["--frame", WHOLE[name]]
    elif state == "mockup":
        against = ["--pane", slug]
    else:
        return None
    if not PARITY.exists():
        print(f"scenes: {name}: parity not installed")
        return None
    code, tail = run([sys.executable, str(PARITY), "--tree", str(tree), *against])
    return None if code == 0 else f"{name}: parity exit {code}: {tail}"


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--only", default="", help="render only scenes whose name starts with this")
    parser.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    args = parser.parse_args()
    code, tail = run(["cargo", "build", "-q", "-p", "yi-desktop", "--features", "tooling"])
    if code != 0:
        print(f"scenes: build failed: {tail}")
        return 1
    listed = subprocess.run([str(BIN), "--list-scenes"], cwd=ROOT, capture_output=True, text=True)
    names = [n for n in listed.stdout.split() if n.startswith(args.only)]
    if listed.returncode != 0 or not names:
        print(f"scenes: none to render (list exit {listed.returncode}, only {args.only!r})")
        return 1
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        problems = [p for p in pool.map(render, names) if p]
    for p in problems:
        print(f"scenes: {p}")
    print(f"scenes: {len(names)} rendered to {OUT.relative_to(ROOT)}, {len(problems)} failed")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
