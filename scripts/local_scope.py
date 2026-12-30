#!/usr/bin/env python3
"""What the gate runs on a developer's machine: what this branch changed can turn red. The forge runs all of it.

    local_scope.py crates            cargo's package arguments for clippy; nothing when no Rust changed
    local_scope.py dependents        the same for the crates built on a changed one
    local_scope.py test              run the tests that reach the change
    local_scope.py test --list       name them and their count, running none
    local_scope.py reached <key...>  the keys the change reaches: a key is a path, a folder or several joined by commas
    local_scope.py --selfcheck       every rule, then each one disabled in turn

With CI or GATE_ALL set, or when the branch cannot be read, every answer is "all of it".
A test module is one file under a crate's tests/. A changed crate runs its unit tests; each changed test module runs; so does
every test module that names a changed source file's module, or an uncommon item the change touched. A file outside the crates
picks the modules that name it. What every crate builds from (the lock file, a toolchain or cargo setting) runs the whole suite.
ponytail: names, not a coverage map. Over 305 merges it picked 83% of the test modules the merge also changed, from the source
change alone; a test that reaches the change only through the binary is the rest, and the forge runs it.
"""
import collections, functools, os, pathlib, re, subprocess, sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import lane_scope  # noqa: E402

ROOT = lane_scope.ROOT
WORD = re.compile(r"\w+")
ITEM = r"\b(?:fn|struct|enum|trait|type|const|static|impl)\s+(\w+)"
# git's hunk header names the item a changed line sits in; a changed line may declare one itself.
TOUCHED = re.compile(rf"^(?:@@[^@]*@@.*?|[-+].*?){ITEM}", re.M)
# An item this share of the test modules name says nothing about which one tests it: `new`, `path`, `read`.
COMMON = 0.03
UNIT = "unit tests"
WHOLE = ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo", ".config", "vendor")
KIT = "python/yi_sdk/src/yi_sdk/kit"


def everything():
    return bool(os.environ.get("CI") or os.environ.get("GATE_ALL"))


def touched(root=ROOT):
    """Paths changed since the branch left origin/main, the working tree and untracked files included."""
    # Unquoted: git writes a non-ASCII name in quotes and octal, which no rule here would match.
    fork = lane_scope.git(root, "merge-base", "HEAD", "origin/main").strip()
    names = (lane_scope.git(root, "diff", "-z", "--name-only", "--no-renames", fork), lane_scope.git(root, "ls-files", "-z", "--others", "--exclude-standard"))
    return sorted({name for listed in names for name in listed.split("\0") if name})


def hunks(root=ROOT):
    """{path: its diff since the fork, no context lines} for the crates' sources; an untracked file is all new."""
    fork = lane_scope.git(root, "merge-base", "HEAD", "origin/main").strip()
    diff = lane_scope.git(root, "diff", "-U0", "--no-renames", "--no-ext-diff", fork, "--", "crates")
    found = {part.split("\n", 1)[0].split(" b/")[-1]: part for part in diff.split("diff --git ")[1:]}
    for path in lane_scope.git(root, "ls-files", "--others", "--exclude-standard", "--", "crates").splitlines():
        if path.endswith(".rs"):
            found[path] = "".join(f"+{line}\n" for line in (root / path).read_text(errors="replace").splitlines())
    return found


@functools.cache
def modules(root=ROOT):
    """{(crate, module): text} over every crates/<crate>/tests/<module>.rs; the harness file is no module."""
    return {(file.parts[-3], file.stem): file.read_text(errors="replace")
            for file in sorted((root / "crates").glob("*/tests/*.rs")) if file.stem != "integration"}


@functools.cache
def words(root=ROOT):
    return {key: frozenset(WORD.findall(text)) for key, text in modules(root).items()}


@functools.cache
def rare(root=ROOT):
    """The words few enough test modules use to point at one."""
    count = collections.Counter(word for used in words(root).values() for word in used)
    return frozenset(word for word, n in count.items() if n <= max(2, COMMON * len(words(root))))


def by_module(crate, path, root):
    """Test modules that name the changed file's top module: `yi_x::mod`, or a same-crate test file called after it."""
    module = path.split("/")[3].removesuffix(".rs")
    if module in ("lib", "main"):
        return set()
    use = re.compile(rf"\byi_{crate.replace('-', '_')}::(?:\{{[^;]*?\b)?{re.escape(module)}\b")
    return {key for key, text in modules(root).items() if (key[0] == crate and key[1].startswith(module)) or use.search(text)}


