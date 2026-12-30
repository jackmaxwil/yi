#!/usr/bin/env python3
"""warm_worktree.py [--selfcheck]: give a worktree with no build the nearest sibling's, as a copy-on-write clone.

The gate calls it before its first build in a worktree (scripts/gate_slot.py). Cargo judges a build by file times, so a file with
the sibling's bytes takes the sibling's time, and any other is stamped now: cargo then rebuilds just what it would rebuild in the
sibling after the same edits. Nothing here is trusted over cargo, and any trouble leaves the worktree cold, as it was.
"""
import fcntl, filecmp, os, pathlib, shutil, subprocess, sys, tempfile

ROOT = pathlib.Path(__file__).resolve().parents[1]
OTHER = ("target/*/.fingerprint", "target/*/*/.fingerprint", "desktop/target/*/.fingerprint")
PARTS = (".fingerprint", "build", "deps")


def git(root, *args):
    return subprocess.run(("git", "-C", str(root), *args), capture_output=True, text=True, timeout=60, check=True).stdout


def siblings(root):
    """The other worktrees that hold a debug build, fewest differing sources first."""
    listed = [pathlib.Path(line[9:]) for line in git(root, "worktree", "list", "--porcelain").splitlines() if line.startswith("worktree ")]
    built = [path for path in listed if path != root and (path / "target/debug/.fingerprint").is_dir()]
    gap = lambda path: len(git(root, "diff", "--name-only", "HEAD", git(path, "rev-parse", "HEAD").strip(), "--", "crates", "vendor", "Cargo.lock",
                               "Cargo.toml", ".cargo", "rust-toolchain.toml").splitlines())
    return sorted(built, key=gap)


def idle(seed):
    """Cargo's own build locks on `seed`, held shared so no build starts under the clone; None while one runs."""
    held = []
    for lock in sorted((seed / "target/debug").glob(".cargo*lock")):
        file = open(lock, "rb")
        try:
            fcntl.flock(file, fcntl.LOCK_SH | fcntl.LOCK_NB)
        except BlockingIOError:
            return None
        held.append(file)
    return held


def forget(debug, seed):
    """Drop what a clone may not reuse: every test binary of ours, which holds its worktree's absolute paths
    (CARGO_MANIFEST_DIR, CARGO_BIN_EXE), and a build script's run that watches the seed's own files."""
    for unit in debug.glob(".fingerprint/yi-*"):
        for file in (*unit.glob("test-*"), *unit.glob("dep-test-*")):
            file.unlink()
    for output in debug.glob("build/*/output"):
        if f"rerun-if-changed={seed}/" in output.read_text(errors="replace"):
            shutil.rmtree(debug / ".fingerprint" / output.parent.name, ignore_errors=True)


def restamp(root, seed):
    """Every file and folder whose content is the seed's takes the seed's time; every other one is stamped now."""
    differ = set()
    for name in git(root, "ls-files", "-z", "--cached", "--others", "--exclude-standard").split("\0"):
        mine, theirs = root / name, seed / name
        if not name or not mine.is_file():
            continue
        if theirs.is_file() and filecmp.cmp(mine, theirs, shallow=False):
            os.utime(mine, ns=(theirs.stat().st_atime_ns, theirs.stat().st_mtime_ns))
        else:
            os.utime(mine)
            differ.update(mine.parents)
    # A build script watches a folder by its newest entry, the folders in it included.
    for name in git(root, "ls-tree", "-r", "-d", "--name-only", "-z", "HEAD").split("\0"):
        mine, theirs = root / name, seed / name
        if name and mine.is_dir():
            same = mine not in differ and theirs.is_dir() and git_names(mine) == git_names(theirs)
            os.utime(mine, ns=(theirs.stat().st_atime_ns, theirs.stat().st_mtime_ns)) if same else os.utime(mine)


def git_names(folder):
    return {entry.name for entry in os.scandir(folder) if entry.name != "__pycache__"}


def clone(source, target):
    subprocess.run(("cp", "-cRp", str(source), str(target)), check=True, capture_output=True, timeout=300)


def warm(root=ROOT, copy=clone, say=print):
    """Whether `root` was given a sibling's build."""
    # A build kept elsewhere in this worktree is judged by the same file times, which a clone would turn back.
    if (root / "target/debug").exists() or any(any(root.glob(kept)) for kept in OTHER):
        return False
    for seed in siblings(root):
        locks = idle(seed)
        if locks is None:
            continue
        half = root / f"target/warming.{os.getpid()}"
        try:
            half.mkdir(parents=True)
            for part in PARTS:
                copy(seed / "target/debug" / part, half / part)
            forget(half, seed)
            restamp(root, seed)
            half.rename(root / "target/debug")
        finally:
            shutil.rmtree(half, ignore_errors=True)
            for lock in locks:
                lock.close()
        say(f"warm: this worktree had no build, so it starts from a clone of {seed}'s", flush=True)
        return True
    return False


