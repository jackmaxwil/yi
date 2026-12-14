#!/usr/bin/env python3
"""Whether a gate lane has anything to judge: `lane_scope.py <lane>` prints `run` or `skip`, and why on stderr.

On a pull request (PR_BASE names its base branch) a lane is judged by what the branch changed since it left that base.
Anywhere else lint, guardrails and test run, and desktop is judged against origin/main, as `just desktop` always was.
Guardrails runs everywhere. A skip is proven or not taken: anything this cannot read prints `run`, and a caller reads
any word but `skip` as run. The merge queue's candidate is a push, not a pull request, so it runs lint, guardrails and
test on the merged result whatever a PR's own run skipped.

    lane_scope.py <lane>        run | skip
    lane_scope.py --selfcheck   every rule, then each one disabled in turn
"""
import os, pathlib, re, shutil, subprocess, sys, tempfile, tomllib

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
    ponytail: a lazy import inside a function or a path built from bare segments is missed; the candidate still runs it."""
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
    ponytail: a path joined from bare segments (`root.join("docs")`) is missed; the candidate still runs it."""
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
           "scripts": ("lane_scripts", lambda root=ROOT: set()), "machinery": ("MACHINERY", ())}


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
    finally:
        shutil.rmtree(root, ignore_errors=True)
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
        errs = selfcheck()
        for rule, (*where, name, stand_in) in REFUTES.items():
            with mock.patch.object(where[0] if where else sys.modules[__name__], name, stand_in):
                errs += [] if selfcheck() else [f"selfcheck passes with the {rule} rule disabled, so it refutes nothing"]
        print("\n".join(f"FAIL lane_scope: {err}" for err in errs) or "ok lane_scope selfcheck")
        sys.exit(1 if errs else 0)
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    lane = sys.argv[1]
    try:
        run, why = scope(lane, os.environ.get("PR_BASE", ""))
    except Exception as err:  # a skip is proven or not taken
        run, why = True, f"the scope was unreadable ({type(err).__name__}: {err})"
    print("run" if run else "skip")
    tail = "; the merge queue's candidate runs it on the merged result" if not run and lane in ("lint", "test") else ""
    print(f"lane_scope: {lane}: {'run' if run else 'skip'}, {why}{tail}", file=sys.stderr)
