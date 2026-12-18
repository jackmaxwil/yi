#!/usr/bin/env python3
"""Whether a gate lane has anything to judge: `lane_scope.py <lane>` prints `run` or `skip`, and why on stderr.

On a pull request (PR_BASE names its base branch) a lane is judged by what the branch changed since it left that base.
Anywhere else lint, guardrails and test run, and desktop is judged against origin/main, as `just desktop` always was.
Guardrails runs everywhere. A skip is proven or not taken: anything this cannot read prints `run`, and a caller reads
any word but `skip` as run. The merge queue's candidate is a push, not a pull request, so path scope skips nothing there.

A lane that would run is skipped when a commit near HEAD (its ancestors: the PR's earlier heads, the queue candidate's
members, main; and main's recent commits) already passed it on the same fingerprint, the hash of what the lane reads.
`--record` writes that pass as the head's `pass/<lane>` status. Only a pass is written, so a failure is never reused.
Postmerge's `warm` job runs every lane on main without reuse, so a read the path sets miss turns main red within one run.

    lane_scope.py <lane>           run | skip
    lane_scope.py --record <lane>  the head passed <lane>: write its fingerprint
    lane_scope.py --selfcheck      every rule, then each one disabled in turn
"""
import hashlib, os, pathlib, re, shutil, subprocess, sys, tempfile, tomllib

ROOT = pathlib.Path(__file__).resolve().parents[1]
LANES = ("lint", "guardrails", "test", "desktop")
# The gate's own wiring: a change here changes how every lane runs, so every lane proves it.
MACHINERY = ("justfile", ".forgejo/workflows/pr.yml", ".forgejo/workflows/candidate.yml", "scripts/lane_scope.py",
             "scripts/lane_needs.sh", "scripts/py.sh")
# Top-level places the root workspace's build and tests do not read, bar what `rust_named` and `lane_scripts` find there.
NOT_RUST = ("docs", "scripts", ".forgejo", ".github", "desktop", "experiments")
# The recipes `just lane lint` and `just lane test` run; their `scripts/...` and cargo's config's are the lanes' own.
RUST_RECIPES = ("lint", "fmt-check", "clippy", "clippy-no-tui", "test", "lane")
LITERAL = re.compile(r'"([^"\\\n]*)"')
SCRIPT = re.compile(r"scripts/[\w./-]*\w")
IMPORT = re.compile(r"^(?:import\s+([\w., ]+)|from\s+([\w.]+)\s+import\b)", re.M)


def within(path, places):
    return any(path == place or path.startswith(place + "/") for place in places)


def git(root, *args):
    return subprocess.run(("git", "-C", str(root), *args), capture_output=True, text=True, timeout=60, check=True).stdout


def changed(root, base):
    """Paths changed since HEAD left `origin/<base>`, the working tree included; a rename is both its names."""
    fork = git(root, "merge-base", "HEAD", f"origin/{base}").strip()
    return [path for path in git(root, "diff", "--name-only", "--no-renames", fork).splitlines() if path]


def recipes(text, names):
    """The bodies of the justfile recipes `names`, and its top-level `:=` lines."""
    out, keep = [], False
    for line in text.splitlines():
        if line and not line[0].isspace():
            head = re.match(r"([\w-]+)(?:\s[^:=]*)?:(?!=)", line)
            keep = bool(head) and head.group(1) in names
            out += [line] if ":=" in line else []
        elif keep:
            out.append(line)
    return "\n".join(out)


def cargo_configs(root, start):
    """Cargo's config files from `start` up to `root`: cargo reads every ancestor's, so the desktop build reads the root's."""
    return [config for d in [start, *start.parents] if d.is_relative_to(root)
            for config in sorted((d / ".cargo").glob("config*"))]


def lane_scripts(root=ROOT):
    """scripts/ files the Rust lanes run: named by their recipes or cargo's config, then a shell
    script's own `scripts/...` and a Python one's top-level imports, until nothing new is named.
    ponytail: a lazy import inside a function or a path built from bare segments is missed; postmerge's warm lane still runs it."""
    text = recipes((root / "justfile").read_text(), RUST_RECIPES)
    text += "".join(config.read_text() for config in cargo_configs(root, root))
    text += "".join(config.read_text() for config in sorted((root / ".config").glob("*.toml")))
    todo, found = set(SCRIPT.findall(text)), set()
    while todo:
        path = todo.pop()
        file = root / path
        if path in found or not file.is_file():
            continue
        found.add(path)
        body = file.read_text(errors="replace")
        todo |= set(SCRIPT.findall(body)) if file.suffix != ".py" else set()
        for listed, source in IMPORT.findall(body) if file.suffix == ".py" else ():
            for module in (listed or source).split(","):
                name = module.split()[0].split(".")[0] + ".py"
                todo |= {str(near.relative_to(root)) for near in (file.parent / name, root / "scripts" / name,
                                                                  root / "scripts/guardrails" / name) if near.is_file()}
    return found