def by_item(crate, diff, root):
    """Test modules that name a rare item the change touched, in this crate or one that uses it."""
    names, crate_word = set(TOUCHED.findall(diff)) & rare(root), f"yi_{crate.replace('-', '_')}"
    return {key for key, used in words(root).items() if names & used and (key[0] == crate or crate_word in used)}


def by_name(path, root):
    """Test modules that name a file that is no Rust source, by its name or its folder's."""
    pure = pathlib.PurePath(path)
    return {key for key, text in modules(root).items() if pure.name in text or (len(pure.parts) > 2 and f"{pure.parent.name}/" in text)}


def pick(paths, diffs, root=ROOT):
    """({(crate, module or UNIT)}, None), or (None, why) when the whole suite has to run."""
    picked, held = set(), modules(root)
    for path in paths:
        parts = path.split("/")
        crate, place = (parts[1], parts[2]) if parts[0] == "crates" and len(parts) > 2 else ("", "")
        if lane_scope.within(path, WHOLE):
            return None, f"every crate builds or tests from {path}"
        if not crate:
            picked |= by_name(path, root)
        elif place != "tests":
            picked |= {(crate, UNIT)}
            picked |= by_module(crate, path, root) | by_item(crate, diffs.get(path, ""), root) if path.endswith(".rs") and len(parts) > 3 else by_name(path, root)
        elif len(parts) == 4 and (crate, pathlib.PurePath(path).stem) in held:
            picked.add((crate, pathlib.PurePath(path).stem))
        elif (root / path).exists() or len(parts) > 4:
            shared = {key for key, used in words(root).items() if key[0] == crate and pathlib.PurePath(path).stem in used}
            picked |= by_name(path, root) or shared or {key for key in held if key[0] == crate}
            # A crate's src may include a file from tests/ by `#[path]`, which makes it a unit test.
            picked |= {(crate, UNIT)} if path.endswith(".rs") else set()
    return picked, None


def filterset(picked, root=ROOT):
    """nextest's `-E` expression. It refuses a binary() that names none, so a module of the harness file goes by test name."""
    terms = []
    for crate, module in sorted(picked):
        harness = root / "crates" / crate / "tests/integration.rs"
        if module == UNIT:
            terms.append(f"(package(=yi-{crate}) & (kind(lib) + kind(bin)))")
        elif harness.is_file() and re.search(rf"^\s*(?:pub )?mod {re.escape(module)};", harness.read_text(), re.M):
            terms.append(f"(package(=yi-{crate}) & binary(=integration) & test(/^{module}::/))")
        else:
            terms.append(f"(package(=yi-{crate}) & binary(={module}))")
    return " + ".join(terms)


def crates_of(paths, root=ROOT):
    return sorted({path.split("/")[1] for path in paths if path.startswith("crates/") and (root / "crates" / path.split("/")[1] / "Cargo.toml").is_file()})


def packages(crates):
    return [arg for crate in crates for arg in ("-p", f"yi-{crate}")]


def clippy(paths, root=ROOT):
    """Package arguments: the changed crates, all of them when what they build from changed, none when no Rust did."""
    return ["--workspace"] if any(lane_scope.within(path, (*WHOLE, "clippy.toml")) for path in paths) else packages(crates_of(paths, root))


def dependents(paths, root=ROOT):
    """Package arguments: the crates that build on one whose sources changed, the changed ones left out."""
    if clippy(paths, root) == ["--workspace"]:
        return []
    sources = {f"yi-{crate}" for crate in crates_of([path for path in paths if not re.match(r"crates/[^/]+/tests/", path)], root)}
    users = lane_scope.dependents(sources, lane_scope.members(root)) - {f"yi-{crate}" for crate in crates_of(paths, root)}
    return [arg for name in sorted(users) for arg in ("-p", name)]


@functools.cache
def reads(script, root=ROOT):
    """A script, the scripts it imports, all the way down, and the ones it names itself; a baseline it names is data every ratchet moves."""
    todo, found = [script], set()
    while todo:
        path = todo.pop()
        file = root / path
        if path in found or not file.is_file():
            continue
        found.add(path)
        text = file.read_text(errors="replace")
        todo += [name for name in lane_scope.SCRIPT.findall(text) if path == script and "/baselines/" not in name]
        for listed, source in lane_scope.IMPORT.findall(text) if file.suffix == ".py" else ():
            for module in (listed or source).split(","):
                name = module.split()[0].split(".")[0] + ".py"
                todo += [str(near.relative_to(root)) for near in (file.parent / name, root / "scripts" / name, root / "scripts/guardrails" / name,
                                                                  root / KIT / name) if near.is_file()]
    return frozenset(found)


