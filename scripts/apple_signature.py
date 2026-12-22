#!/usr/bin/env python3
"""Read a Mach-O's code signature without the tool that wrote it, and refuse one a release may not ship.

    apple_signature.py <mach-o>
    apple_signature.py --selfcheck

A release binary must carry a real signature (a CMS blob, not ad hoc) made with the hardened
runtime, which notarisation requires. rcodesign writes it; this reads the bytes back by the
format, so a flag rcodesign dropped or a file it left unsigned stops the release here.
Exit 0 with one line saying what the signature is, 1 with why it will not do.
"""
import gzip, pathlib, struct, sys

MH_MAGIC_64, LC_CODE_SIGNATURE = 0xFEEDFACF, 0x1D
SUPERBLOB, CODE_DIRECTORY, CMS = 0xFADE0CC0, 0xFADE0C02, 0xFADE0B01
ADHOC, RUNTIME = 0x2, 0x10000


def signature(data):
    """(code directory flags, CMS payload bytes) of a thin 64-bit Mach-O, or a sentence saying what is missing."""
    if len(data) < 32 or struct.unpack_from("<I", data)[0] != MH_MAGIC_64:
        return "not a thin 64-bit Mach-O"
    count, at = struct.unpack_from("<I", data, 16)[0], 32
    for _ in range(count):
        if at + 8 > len(data):
            return "load commands run past the end of the file"
        cmd, size = struct.unpack_from("<II", data, at)
        if cmd == LC_CODE_SIGNATURE:
            off, length = struct.unpack_from("<II", data, at + 8)
            return blobs(data[off:off + length])
        if size < 8:
            return "a load command of no size"
        at += size
    return "no code signature"


def blobs(sig):
    if len(sig) < 12 or struct.unpack_from(">I", sig)[0] != SUPERBLOB:
        return "the signature is not a superblob"
    flags, cms = None, 0
    for i in range(struct.unpack_from(">I", sig, 8)[0]):
        if 12 + 8 * i + 8 > len(sig):
            return "the signature's index runs past its end"
        off = struct.unpack_from(">I", sig, 12 + 8 * i + 4)[0]
        if off + 16 > len(sig):
            return "a signature blob lies past the signature's end"
        magic, length = struct.unpack_from(">II", sig, off)
        if magic == CODE_DIRECTORY and flags is None:
            flags = struct.unpack_from(">I", sig, off + 12)[0]
        elif magic == CMS:
            cms = max(length - 8, 0)
    return "the signature has no code directory" if flags is None else (flags, cms)


def problem(read):
    if isinstance(read, str):
        return read
    flags, cms = read
    if flags & ADHOC or not cms:
        return "signed ad hoc, by no certificate"
    if not flags & RUNTIME:
        return "signed without the hardened runtime, which notarisation requires"
    return ""


FIXTURES = pathlib.Path(__file__).parent / "fixtures/apple_signature"
# Three builds of one empty C program by Apple clang 21: as the linker left it, then signed by
# rcodesign 0.29.0 with a throwaway certificate, with the hardened runtime and without.
CASES = (
    ("runtime", ""),
    ("adhoc", "signed ad hoc, by no certificate"),
    ("plain", "signed without the hardened runtime, which notarisation requires"),
)


def selfcheck():
    """Each bad fixture is refused for the check its own shape isolates."""
    bad = []
    for name, want in CASES:
        read = signature(gzip.decompress((FIXTURES / f"{name}.macho.gz").read_bytes()))
        if problem(read) != want:
            bad.append(f"{name}: read as {problem(read) or 'fine'}")
    adhoc = signature(gzip.decompress((FIXTURES / "adhoc.macho.gz").read_bytes()))
    if not isinstance(adhoc, tuple) or not adhoc[0] & ADHOC:
        bad.append("the adhoc fixture no longer isolates the ad hoc check")
    plain = signature(gzip.decompress((FIXTURES / "plain.macho.gz").read_bytes()))
    if not isinstance(plain, tuple) or not plain[1] or plain[0] & ADHOC or plain[0] & RUNTIME:
        bad.append("the plain fixture no longer isolates the hardened runtime check")
    if isinstance(signature(b"\xcf\xfa\xed\xfe" + bytes(28)), tuple) or isinstance(signature(b"not a binary"), tuple):
        bad.append("a file with no signature, or no Mach-O at all, read as signed")
    print("\n".join(f"FAIL apple_signature selfcheck: {b}" for b in bad) or "ok   apple_signature selfcheck")
    return 1 if bad else 0


def main():
    if sys.argv[1:] == ["--selfcheck"]:
        return selfcheck()
    if len(sys.argv) != 2:
        print(__doc__.strip().splitlines()[2].strip())
        return 2
    read = signature(open(sys.argv[1], "rb").read())
    if why := problem(read):
        print(f"apple_signature: {sys.argv[1]}: {why}")
        return 1
    print(f"apple_signature: {sys.argv[1]}: signed by a certificate ({read[1]} bytes of CMS), hardened runtime")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