def rust_named(root=ROOT, tree="crates"):
    """Paths outside `tree` that a string in its Rust names, its `../` and `{}` lead cut:
    `include_str!("../../../allowed_signers")`, `concat!(env!("CARGO_MANIFEST_DIR"), "/../../README.md")`. A bare string
    must name a file: `project.join("scripts/guardrails")` is a test's scratch project, not a read of the repository's.
    ponytail: a path joined from bare segments (`root.join("docs")`) is missed; postmerge's warm lane still runs it."""
    found = set()
    for source in sorted((root / tree).rglob("*.rs")):
        if "target" in source.relative_to(root / tree).parts:
            continue
        for literal in LITERAL.findall(source.read_text(errors="replace")):
            for token in literal.split():
                path = re.sub(r"^(?:\{[^}]*\}|/|\.\./)+", "", token).split("{")[0].rstrip("/")
                reach = (root / path).exists() if "../" in token else (root / path).is_file()
                if "/" in path and not within(path, [tree]) and reach:
                    found.add(path)
    return found


def dep_paths(data):
    """(name, spec) of every dependency a manifest declares: its own tables, per-target ones and `[workspace.dependencies]`."""
    tables = [data, *(data.get("target") or {}).values()]
    for table in tables:
        for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
            yield from (table.get(kind) or {}).items()
    yield from ((data.get("workspace") or {}).get("dependencies") or {}).items()


def workspace_of(manifest, root):
    """The nearest manifest above `manifest`'s crate that declares `[workspace]`, as cargo resolves `workspace = true`."""
    for d in manifest.parent.parents:
        if not d.is_relative_to(root):
            return None
        if (d / "Cargo.toml").is_file() and "workspace" in tomllib.loads((d / "Cargo.toml").read_text()):
            return d / "Cargo.toml"
    return None


def desktop_inputs(root=ROOT):
    """Repository paths the desktop workspace builds from: desktop/, every path dependency its manifests reach outside it,
    followed into each one's own manifest, the workspace manifest that resolves an outside crate's `workspace = true`
    keys, the cargo config cargo reads above desktop/, and what their Rust names outside them (build.rs's `include!`)."""
    root = root.resolve()
    desk = root / "desktop"
    found = {DESKTOP}
    found |= {str(config.parent.relative_to(root)) for config in cargo_configs(root, desk.parent)}
    todo = [m for m in sorted(desk.glob("**/Cargo.toml")) if "target" not in m.relative_to(desk).parts]
    seen = set()
    while todo:
        manifest = todo.pop()
        if manifest in seen or not manifest.is_file():
            continue
        seen.add(manifest)
        data = tomllib.loads(manifest.read_text())
        specs = [(manifest.parent, spec) for _, spec in dep_paths(data)]
        inherits = [name for name, spec in dep_paths(data) if isinstance(spec, dict) and spec.get("workspace")]
        workspace = workspace_of(manifest, root) if not manifest.is_relative_to(desk) else None
        if workspace:
            found.add(str(workspace.relative_to(root)))
            shared = (tomllib.loads(workspace.read_text()).get("workspace") or {}).get("dependencies") or {}
            specs += [(workspace.parent, shared[name]) for name in inherits if name in shared]
        for base, spec in specs:
            if not isinstance(spec, dict) or "path" not in spec:
                continue
            crate = (base / spec["path"]).resolve()
            if crate.is_relative_to(root) and not crate.is_relative_to(desk):
                found.add(str(crate.relative_to(root)))
                todo.append(crate / "Cargo.toml")
    return found | {path for tree in sorted(found) if (root / tree).is_dir() for part in built(root, tree)
                    for path in rust_named(root, part)}


DESKTOP = "desktop"
# What cargo never compiles of a path dependency: the app builds an outside crate's library, never its tests.
NOT_BUILT = ("tests", "benches", "examples")


