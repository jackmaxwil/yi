#!/usr/bin/env python3
"""Read a Mach-O's code signature without the tool that wrote it, and refuse one a release may not ship.

    apple_signature.py <mach-o>
    apple_signature.py --selfcheck

A release binary must carry a real signature (a CMS blob, not ad hoc) made with the hardened
runtime, which notarisation requires. rcodesign writes it; this reads the bytes back by the
format, so a flag rcodesign dropped or a file it left unsigned stops the release here.
Exit 0 with one line saying what the signature is, 1 with why it will not do.
"""
import gzip, os, pathlib, shutil, struct, subprocess, sys, tarfile, tempfile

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


def fake_rcodesign(directory, signed):
    script = directory / "rcodesign"
    lines = [
        "#!/usr/bin/env bash",
        "printf '%s\\n' \"$*\" >> \"$RCODESIGN_CALLS\"",
        "case \"${1:-}\" in",
        "  sign)",
        "    [ \"${RCODESIGN_FAIL_SIGN:-}\" = 1 ] && exit 1",
    ]
    if signed is not None:
        lines += [
            "    last=\"${@: -1}\"",
            "    if [ -f \"$last\" ]; then cp \"$RCODESIGN_SIGNED\" \"$last\"; fi",
        ]
    lines += [
        "    ;;",
        "  notary-submit)",
        "    [ \"${RCODESIGN_FAIL_NOTARY:-}\" = 1 ] && exit 1 ;;",
        "esac",
        "exit 0",
    ]
    script.write_text("\n".join(lines) + "\n")
    script.chmod(0o755)


def apple_sign_checks():
    with tempfile.TemporaryDirectory() as temp:
        temp = pathlib.Path(temp)
        binary, calls = temp / "yi", temp / "calls"
        binary.write_bytes(gzip.decompress((FIXTURES / "runtime.macho.gz").read_bytes()))
        fake_rcodesign(temp, None)
        p12, password, key = (temp / "certificate.p12", temp / "password", temp / "notary.json")
        for path in (p12, password, key):
            path.write_text("fixture")
        env = {**os.environ, "PATH": f"{temp}:{os.environ['PATH']}", "YI_APPLE_P12": str(p12),
               "YI_APPLE_P12_PASSWORD": str(password), "YI_APPLE_NOTARY_KEY": str(key), "RCODESIGN_CALLS": str(calls)}
        command = ("bash", str(pathlib.Path(__file__).with_name("apple_sign.sh")), str(binary))
        signed = subprocess.run(command, capture_output=True, text=True, env=env, check=False)
        seen = [line.split()[0] for line in calls.read_text().splitlines()]
        rejected = subprocess.run(command, capture_output=True, text=True,
                                  env={**env, "RCODESIGN_FAIL_NOTARY": "1"}, check=False)
        failed = [line.split()[0] for line in calls.read_text().splitlines()[len(seen):]]
    bad = []
    if signed.returncode or seen != ["sign", "notary-submit"]:
        bad.append(f"sign then notary-submit ran as {seen}: {signed.stdout}{signed.stderr}")
    if not rejected.returncode or failed != ["sign", "notary-submit"] or "notarised" in rejected.stdout:
        bad.append(f"notary-submit failure read as {rejected.returncode} after {failed}: {rejected.stdout}{rejected.stderr}")
    return bad


