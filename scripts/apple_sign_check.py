#!/usr/bin/env python3
"""Drive the release's signing scripts against a stand-in rcodesign: no certificate, no Apple.

    apple_sign_check.py

apple_sign.sh signs and notarises an executable and an app; package.sh publishes no archive whose
signature failed; package_desktop.sh builds with the builder's paths remapped and packs no app that
still names one. Exit 0 when each holds, 1 naming what did not.
"""
import gzip, os, pathlib, shutil, subprocess, sys, tarfile, tempfile

from apple_signature import FIXTURES, problem, signature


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


def certificate(temp):
    """The three files the release step hands over, and the variables that name them."""
    env = {}
    for name, file in (("YI_APPLE_P12", "p12"), ("YI_APPLE_P12_PASSWORD", "password"), ("YI_APPLE_NOTARY_KEY", "notary.json")):
        (temp / file).write_text("fixture")
        env[name] = str(temp / file)
    return env


def apple_sign_checks():
    with tempfile.TemporaryDirectory() as temp:
        temp = pathlib.Path(temp)
        binary, calls = temp / "yi", temp / "calls"
        binary.write_bytes(gzip.decompress((FIXTURES / "runtime.macho.gz").read_bytes()))
        fake_rcodesign(temp, None)
        env = {**os.environ, "PATH": f"{temp}:{os.environ['PATH']}", "RCODESIGN_CALLS": str(calls), **certificate(temp)}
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
        stub.write_text("#!/usr/bin/env bash\nprintf 'sig\\n' > \"$1.sig\"\n[ \"${STUB_SIGN_FAIL:-}\" != 1 ]\n")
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
        env = {**os.environ, "PATH": f"{bin_dir}:{os.environ['PATH']}", "RCODESIGN_CALLS": str(calls),
               "RCODESIGN_SIGNED": str(signed), **certificate(temp)}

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
        left = sorted(path.name for path in archive_of("0.9.2").parent.glob("yi-0.9.2-*.tar.gz*"))
        if not unsigned.returncode or left:
            bad.append(f"a failed ssh signature exited {unsigned.returncode} and left {left}")
    return bad


def desktop_checks():
    """package_desktop.sh over a stand-in cargo: the flags it hands the build, and a build that leaks."""
    scripts = pathlib.Path(__file__).parent
    bad = []
    with tempfile.TemporaryDirectory() as raw:
        temp = pathlib.Path(raw)
        repo, bin_dir, home = temp / "repo", temp / "bin", temp / "home"
        for name in ("package_desktop.sh", "apple_sign.sh", "seal_archive.sh", "zig_once.py", "guardrails/_common.py"):
            (repo / "scripts" / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(scripts / name, repo / "scripts" / name)
        for tree in ("desktop/tools/package", "python/yi_sdk/src/yi_sdk/kit"):
            shutil.copytree(scripts.parent / tree, repo / tree)
        (repo / "docs").mkdir()
        (repo / "docs/ARCHITECTURE.md").write_text("version: 0.9.0\n")
        bin_dir.mkdir()
        fake_rcodesign(bin_dir, None)
        built, flags = "target/aarch64-apple-darwin/dist", temp / "flags"
        cargo = bin_dir / "cargo"
        cargo.write_text(f"#!/usr/bin/env bash\n[ \"$1\" = fetch ] && exit 0\nprintf %s \"$RUSTFLAGS\" > '{flags}'\n"
                         f"mkdir -p {built}\ncp \"$BUILT\" {built}/yi-desktop\nprintf %s \"${{LEAK:-}}\" >> {built}/yi-desktop\n")
        stub = repo / "scripts/sign.sh"
        stub.write_text("#!/usr/bin/env bash\nprintf 'sig\\n' > \"$1.sig\"\n")
        for script in (cargo, stub):
            script.chmod(0o755)
        binary = temp / "built"
        binary.write_bytes(gzip.decompress((FIXTURES / "plain.macho.gz").read_bytes()))
        roots = {"HOME": home, "CARGO_HOME": temp / "cargo", "RUSTUP_HOME": temp / "rustup"}
        checkout = roots["CARGO_HOME"] / "git/checkouts/rune-1"
        checkout.mkdir(parents=True)
        env = {**os.environ, **{name: str(path) for name, path in roots.items()},
               "PATH": f"{bin_dir}:{os.environ['PATH']}", "RCODESIGN_CALLS": str(temp / "calls"),
               "RUSTFLAGS": "--cfg kept", "BUILT": str(binary)}

        def pack(leak):
            shutil.rmtree(repo / "target", ignore_errors=True)
            done = subprocess.run(["bash", "scripts/package_desktop.sh", "0.9.0", "aarch64-apple-darwin"],
                                  cwd=repo, capture_output=True, text=True, env={**env, "LEAK": leak}, check=False)
            return done, sorted(path.name for path in repo.glob("target/package/*"))

        clean, packed = pack("")
        given = flags.read_text() if flags.exists() else ""
        if clean.returncode or len(packed) != 3:
            bad.append(f"package_desktop.sh packed {packed}: {clean.stdout}{clean.stderr}")
        missing = [str(path) for path in (*roots.values(), checkout) if f"--remap-path-prefix={path}=/" not in given]
        if missing or "--cfg kept" not in given:
            bad.append(f"package_desktop.sh built with {given!r}, which keeps no remap for {missing}")
        for name in ("CARGO_HOME", "RUSTUP_HOME"):
            leaked, packed = pack(f"{roots[name]}/x.rs")
            if not leaked.returncode or packed:
                bad.append(f"an app naming its builder's {name} was packed as {packed}")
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
        base = {**os.environ, "PATH": f"{bin_dir}:{os.environ['PATH']}", "RCODESIGN_CALLS": str(calls)}
        command = ("bash", str(scripts / "apple_sign.sh"), str(app))

        adhoc = subprocess.run(command, capture_output=True, text=True, env=base, check=False)
        adhoc_calls = [line.split()[0] for line in calls.read_text().splitlines()]
        if adhoc.returncode or adhoc_calls != ["sign"]:
            bad.append(f"the ad hoc path ran {adhoc_calls}: {adhoc.stdout}{adhoc.stderr}")

        calls.write_text("")
        signed = subprocess.run(command, capture_output=True, text=True, check=False, env={**base, **certificate(temp)})
        lines = calls.read_text().splitlines()
        seen = [line.split()[0] for line in lines]
        if signed.returncode or seen != ["sign", "notary-submit"] or "runtime" not in lines[0] or "--staple" not in lines[1]:
            bad.append(f"the Developer ID path ran {lines}: {signed.stdout}{signed.stderr}")

        calls.write_text("")
        partial = subprocess.run(command, capture_output=True, text=True, check=False,
                                 env={**base, **certificate(temp), "YI_APPLE_NOTARY_KEY": ""})
        if not partial.returncode or "notarised" in partial.stdout:
            bad.append(f"a certificate with no notary key passed: {partial.stdout}{partial.stderr}")
    return bad


if __name__ == "__main__":
    BAD = apple_sign_checks() + package_checks() + desktop_checks() + app_checks()
    print("\n".join(f"FAIL apple_sign: {b}" for b in BAD) or "ok   apple_sign (executable, app, package, desktop package)")
    sys.exit(1 if BAD else 0)