def built(root, tree):
    """`tree`, or for a crate outside desktop/ the directories cargo compiles of it for the app.
    ponytail: an outside crate's top-level build.rs is not scanned; none has one today."""
    if within(tree, [DESKTOP]) or not (root / tree / "Cargo.toml").is_file():
        return [tree]
    return [f"{tree}/{c.name}" for c in sorted((root / tree).iterdir()) if c.is_dir() and c.name not in NOT_BUILT]


def unbuilt(root, inputs):
    """The test, bench and example directories of the crates outside desktop/ that `inputs` holds."""
    return [f"{tree}/{d}" for tree in inputs if not within(tree, [DESKTOP]) and (root / tree / "Cargo.toml").is_file() for d in NOT_BUILT]


def decide(lane, paths, root=ROOT):
    """(run, why) for `lane` over a pull request's changed `paths`."""
    if lane == "guardrails":
        return True, "guardrails runs on every pull request"
    wiring = [path for path in paths if within(path, MACHINERY)]
    if wiring:
        return True, f"{wiring[0]} is the gate's own wiring"
    if lane == "desktop":
        inputs = desktop_inputs(root)
        tests = unbuilt(root, inputs)
        hit = [path for path in paths if within(path, inputs) and not within(path, tests)]
        return (True, f"{hit[0]} is something the desktop app builds from") if hit else (
            False, f"none of the {len(paths)} changed paths is under what the desktop app builds from ({', '.join(sorted(inputs))})")
    named = rust_named(root) | lane_scripts(root)
    hit = [path for path in paths if not within(path, NOT_RUST) or within(path, named)]
    return (True, f"{hit[0]} is something the root Rust workspace builds or tests from") if hit else (
        False, f"all {len(paths)} changed paths are under {', '.join(NOT_RUST)}, and none is a path its Rust or its lane recipes name")


# A draft runs only the quick lanes: the forge merges no draft, and taking `WIP: ` off is an edit that reruns every lane.
HELD = ("test", "desktop")


def held(lane):
    """Why `lane` waits for the pull request to leave draft (pr.yml's PR_DRAFT), or None."""
    if lane in HELD and os.environ.get("PR_DRAFT") == "true":
        return "a draft runs lint and guardrails only; this lane runs once the title loses `WIP: `"
    return None


def held_selfcheck(refute=True):
    """The draft cases, then the held list emptied, which must fail them; its own refute, so REFUTES stays untouched."""
    from unittest import mock
    bad = []
    for draft, lane, want in (("true", "test", True), ("true", "desktop", True), ("true", "lint", False),
                              ("true", "guardrails", False), ("false", "test", False), ("", "test", False)):
        with mock.patch.dict(os.environ, {"PR_DRAFT": draft}):
            if bool(held(lane)) != want:
                bad.append(f"{lane} with PR_DRAFT={draft!r} read {'held' if not want else 'not held'}")
    with mock.patch.object(sys.modules[__name__], "HELD", ()):
        bad += [] if not refute or held_selfcheck(False) else ["the draft cases pass with nothing held, so they refute nothing"]
    return bad


def scope(lane, base):
    if why := held(lane):
        return False, why
    if lane not in LANES:
        return True, f"no lane named {lane!r}"
    if not base and lane != "desktop":
        return True, f"{lane} runs on everything but a pull request's own run"
    return decide(lane, changed(ROOT, base or "main"))


# How far back a lane looks for a pass on its fingerprint: one status read per commit.
NEAR = 40
# Invariant: the lookup fails open within this budget. Forty reads at a 20 s timeout could hold a slow forge's scope
# step for 13 minutes of a 20-minute job; past the budget the lane runs, which costs a run and never a verdict.
REUSE_SECS, CALL_SECS = 30, 5


def lane_paths(lane, root=ROOT):
    """What `lane`'s verdict reads, plus the gate's wiring and toolchain pin; None is the whole tree, which guardrails scans."""
    if lane == "guardrails":
        return None
    if lane == "desktop":
        reads = desktop_inputs(root)
    else:
        top = git(root, "ls-tree", "--name-only", "HEAD").splitlines()
        reads = {path for path in top if not within(path, NOT_RUST)} | rust_named(root) | lane_scripts(root)
    return sorted(reads | set(MACHINERY) | {"rust-toolchain.toml"})


def ranged(root):
    """Invariant: guardrails judges the commits since main as well as the tree (their style, growth since the fork),
    so its fingerprint carries the fork point and each commit's tree and message."""
    fork = git(root, "merge-base", "HEAD", "origin/main").strip()
    return fork + git(root, "log", "--format=%T %B%x00", f"{fork}..HEAD")