CRATE = {"Cargo.toml": '[workspace]\nmembers = ["one", "two"]\nresolver = "3"\n', ".gitignore": "target\n", "data/a.txt": "1", "vendor/keep": "",
         "one/Cargo.toml": '[package]\nname = "yi-one"\nversion = "0.0.0"\nedition = "2024"\n', "one/src/lib.rs": "pub const DATA: &str = env!(\"DATA\");\n",
         "one/build.rs": 'fn main() {\n    println!("cargo::rerun-if-changed=../data");\n    println!("cargo::rustc-env=DATA={}", std::fs::read_to_string("../data/a.txt").unwrap());\n}\n',
         "two/Cargo.toml": '[package]\nname = "yi-two"\nversion = "0.0.0"\nedition = "2024"\n[dependencies]\nyi-one = { path = "../one" }\n',
         "two/src/lib.rs": "pub use yi_one::DATA;\n", "two/tests/at.rs": '#[test]\nfn at() { println!("{} {}", env!("CARGO_MANIFEST_DIR"), yi_two::DATA); }\n'}


def selfcheck():
    """Real cargo over a two-crate workspace: what a cloned worktree rebuilds, and what its tests then read."""
    bad = []
    env = {key: value for key, value in os.environ.items() if not key.startswith(("CARGO", "GIT_", "RUST"))} | {"RUSTC_WRAPPER": "", "CARGO_INCREMENTAL": "0"}
    with tempfile.TemporaryDirectory() as tmp:
        seed, new = pathlib.Path(tmp).resolve() / "seed", pathlib.Path(tmp).resolve() / "new"
        run = lambda *args: git(seed, "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", *args)
        cargo = lambda at, *args: subprocess.run(("cargo", args[0], "--offline", *args[1:]), cwd=at, env=env, capture_output=True, text=True, timeout=120)
        for path, text in CRATE.items():
            (seed / path).parent.mkdir(parents=True, exist_ok=True)
            (seed / path).write_text(text)
        run("init", "-q", "-b", "main"); run("add", "-A"); run("commit", "-qm", "seed")
        run("worktree", "add", "-q", "--detach", str(new))
        # Changed before the seed is built, so only the stamp tells cargo the clone's copy is another file.
        (new / "data/a.txt").write_text("2")
        if (built := cargo(seed, "test")).returncode:
            return [f"the seed did not build: {built.stderr[-300:]}"]
        locks = [open(path, "rb") for path in (seed / "target/debug").glob(".cargo*lock")]
        for lock in locks:
            fcntl.flock(lock, fcntl.LOCK_EX)
        if not locks or warm(new, say=lambda *a, **k: None):
            bad.append("a sibling with a build running was cloned")
        for lock in locks:
            lock.close()
        (new / "desktop/target/debug/.fingerprint").mkdir(parents=True)
        if warm(new, say=lambda *a, **k: None):
            bad.append("a worktree whose other build reads the same file times was warmed")
        shutil.rmtree(new / "desktop")
        if not warm(new, say=lambda *a, **k: None):
            return [*bad, "a worktree with no build was not warmed"]
        if warm(new):
            bad.append("a worktree with a build was cloned over")
        said = cargo(new, "test", "--", "--nocapture")
        if f"{new}/two 2" not in said.stdout:
            bad.append(f"the cloned worktree's test did not read its own path and data: {said.stdout[-300:]}{said.stderr[-300:]}")
        (new / "data/a.txt").write_text("1")
        shutil.rmtree(new / "target")
        warm(new, say=lambda *a, **k: None)
        if "Compiling" in (said := cargo(new, "build").stderr):
            bad.append(f"a worktree with the seed's own sources rebuilt: {said}")
        if f"{new}/two 1" not in (said := cargo(new, "test", "--", "--nocapture").stdout):
            bad.append(f"a test the clone brought ran with the seed's path: {said[-300:]}")
    return bad


if __name__ == "__main__":
    if sys.argv[1:] == ["--selfcheck"]:
        from unittest import mock
        if sys.platform != "darwin":
            sys.exit(print("ok warm_worktree selfcheck (nothing to check: it clones on a Mac's disk alone)"))
        rows = selfcheck()
        for rule, stand_in in (("forget", lambda *args: None), ("restamp", lambda *args: None), ("idle", lambda seed: [])):
            with mock.patch.object(sys.modules[__name__], rule, stand_in):
                rows += [] if selfcheck() else [f"the cases pass with {rule} disabled, so they refute nothing"]
        print("\n".join(f"FAIL warm_worktree: {row}" for row in rows) or "ok warm_worktree selfcheck")
        sys.exit(1 if rows else 0)
    if len(sys.argv) != 1:
        sys.exit(__doc__)
    try:
        sys.platform == "darwin" and warm()
    except (OSError, subprocess.SubprocessError, shutil.Error) as err:
        print(f"warm: this worktree builds cold ({type(err).__name__}: {err})", file=sys.stderr)