def reached(keys, paths, root=ROOT):
    return [key for key in keys if any(lane_scope.within(path, [one]) or path in reads(one, root) for one in key.split(",") for path in paths)]


def run_tests(listing):
    paths = [] if everything() else touched()
    picked, why = (None, "CI or GATE_ALL is set") if everything() else pick(paths, hunks())
    if picked is None:
        print(f"local_scope: the whole suite, since {why}", flush=True)
        args = ["--workspace"]
    elif not picked:
        return print("local_scope: no test reaches this branch's changes; the forge runs the suite") or 0
    else:
        crates = sorted({crate for crate, _ in picked})
        print(f"local_scope: {len(picked)} of {len(modules()) + len(list(ROOT.glob('crates/*/Cargo.toml')))} test groups reach this branch's changes"
              f" ({', '.join(crates)}); the forge runs the suite, `just test-all` runs it here", flush=True)
        args = [*packages(crates), "-E", filterset(picked)]
    if listing:
        print("\n".join(f"{crate} {module}" for crate, module in sorted(picked or ())))
        return 0
    return subprocess.run(["cargo", "nextest", "run", *args, "--no-tests", "pass", "--no-fail-fast", "--profile", "default" if os.environ.get("CI") else "local",
                           "--", "--skip", "linked_tables"], cwd=ROOT).returncode


SEED = {
    "Cargo.toml": "", "crates/a/Cargo.toml": "", "crates/b/Cargo.toml": "", "docs/x.md": "", "README.md": "",
    "crates/a/src/lib.rs": "pub mod wall;\npub mod other;\n", "crates/a/src/wall.rs": "pub fn seldom() {}\n", "crates/a/src/deep/rung.rs": "",
    "crates/a/tests/integration.rs": "mod walls;\nmod far;\n", "crates/a/tests/walls.rs": "new()", "crates/a/tests/far.rs": "new() support::kit README.md",
    "crates/a/tests/alone.rs": "new()", "crates/a/tests/support/kit.rs": "", "crates/a/tests/fixtures/plans/p.json": "", "crates/a/tests/fixtures/q.json": "",
    "crates/b/tests/integration.rs": "mod user;\nmod rarely;\nmod stranger;\n", "crates/b/tests/user.rs": "use yi_a::{other, wall}; new()",
    "crates/b/tests/rarely.rs": 'yi_a; seldom(); new(); "plans/"', "crates/b/tests/stranger.rs": "seldom() new()",
    "scripts/top.py": "import low\n", "scripts/low.py": "import kitty\n", "scripts/named.py": 'RUN = "scripts/tool.sh"\nLOCK = "scripts/guardrails/baselines/x.json"\n', "scripts/tool.sh": "", "scripts/guardrails/baselines/x.json": "", f"{KIT}/kitty.py": "",
}
PICKS = (
    (["crates/a/src/wall.rs"], {}, {("a", UNIT), ("a", "walls"), ("b", "user")}, "a module picks its crate's unit tests and the tests that name it"),
    (["crates/a/src/deep/rung.rs"], {"crates/a/src/deep/rung.rs": "@@ -1 +1 @@ pub fn seldom() {\n+    1\n"}, {("a", UNIT), ("b", "rarely")},
     "a touched item picks the test that names it, in a crate that uses this one"),
    (["crates/a/src/lib.rs"], {"crates/a/src/lib.rs": "+pub fn new() {}\n"}, {("a", UNIT)}, "an item most tests name picks none of them"),
    (["crates/a/tests/alone.rs"], {}, {("a", "alone")}, "a changed test module runs alone"),
    (["crates/a/tests/support/kit.rs"], {}, {("a", UNIT), ("a", "far")}, "a test helper picks the modules that use it"),
    (["crates/a/tests/fixtures/plans/p.json"], {}, {("b", "rarely")}, "a fixture picks the module that names its folder"),
    (["crates/a/tests/fixtures/q.json"], {}, {("a", "walls"), ("a", "far"), ("a", "alone")}, "a fixture nothing names picks its crate's modules"),
    (["README.md", "docs/x.md"], {}, {("a", "far")}, "a file outside the crates picks the module that names it"),
    (["crates/a/src/wall.rs", "Cargo.lock"], {}, None, "the lock file runs the whole suite"),
)
REFUTES = {"module": ("by_module", lambda *args: set()), "item": ("by_item", lambda *args: set()), "name": ("by_name", lambda *args: set()),
           "whole": ("WHOLE", ()), "common": ("COMMON", 1.0)}