def fold(lane, body):
    return hashlib.sha256(f"{lane}\n{body}".encode()).hexdigest()


def fingerprint(lane, root=ROOT):
    """The hash of what `lane` reads at HEAD: equal fingerprints, equal verdicts."""
    paths = lane_paths(lane, root)
    body = git(root, "rev-parse", "HEAD^{tree}") + ranged(root) if paths is None else git(root, "ls-tree", "HEAD", "--", *paths)
    return fold(lane, with_crates(lane, body, root))


def passed(row, lane, mark):
    return row.get("context") == f"pass/{lane}" and (row.get("status") or row.get("state")) == "success" and (
        row.get("description") or "").split(" ")[0] == mark


def forge():
    """The repository's API root, or None without a token: an external head's run gets none, so it neither reads nor writes."""
    if not os.environ.get("FORGEJO_TOKEN"):
        return None
    return f"{os.environ['FORGEJO_API_URL']}/repos/{os.environ['FORGEJO_REPOSITORY']}"


def reuse(lane, transport, api, root=ROOT):
    """(sha, fingerprint) of the nearest commit that passed `lane` on HEAD's fingerprint, or (None, fingerprint)."""
    mark, end = fingerprint(lane, root), time.monotonic() + REUSE_SECS
    for sha in git(root, "rev-list", f"--max-count={NEAR}", "HEAD", "origin/main").split():
        if time.monotonic() > end:
            break
        rows = (transport("GET", f"{api}/commits/{sha}/status?limit=50", None) or {}).get("statuses") or []
        if any(passed(row, lane, mark) for row in rows):
            return sha, mark
    return None, mark


def record(lane, transport, api, mark, words=""):
    head = git(ROOT, "rev-parse", "HEAD").strip()
    transport("POST", f"{api}/statuses/{head}", {"state": "success", "context": f"pass/{lane}", "description": f"{mark}{words}"})


def seed(root):
    files = {
        "justfile": "py := `scripts/py.sh`\ntest:\n    scripts/a.sh\nother:\n    scripts/b.py\n",
        "scripts/a.sh": "scripts/c.py\n", "scripts/c.py": "import os, d  # noqa\n", "scripts/d.py": "", "scripts/b.py": "",
        "scripts/py.sh": "", "scripts/wrap.sh": "", ".cargo/config.toml": '[build]\nrustc-wrapper = "scripts/wrap.sh"\n',
        "crates/x/src/lib.rs": 'const A: &str = include_str!("../../../docs/read.md");\nconst B: &str = "docs/sub";\n',
        "docs/read.md": "", "docs/other.md": "",
        "Cargo.toml": '[workspace]\nmembers = ["crates/x"]\n[workspace.dependencies]\nu = { path = "crates/u" }\n',
        "crates/t/Cargo.toml": '[package]\nname = "t"\nversion.workspace = true\n[dependencies]\nu = { workspace = true }\n',
        "crates/u/Cargo.toml": '[package]\nname = "u"\n', "crates/v/Cargo.toml": '[package]\nname = "v"\n',
        "desktop/Cargo.toml": '[workspace]\nmembers = ["crates/app"]\n[workspace.dependencies]\nt = { path = "../crates/t" }\n',
        "desktop/crates/app/Cargo.toml": '[package]\nname = "app"\n[dependencies]\nt = { workspace = true }\n',
        "desktop/crates/app/build.rs": 'include!("../../../scripts/ver.rs");\n', "scripts/ver.rs": "",
        "crates/t/tests/x.rs": 'const F: &str = "docs/t_fixture.md";\n', "docs/t_fixture.md": "",
    }
    for name, body in files.items():
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        (root / name).write_text(body)


import functools, json, time  # noqa: E402  kept beside the crate narrowing and the reuse budget
# The test lane's whole workspace runs when the gate's wiring or any workflow changes, whatever crate the PR touched.
WHOLE = (*MACHINERY, ".forgejo/workflows")


@functools.cache
def members(workspace):
    """{name: (dir, path-dependency dirs)} of the workspace's members, from cargo's own metadata."""
    meta = json.loads(subprocess.run(("cargo", "metadata", "--format-version", "1", "--no-deps", "--manifest-path",
                                      str(workspace / "Cargo.toml")), capture_output=True, text=True, timeout=120, check=True).stdout)
    return {p["name"]: (pathlib.Path(p["manifest_path"]).parent.resolve(),
                        frozenset(pathlib.Path(d["path"]).resolve() for d in p["dependencies"] if d.get("path")))
            for p in meta["packages"]}


