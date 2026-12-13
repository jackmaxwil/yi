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
    found = {"desktop"}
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
    return found | {path for tree in sorted(found) if (root / tree).is_dir() for path in rust_named(root, tree)}


def decide(lane, paths, root=ROOT):
    """(run, why) for `lane` over a pull request's changed `paths`."""
    if lane == "guardrails":
        return True, "guardrails runs on every pull request"
    wiring = [path for path in paths if within(path, MACHINERY)]
    if wiring:
        return True, f"{wiring[0]} is the gate's own wiring"
    if lane == "desktop":
        inputs = desktop_inputs(root)
        hit = [path for path in paths if within(path, inputs)]
        return (True, f"{hit[0]} is something the desktop app builds from") if hit else (
            False, f"none of the {len(paths)} changed paths is under what the desktop app builds from ({', '.join(sorted(inputs))})")
    named = rust_named(root) | lane_scripts(root)
    hit = [path for path in paths if not within(path, NOT_RUST) or within(path, named)]
    return (True, f"{hit[0]} is something the root Rust workspace builds or tests from") if hit else (
        False, f"all {len(paths)} changed paths are under {', '.join(NOT_RUST)}, and none is a path its Rust or its lane recipes name")


def scope(lane, base):
    if lane not in LANES:
        return True, f"no lane named {lane!r}"
    if not base and lane != "desktop":
        return True, f"{lane} runs on everything but a pull request's own run"
    return decide(lane, changed(ROOT, base or "main"))


# How far back a lane looks for a pass on its fingerprint: one status read per commit.
NEAR = 40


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
    return fold(lane, body)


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
    mark = fingerprint(lane, root)
    for sha in git(root, "rev-list", f"--max-count={NEAR}", "HEAD", "origin/main").split():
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
    }
    for name, body in files.items():
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        (root / name).write_text(body)


CASES = (
    ("desktop", ["crates/u/src/lib.rs"], True, "a crate the app reaches through an outside crate's workspace key"),
    ("desktop", ["crates/t/src/lib.rs"], True, "a crate the app's workspace names by path"),
    ("desktop", ["Cargo.toml"], True, "the workspace manifest an outside crate inherits from"),
    ("desktop", [".cargo/config.toml"], True, "the cargo config above desktop/"),
    ("desktop", ["crates/v/src/lib.rs", "docs/read.md"], False, "a crate the app never reaches"),
    ("desktop", [".forgejo/workflows/pr.yml"], True, "the gate's own workflow"),
    ("desktop", ["scripts/ver.rs"], True, "a file the app's build script includes"),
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


def selfcheck():
    bad = []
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
        transport = lambda method, url, payload: send(method, url, payload, timeout=20)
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