def cases(root):
    for cached in (modules, words, rare, reads):
        cached.cache_clear()
    bad = []
    for paths, diffs, want, how in PICKS:
        got, _ = pick(paths, diffs, root)
        if got != want:
            bad.append(f"{how}: {paths} picked {sorted(got) if got is not None else 'the whole suite'}")
    for paths, want in ((["crates/a/src/wall.rs", "docs/x.md"], ["-p", "yi-a"]), (["docs/x.md"], []), (["crates/a/x.rs", "Cargo.lock"], ["--workspace"]),
                        (["crates/gone/src/lib.rs"], [])):
        if (got := clippy(paths, root)) != want:
            bad.append(f"clippy over {paths} took {got}, not {want}")
    said = filterset({("a", UNIT), ("a", "walls"), ("a", "alone")}, root)
    if said != "(package(=yi-a) & binary(=alone)) + (package(=yi-a) & (kind(lib) + kind(bin))) + (package(=yi-a) & binary(=integration) & test(/^walls::/))":
        bad.append(f"the filter reads {said}")
    keys = ["scripts/top.py", "scripts/named.py", "docs,evals"]
    for path, want in ((f"{KIT}/kitty.py", keys[:1]), ("scripts/tool.sh", keys[1:2]), ("docs/x.md", keys[2:]), ("README.md", []), ("scripts/guardrails/baselines/x.json", [])):
        if (got := reached(keys, [path], root)) != want:
            bad.append(f"{path} reached {got}, not {want}")
    return bad


def selfcheck():
    import tempfile
    from unittest import mock
    here = sys.modules[__name__]
    with tempfile.TemporaryDirectory(prefix="yi-local-scope-") as tmp:
        root = pathlib.Path(tmp).resolve()
        for path, text in SEED.items():
            (root / path).parent.mkdir(parents=True, exist_ok=True)
            (root / path).write_text(text)
        bad = cases(root)
        for rule, (name, stand_in) in REFUTES.items():
            with mock.patch.object(here, name, stand_in):
                bad += [] if cases(root) else [f"the cases pass with the {rule} rule disabled, so they refute nothing"]
    users = [name for name in dependents(["crates/console/src/lib.rs"]) if name != "-p"]
    if users != ["yi-cli"] or dependents(["crates/console/tests/drive.rs"]):
        bad.append(f"a changed yi-console source is built on by {users}, not yi-cli alone, or a changed test by some")
    with mock.patch.dict(os.environ, {"CI": "", "GATE_ALL": ""}):
        bad += ["a plain run is scoped as CI is"] if everything() else []
        for name in ("CI", "GATE_ALL"):
            with mock.patch.dict(os.environ, {name: "1"}):
                bad += [] if everything() else [f"{name} narrows the gate"]
    return bad


def main(argv):
    try:
        everything() or argv == ["--selfcheck"] or touched()
    except (OSError, subprocess.SubprocessError) as err:  # a narrowing is proven or not taken
        os.environ["GATE_ALL"] = "1"
        print(f"local_scope: the branch could not be read ({err}), so everything runs", file=sys.stderr)
    if argv == ["--selfcheck"]:
        bad = selfcheck()
        print("\n".join(f"FAIL local_scope: {row}" for row in bad) or "ok local_scope selfcheck")
        return 1 if bad else 0
    if argv == ["crates"]:
        print(*(["--workspace"] if everything() else clippy(touched())))
        return 0
    if argv == ["dependents"]:
        print(*([] if everything() else dependents(touched())))
        return 0
    if argv[:1] == ["test"] and argv[1:] in ([], ["--list"]):
        return run_tests(argv[1:] == ["--list"])
    if argv[:1] == ["reached"]:
        print("\n".join(argv[1:] if everything() else reached(argv[1:], touched())))
        return 0
    sys.exit(__doc__)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