@functools.cache
def named_in(root, tree):
    """`rust_named` for one crate, kept: the per-crate scan is the slow part and the tree does not change under a run."""
    return frozenset(rust_named(root, tree))


def shared(lane, path, root, reach):
    """Whether `path`, in no member crate and named by none, reaches every crate: for the root workspace anything outside
    the places its Rust does not read (Cargo.lock, a toolchain file, .cargo, python/, vendor/) or a script the lane runs;
    for the desktop one anything its build reads from outside its members."""
    return within(path, reach) if lane == "desktop" else not within(path, NOT_RUST) or within(path, reach)


def owners(path, crates, root):
    return {name for name, (d, _) in crates.items() if within(path, [str(d.relative_to(root))])}


def dependents(picked, crates):
    """`picked` and every member that depends on one of them, walked over path dependencies."""
    by_dir = {d: name for name, (d, _) in crates.items()}
    users = {}
    for name, (_, deps) in crates.items():
        for dep in deps & by_dir.keys():
            users.setdefault(by_dir[dep], set()).add(name)
    found, todo = set(picked), list(picked)
    while todo:
        for user in users.get(todo.pop(), set()) - found:
            found.add(user)
            todo.append(user)
    return found


def test_crates(lane, paths, root=ROOT):
    """(members to test, why) for the `test` or `desktop` lane over a pull request's `paths`; None is the whole workspace.
    A changed crate is tested with every member that depends on it; a non-crate path its Rust names, with the crates naming it."""
    root = root.resolve()
    crates = members(root / "desktop" if lane == "desktop" else root)
    reach = desktop_inputs(root) if lane == "desktop" else lane_scripts(root)
    picked = set()
    for path in paths:
        if within(path, WHOLE):
            return None, f"{path} is the gate's wiring or a workflow"
        own = owners(path, crates, root)
        # python/ is named by yi-runtime's Rust, yet yi-kernel's build script reads it by a joined path no scan sees.
        if not own and shared(lane, path, root, reach):
            return None, f"{path} is in no member crate, and every one builds or tests from it"
        named = {name for name, (d, _) in crates.items() if within(path, named_in(root, str(d.relative_to(root))))}
        picked |= own | (named if lane != "desktop" else set())
    picked = dependents(picked, crates)
    return picked, f"{len(picked)} of {len(crates)} members changed or depend on one that did"


def crate_args(lane, base):
    """cargo's package arguments for `lane`: `--workspace` unless a pull request's changes prove a smaller set."""
    if not base:
        return "--workspace", "no pull request base, so the whole workspace"
    picked, why = test_crates(lane, changed(ROOT, base))
    whole = picked is None or not picked or picked >= set(members(ROOT / "desktop" if lane == "desktop" else ROOT))
    return ("--workspace" if whole else " ".join(f"-p {name}" for name in sorted(picked))), why


@functools.cache
def lane_crates(lane):
    """(cargo's package arguments, why) for this run of `lane`; a narrowing is proven or not taken."""
    try:
        return crate_args(lane, os.environ.get("PR_BASE", ""))
    except Exception as err:
        return "--workspace", f"the crates were unreadable ({type(err).__name__}: {err})"


def with_crates(lane, body, root=ROOT):
    """Invariant: a narrowed test or desktop pass covers only the crates its run tested, so it never stands for a
    `--workspace` run, which the candidate and main always are. The set is this checkout's; a scratch tree runs whole."""
    args = lane_crates(lane)[0] if lane in ("test", "desktop") and root == ROOT else "--workspace"
    return body if args == "--workspace" else f"{body}\ncrates {args}"


def crate_pass_selfcheck(refute=True):
    """A pass over some crates and a run over all of them differ in fingerprint, then the same with the set left out."""
    from unittest import mock
    here, marks = sys.modules[__name__], {}
    with mock.patch.object(here, "lane_paths", lambda lane, root=ROOT: ["justfile"]):
        for args in ("-p yi-cli", "--workspace"):
            with mock.patch.object(here, "lane_crates", lambda lane, args=args: (args, "")):
                marks[args] = fingerprint("test")
    bad = [] if marks["-p yi-cli"] != marks["--workspace"] else ["a pass over -p yi-cli matches a --workspace run's fingerprint"]
    if refute:
        with mock.patch.object(here, "with_crates", lambda lane, body, root=ROOT: body):
            bad += [] if crate_pass_selfcheck(False) else ["the crate-set case passes with the set left out, so it refutes nothing"]
    return bad