def package_checks():
    scripts = pathlib.Path(__file__).parent
    bad = []
    with tempfile.TemporaryDirectory() as raw:
        temp = pathlib.Path(raw)
        repo = temp / "repo"
        (repo / "scripts").mkdir(parents=True)
        for name in ("package.sh", "apple_sign.sh", "apple_signature.py", "seal_archive.sh"):
            shutil.copy2(scripts / name, repo / "scripts" / name)
        stub = repo / "scripts" / "sign.sh"
        stub.write_text("#!/usr/bin/env bash\n[ \"${STUB_SIGN_FAIL:-}\" = 1 ] && exit 1\nprintf 'sig\\n' > \"$1.sig\"\n")
        stub.chmod(0o755)
        (repo / "scripts" / "install.sh").write_text("#!/bin/sh\n")
        for directory in ("python", "skills", "completions"):
            (repo / directory).mkdir()
        for name in ("README.md", "LICENSE", "NOTICE"):
            (repo / name).write_text("fixture\n")
        binary = repo / "target/aarch64-apple-darwin/dist/yi"
        binary.parent.mkdir(parents=True)
        binary.write_bytes(gzip.decompress((FIXTURES / "plain.macho.gz").read_bytes()))
        binary.chmod(0o755)
        signed = temp / "signed"
        signed.write_bytes(gzip.decompress((FIXTURES / "runtime.macho.gz").read_bytes()))
        bin_dir, calls = temp / "bin", temp / "calls"
        bin_dir.mkdir()
        fake_rcodesign(bin_dir, signed)
        p12, password, key = (temp / "p12", temp / "password", temp / "notary.json")
        for path in (p12, password, key):
            path.write_text("fixture")
        env = {**os.environ, "PATH": f"{bin_dir}:{os.environ['PATH']}", "RCODESIGN_CALLS": str(calls),
               "RCODESIGN_SIGNED": str(signed), "YI_APPLE_P12": str(p12),
               "YI_APPLE_P12_PASSWORD": str(password), "YI_APPLE_NOTARY_KEY": str(key)}

        def pack(version, extra):
            return subprocess.run(["bash", "scripts/package.sh", version, "aarch64-apple-darwin"],
                                  cwd=repo, capture_output=True, text=True, env={**env, **extra}, check=False)

        def archive_of(version):
            return repo / f"target/package/yi-{version}-aarch64-apple-darwin.tar.gz"

        good = pack("0.9.0", {})
        archive = archive_of("0.9.0")
        if good.returncode or not archive.is_file():
            bad.append(f"package.sh with a certificate failed: {good.stdout}{good.stderr}")
        else:
            with tarfile.open(archive) as tar:
                data = tar.extractfile("yi-0.9.0-aarch64-apple-darwin/bin/yi").read()
            why = problem(signature(data))
            if why:
                bad.append(f"the archived binary is not Developer ID signed: {why}")
            if not archive.with_name(archive.name + ".sig").is_file():
                bad.append("package.sh left the archive without its ssh signature")
        seen = [line.split()[0] for line in calls.read_text().splitlines()]
        if seen != ["sign", "notary-submit"]:
            bad.append(f"package.sh called rcodesign as {seen}")
        refused = pack("0.9.1", {"RCODESIGN_FAIL_SIGN": "1"})
        if not refused.returncode or archive_of("0.9.1").exists():
            bad.append(f"a failed Apple signature left {archive_of('0.9.1').name} behind ({refused.returncode})")
        unsigned = pack("0.9.2", {"STUB_SIGN_FAIL": "1"})
        if not unsigned.returncode or archive_of("0.9.2").exists() or archive_of("0.9.2").with_name(
                archive_of("0.9.2").name + ".sha256").exists():
            bad.append(f"a failed ssh signature left {archive_of('0.9.2').name} or its sha256 behind ({unsigned.returncode})")
    return bad


def app_checks():
    scripts = pathlib.Path(__file__).parent
    bad = []
    with tempfile.TemporaryDirectory() as raw:
        temp = pathlib.Path(raw)
        bin_dir, calls = temp / "bin", temp / "calls"
        bin_dir.mkdir()
        fake_rcodesign(bin_dir, None)
        app = temp / "Yi Desktop.app"
        (app / "Contents/MacOS").mkdir(parents=True)
        (app / "Contents/MacOS/yi-desktop").write_text("fixture")
        p12, password, key = (temp / "p12", temp / "password", temp / "notary.json")
        for path in (p12, password, key):
            path.write_text("fixture")
        base = {**os.environ, "PATH": f"{bin_dir}:{os.environ['PATH']}", "RCODESIGN_CALLS": str(calls)}
        command = ("bash", str(scripts / "apple_sign_app.sh"), str(app))

        adhoc = subprocess.run(command, capture_output=True, text=True, env=base, check=False)
        adhoc_calls = [line.split()[0] for line in calls.read_text().splitlines()]
        if adhoc.returncode or adhoc_calls != ["sign"]:
            bad.append(f"the ad hoc path ran {adhoc_calls}: {adhoc.stdout}{adhoc.stderr}")

        calls.write_text("")
        signed = subprocess.run(command, capture_output=True, text=True, check=False, env={
            **base, "YI_APPLE_P12": str(p12), "YI_APPLE_P12_PASSWORD": str(password),
            "YI_APPLE_NOTARY_KEY": str(key)})
        lines = calls.read_text().splitlines()
        seen = [line.split()[0] for line in lines]
        if signed.returncode or seen != ["sign", "notary-submit"] or "runtime" not in lines[0] or "--staple" not in lines[1]:
            bad.append(f"the Developer ID path ran {lines}: {signed.stdout}{signed.stderr}")

        calls.write_text("")
        partial = subprocess.run(command, capture_output=True, text=True, check=False,
                                 env={**base, "YI_APPLE_P12": str(p12), "YI_APPLE_P12_PASSWORD": str(password)})
        if not partial.returncode or "notarised" in partial.stdout:
            bad.append(f"a certificate with no notary key passed: {partial.stdout}{partial.stderr}")
    return bad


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
    bad += apple_sign_checks()
    bad += package_checks()
    bad += app_checks()
    print("\n".join(f"FAIL apple_signature selfcheck: {b}" for b in bad) or "ok   apple_signature selfcheck (apple_sign workflow)")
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
