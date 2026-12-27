#!/usr/bin/env python3
"""zig for a Mac link off a Mac, with each `-framework X` and `-lX` passed once; and a check that a
built Mach-O loads each dylib once.

Incident: cargo-zigbuild handed zig every crate's `-framework AVFoundation`, zig's linker kept each
one, and dyld refused Yi Desktop at launch with "duplicate linked dylib". Apple's ld drops repeats.

    CARGO_ZIGBUILD_ZIG_PATH=scripts/zig_once.py cargo zigbuild ...   (runs python-zig, else zig)
    scripts/zig_once.py --check <mach-o>
"""

import os
import shutil
import struct
import sys

LOADS = (0xC, 0x80000018, 0x8000001F, 0x80000023)  # load, weak, reexport, upward dylib


def once(args):
    if not args or args[0] not in ("cc", "c++") or not any("-macos" in arg for arg in args):
        return args
    kept, seen, i = [], set(), 0
    while i < len(args):
        pair = args[i:i + 2] if args[i] in ("-framework", "-weak_framework") else args[i:i + 1]
        key = tuple(pair)
        if len(pair) == 2 or args[i].startswith("-l"):
            if key in seen:
                i += len(pair)
                continue
            seen.add(key)
        kept += pair
        i += len(pair)
    return kept


def dylibs(path):
    data = open(path, "rb").read()
    if data[:4] != b"\xcf\xfa\xed\xfe":
        sys.exit(f"zig_once: {path} is not a thin 64-bit Mach-O")
    (count,) = struct.unpack_from("<I", data, 16)
    at, names = 32, []
    for _ in range(count):
        command, size = struct.unpack_from("<II", data, at)
        if command in LOADS:
            (offset,) = struct.unpack_from("<I", data, at + 8)
            names.append(data[at + offset:at + size].split(b"\0")[0].decode())
        at += size
    return names


def main():
    if sys.argv[1:2] == ["--check"]:
        names = dylibs(sys.argv[2])
        twice = sorted({name for name in names if names.count(name) > 1})
        if twice:
            sys.exit(f"zig_once: {sys.argv[2]} loads {len(twice)} dylibs more than once, which dyld refuses: {twice[0]}")
        print(f"zig_once: {sys.argv[2]} loads each of its {len(names)} dylibs once")
        return
    zig = shutil.which("python-zig") or shutil.which("zig")
    if not zig:
        sys.exit("zig_once: neither python-zig nor zig is on PATH")
    os.execv(zig, [zig, *once(sys.argv[1:])])


if __name__ == "__main__":
    main()