def crates_selfcheck():
    """The narrowing over the real workspaces: yi-cli is a leaf, yi-types tests with every member built on it, desktop/crates/mac feeds only the app."""
    crates = members(ROOT.resolve())
    bad, every = [], dependents({"yi-types"}, crates)
    cases = (
        ("test", ["crates/cli/src/leaf.rs"], {"yi-cli"}, "a leaf crate tests only itself"),
        ("test", ["crates/types/src/lib.rs"], every, "yi-types tests itself and every crate that depends on it"),
        ("test", ["Cargo.lock"], None, "the lock file tests everything"),
        ("test", ["crates/cli/src/leaf.rs", ".forgejo/workflows/postmerge.yml"], None, "a workflow tests everything"),
        ("test", ["crates/cli/src/leaf.rs", "docs/other.md"], {"yi-cli"}, "a doc no Rust names adds nothing"),
        ("test", ["scripts/suite_home.sh"], None, "a script the test recipe runs tests everything"),
        ("test", ["python/yi_runtime/src/yi/plan.py"], None, "a place outside the crates that one names tests everything"),
        ("desktop", ["desktop/crates/mac/src/lib.rs"], {"yd-mac", "yi-desktop"}, "a desktop crate tests it and the app"),
        ("desktop", ["crates/types/src/lib.rs"], None, "an outside crate the app builds from tests the whole app"),
    )
    for lane, paths, want, how in cases:
        got, why = test_crates(lane, paths)
        if got != want:
            bad.append(f"{lane} over {paths} ({how}) picked {sorted(got) if got is not None else 'the whole workspace'}: {why}")
    got, why = test_crates("test", ["docs/examples/oauth-profile.json"])
    if got is None or "yi-oauth" not in got or "yi-types" in got:
        bad.append(f"a doc only yi-oauth's Rust reads picked {sorted(got) if got is not None else 'everything'}, not yi-oauth and its dependents: {why}")
    return bad


def budget_selfcheck(refute=True):
    """A forge that answers each read in 20 s is read twice, not forty times, and then the lane runs."""
    from unittest import mock
    here, clock, reads = sys.modules[__name__], [0.0], []
    def slow(method, url, payload):
        reads.append(url)
        clock[0] += 20
        return {"statuses": []}
    with mock.patch.object(here, "fingerprint", lambda lane, root=ROOT: "m"), mock.patch.object(time, "monotonic", lambda: clock[0]):
        sha, _ = reuse("test", slow, "api")
    bad = [] if sha is None and len(reads) <= 2 else [f"a slow forge was read {len(reads)} times before the lane ran"]
    if refute:
        with mock.patch.object(here, "REUSE_SECS", 10 ** 9):
            bad += [] if budget_selfcheck(False) else ["the slow-forge case passes with no budget, so it refutes nothing"]
    return bad


def crates_refuted():
    """The crate cases, then each rule disabled in turn, which must fail them."""
    from unittest import mock
    errs = crates_selfcheck() + crate_pass_selfcheck() + budget_selfcheck()
    for rule, (name, stand_in) in CRATE_REFUTES.items():
        with mock.patch.object(sys.modules[__name__], name, stand_in):
            errs += [] if crates_selfcheck() else [f"the crate selfcheck passes with {rule} disabled, so it refutes nothing"]
    return errs


CRATE_REFUTES = {"whole": ("WHOLE", ()), "owners": ("owners", lambda path, crates, root: set()),
                 "dependents": ("dependents", lambda picked, crates: set(picked)), "shared": ("shared", lambda *args: False),
                 "named_in": ("named_in", lambda root, tree: frozenset()), "not_rust": ("NOT_RUST", ())}


CASES = (
    ("desktop", ["crates/u/src/lib.rs"], True, "a crate the app reaches through an outside crate's workspace key"),
    ("desktop", ["crates/t/src/lib.rs"], True, "a crate the app's workspace names by path"),
    ("desktop", ["Cargo.toml"], True, "the workspace manifest an outside crate inherits from"),
    ("desktop", [".cargo/config.toml"], True, "the cargo config above desktop/"),
    ("desktop", ["crates/v/src/lib.rs", "docs/read.md"], False, "a crate the app never reaches"),
    ("desktop", [".forgejo/workflows/pr.yml"], True, "the gate's own workflow"),
    ("desktop", ["scripts/ver.rs"], True, "a file the app's build script includes"),
    ("desktop", ["desktop/crates/app/src/main.rs"], True, "a change under desktop/"),
    ("desktop", ["crates/t/tests/x.rs"], False, "an outside crate's own tests, which the app never builds"),
    ("desktop", ["docs/t_fixture.md"], False, "a file only an outside crate's tests name"),
    ("test", ["docs/read.md"], True, "a file the Rust includes"),
    ("test", ["scripts/d.py"], True, "a module a lane recipe's script imports"),
    ("lint", ["scripts/wrap.sh"], True, "cargo's rustc wrapper"),
    ("test", ["docs/other.md", "scripts/b.py", "desktop/x.rs"], False, "docs and a script no lane runs"),
    ("test", ["docs/sub/x.md"], False, "a string that names nothing on disk"),
    ("lint", ["crates/v/src/lib.rs"], True, "a crate"),
    ("test", ["python/x.py"], True, "a place outside the list of places Rust does not read"),
    ("lint", [".forgejo/workflows/pr.yml"], True, "the gate's own workflow"),
    ("guardrails", [], True, "guardrails, always"),
)


def unfollowed(path, *args, **kwargs):
    """`Path.read_text` with an outside crate's own manifest read empty: the transitive rule disabled."""
    return "" if path.name == "Cargo.toml" and "crates" in path.parts and "desktop" not in path.parts else READ(path, *args, **kwargs)


READ = pathlib.Path.read_text
# Each rule's refute: what it lives in, the name there, and a stand-in that disables it.
REFUTES = {"transitive": (pathlib.Path, "read_text", unfollowed), "workspace": ("workspace_of", lambda manifest, root: None),
           "config": ("cargo_configs", lambda root, start: []), "named": ("rust_named", lambda root=ROOT, tree="crates": set()),
           "scripts": ("lane_scripts", lambda root=ROOT: set()), "machinery": ("MACHINERY", ()),
           "fold": ("fold", lambda lane, body: hashlib.sha256(body.encode()).hexdigest()),
           "paths": ("lane_paths", lambda lane, root=ROOT: None), "range": ("ranged", lambda root: ""),
           "passes only": ("passed", lambda row, lane, mark: (row.get("description") or "").split(" ")[0] == mark)}


# A commit over the seeded tree and the lanes whose fingerprint it moves: every edit moves guardrails, which scans the tree.
MOVES = (("docs/other.md", {"guardrails"}, "a path no other lane reads"),
         ("crates/v/src/lib.rs", {"guardrails", "lint", "test"}, "a crate the root workspace builds"),
         ("desktop/crates/app/src/main.rs", {"guardrails", "desktop"}, "the app's own source"),
         (".forgejo/workflows/pr.yml", set(LANES), "the gate's own workflow"),
         (None, {"guardrails"}, "a commit message, the tree unchanged"))


def fingerprint_selfcheck(root):
    """Over a seeded repository: which lanes each commit's edit moves, the lanes apart, and only a pass reused."""
    bad, run = [], lambda *a: git(root, "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false",
                                  "-c", "core.hooksPath=/dev/null", *a)
    run("init", "-q", "-b", "main"); run("add", "-A"); run("commit", "-qm", "seed")
    run("update-ref", "refs/remotes/origin/main", "HEAD")
    before = {lane: fingerprint(lane, root) for lane in LANES}
    if len(set(before.values())) != len(LANES):
        bad.append("two lanes over one tree share a fingerprint, so one lane's pass would stand for another's")
    for path, want, how in MOVES:
        if path:
            (root / path).parent.mkdir(parents=True, exist_ok=True)
            (root / path).write_text(f"{how}\n")
            run("add", "-A")
        run("commit", "-q", "--allow-empty", "-m", how)
        after = {lane: fingerprint(lane, root) for lane in LANES}
        if (moved := {lane for lane in LANES if after[lane] != before[lane]}) != want:
            bad.append(f"{how} moved the fingerprints of {sorted(moved)}, not {sorted(want)}")
        before = after
    parent, mark = run("rev-parse", "HEAD~1").strip(), before["test"]
    for state, words, want in (("failure", mark, None), ("success", f"{mark} reused from x", parent), ("success", "0" * 64, None)):
        rows = {"statuses": [{"context": "pass/test", "status": state, "description": words}]}
        sha, _ = reuse("test", lambda method, url, payload: rows if f"/{parent}/" in url else {}, "api", root)
        if sha != want:
            bad.append(f"a {state} on {words[:12]} was {'reused' if sha else 'not reused'}")
    return bad


REFUTES.update({"own tree": ("DESKTOP", "desktop-none"), "built": ("NOT_BUILT", ()),
                "follow": ("desktop_inputs", lambda root=ROOT: {"desktop", "crates", "Cargo.toml", ".cargo", "docs", "scripts"})})


def selfcheck():
    bad = held_selfcheck()
    root = pathlib.Path(tempfile.mkdtemp(prefix="yi-lane-scope-"))
    try:
        seed(root)
        for lane, paths, want, how in CASES:
            got, why = decide(lane, paths, root)
            if got != want:
                bad.append(f"{lane} over {paths} ({how}) read {'run' if got else 'skip'}: {why}")
        bad += fingerprint_selfcheck(root)
    finally:
        shutil.rmtree(root, ignore_errors=True)
    return bad


def real_selfcheck():
    """The scans over this repository's own tree: slow, so run once, outside the refutes the seeded tree already fails."""
    bad = []
    # The real manifests and build script: the app's outside crates, the manifest they inherit from, the version file.
    real = {"desktop", "crates/types", "crates/browser", "Cargo.toml", ".cargo", "docs/ARCHITECTURE.md", "scripts/architecture_version.rs"}
    if missing := real - desktop_inputs(ROOT):
        bad.append(f"the desktop workspace's own manifests derive no {sorted(missing)}")
    if missing := {"docs/ARCHITECTURE.md", "scripts/guardrails/baselines/tool_surface.json"} - rust_named(ROOT):
        bad.append(f"the root workspace's Rust reads {sorted(missing)}, which the scan did not find")
    if missing := {"scripts/suite_home.sh", "scripts/wt_home.sh", "scripts/rustc_cached.sh"} - lane_scripts(ROOT):
        bad.append(f"the test lane runs {sorted(missing)}, which the recipe scan did not find")
    return bad


if __name__ == "__main__":
    if sys.argv[1:2] == ["--crates"] and len(sys.argv) == 3:
        args, why = lane_crates(sys.argv[2])
        print(args)
        sys.exit(print(f"lane_scope: {sys.argv[2]} tests {args}: {why}", file=sys.stderr))
    if sys.argv[1:] == ["--selfcheck"] and (refuted := crates_refuted()):
        sys.exit(print("\n".join(f"FAIL lane_scope: {err}" for err in refuted)) or 1)
    if sys.argv[1:] == ["--selfcheck"]:
        from unittest import mock
        errs = selfcheck() + real_selfcheck()
        for rule, (*where, name, stand_in) in REFUTES.items():
            with mock.patch.object(where[0] if where else sys.modules[__name__], name, stand_in):
                errs += [] if selfcheck() else [f"selfcheck passes with the {rule} rule disabled, so it refutes nothing"]
        print("\n".join(f"FAIL lane_scope: {err}" for err in errs) or "ok lane_scope selfcheck")
        sys.exit(1 if errs else 0)
    if len(sys.argv) not in (2, 3) or (len(sys.argv) == 3 and sys.argv[1] != "--record"):
        sys.exit(__doc__)
    lane, api = sys.argv[-1], forge()
    if api:
        # Lazy: pr_autofix's recipe selfcheck runs this file alone in a scratch tree, with no token and no neighbours.
        from forgejo_pr_comment import send
        transport = lambda method, url, payload: send(method, url, payload, timeout=CALL_SECS)
    if sys.argv[1] == "--record":
        # A pass not written costs a later run, never a verdict, so this says why and exits 0.
        try:
            record(lane, transport, api, fingerprint(lane)) if api else None
            print(f"lane_scope: {lane}: pass {'recorded' if api else 'not recorded, no token'}", file=sys.stderr)
        except Exception as err:
            print(f"lane_scope: {lane}: pass not recorded ({type(err).__name__}: {err})", file=sys.stderr)
        sys.exit(0)
    tail = ""
    try:
        run, why = scope(lane, os.environ.get("PR_BASE", ""))
        tail = "; postmerge's warm lane runs it on main" if not run and lane in ("lint", "test") else ""
        sha, mark = reuse(lane, transport, api) if run and api and lane in LANES else (None, "")
        if sha:
            run, why = False, f"its inputs (fingerprint {mark[:12]}) already passed on {sha[:12]}, so that pass is reused"
            record(lane, transport, api, mark, f" reused from {sha[:12]}")
    except Exception as err:  # a skip is proven or not taken
        run, why = True, f"the scope was unreadable ({type(err).__name__}: {err})"
    print("run" if run else "skip")
    print(f"lane_scope: {lane}: {'run' if run else 'skip'}, {why}{tail}", file=sys.stderr)
