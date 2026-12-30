import contextlib, json, os, pathlib, re, shutil, subprocess, sys, tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path += [str(ROOT / "scripts"), str(ROOT / "python/yi_sdk/src/yi_sdk/kit")]
import gitrun  # noqa: E402
# Net src lines a version may add unpriced (040). Here rather than in check_growth
# because check_pr_metadata prices the same band on a PR's own diff, and two
# copies of a budget is two budgets.
FREE_BAND = 150
# What a gate that runs one of the runtime's tests builds. On the forge --workspace, so features unify as in the test lane and both
# share one build; off CI only the crates a branch reaches are built, so the workspace's would be a second one.
PACKAGES = ["--workspace"] if os.environ.get("CI") or os.environ.get("GATE_ALL") else ["-p", "yi-runtime"]
def is_public_mirror(root=ROOT):
    return not (root / "scripts/mirror").is_dir()
# Incident: a skip keyed on a missing directory alone passes a source checkout that lost it, so no
# CI job (the forge's included) may skip; only a contributor's local run does.
def may_skip(root=ROOT):
    return is_public_mirror(root) and not os.environ.get("CI")
BLOB_CAP, BLOB_ALLOW = 512_000, "scripts/guardrails/baselines/blob_allowlist.txt"
BASE = ROOT / "scripts/guardrails/baselines"
# Cargo builds under CARGO_TARGET_DIR when it is set; a fixed target/ path measured a stale binary.
DIST_BIN = ROOT / os.environ.get("CARGO_TARGET_DIR", "target") / "dist/yi"

def dist_remaps():
    """The builder's homes, then the source roots inside them: rustc takes the last prefix that matches."""
    home = pathlib.Path.home()
    cargo = pathlib.Path(os.environ.get("CARGO_HOME") or home / ".cargo")
    rustup = pathlib.Path(os.environ.get("RUSTUP_HOME") or home / ".rustup")
    pairs = [(home, "/h"), (cargo, "/h/.cargo"), (rustup, "/h/.rustup")]
    for root, mapped in ((cargo / "registry/src", "/c"), (cargo / "git/checkouts", "/g"), (rustup / "toolchains", "/r")):
        pairs += [(path, mapped) for path in sorted(root.glob("*/"))]
    return [f"--remap-path-prefix={path}={mapped}" for path, mapped in pairs]

if __name__ == "__main__":
    print(" ".join(dist_remaps()))

SRC = re.compile(r"^crates/[^/]+/src/.+\.rs$")
TESTS = re.compile(r"^crates/[^/]+/tests/.+\.rs$")

def table_rows(text, heading):
    """Data rows of the table under a heading, at whatever level it is written —
    the changelog is its own file's title, the ledger a section of another. Rows
    start after the `|---|` separator so the header row is not mistaken for a
    feature named "feature"; a section with no table yields nothing."""
    out, inside, started = [], False, False
    for line in text.splitlines():
        if line.startswith("#"):
            inside, started = line.strip().lstrip("#").strip() == heading, False
            continue
        line = line.strip()
        if not inside or not line.startswith("|"):
            continue
        if not set(line) - set("|-: "):
            started = True
        elif started:
            out.append(line)
    return out

def row_key(row):
    """A table row is identified by its first cell: the feature, or the version."""
    return row.split("|")[1].strip()

def src_files():
    return sorted((ROOT / "crates").glob("*/src/**/*.rs"))

def prod_lines(path):
    return code_lines(path.read_text())

def code_lines(text, off=""):
    """The file's lines with every #[cfg(test)] item blanked, so a line number still names the file's line."""
    return [("" if test else line) for line, test in zip(text.splitlines(), test_mask(text, off))]

RAW = re.compile(r'b?r(#*)"')
CHAR = re.compile(r"b?'(?:\\.|[^\\'])'")
STRING = re.compile(r'(?:\\.|[^"\\])*"', re.S)

def normal_code(text, off=""):
    chars, at = list(text), 0
    while at < len(text):
        ch, word = text[at], at > 0 and (text[at - 1].isalnum() or text[at - 1] == "_")
        end = None
        if text.startswith("//", at):
            end = text.find("\n", at)
            end = len(text) if end < 0 else end
        elif off != "literals" and text.startswith("/*", at):
            close = text.find("*/", at + 2)
            end = len(text) if close < 0 else close + 2
        elif off != "literals" and not word and (raw := RAW.match(text, at)):
            close = text.find('"' + raw.group(1), raw.end())
            end = len(text) if close < 0 else close + 1 + len(raw.group(1))
        elif ch == '"':
            close = STRING.match(text, at + 1)
            end = len(text) if close is None else close.end()
        elif off != "chars" and not word and ch in "b'" and (lit := CHAR.match(text, at)):
            end = lit.end()
        if end is None:
            at += 1
            continue
        for index in range(at, end):
            if chars[index] != "\n":
                chars[index] = " "
        at = end
    return "".join(chars)

def test_mask(text, off=""):
    """Per line, whether a #[cfg(test)] attribute covers it: the attribute covers the one item after
    it, to its matching brace or its `;`. Incident: stopping at the first marker hid 2,285 production
    lines below mid-file test helpers from every gate that reads production code."""
    mask, done = [False] * len(text.splitlines()), 0
    visible = text if off == "markers" else normal_code(text, off)
    for marker in re.finditer(r"^[ \t]*#\[cfg\(test\)\]", visible, re.M):
        if marker.start() < done:
            continue
        done = len(text) if off == "first" else item_end(text, marker.end())
        first, last = text.count("\n", 0, marker.start()), text.count("\n", 0, done)
        mask[first:last + 1] = [True] * (last + 1 - first)
    return mask

def item_end(text, at):
    """The offset of the `}` or `;` that ends the item starting at `at`, read past strings, raw
    strings, char literals and comments, so a brace in a test's JSON fixture counts for nothing."""
    # ponytail: block comments do not nest here; none in the tree sits inside a test item.
    depth, opened = 0, False
    while 0 <= at < len(text):
        ch, word = text[at], at > 0 and (text[at - 1].isalnum() or text[at - 1] == "_")
        if text.startswith("//", at):
            at = text.find("\n", at)
        elif text.startswith("/*", at):
            at = text.find("*/", at) + 1 or -1
        elif not word and (raw := RAW.match(text, at)):
            at = text.find('"' + raw.group(1), raw.end())
            at = at + len(raw.group(1)) if at >= 0 else -1
        elif ch == '"':
            close = STRING.match(text, at + 1)
            at = close.end() - 1 if close else -1
        elif not word and ch in "b'" and (lit := CHAR.match(text, at)):
            at = lit.end() - 1
        elif ch in "{([":
            depth, opened = depth + 1, opened or ch == "{"
        elif ch in "})]":
            depth -= 1
            if depth <= 0 and opened:
                return at
        elif ch == ";" and depth == 0:
            return at
        at = at + 1 if at >= 0 else -1
    return len(text)

def git(*args):
    return gitrun.run(("git", "-C", str(ROOT)) + args, text=True, timeout=gitrun.SECS)

def base_commit():
    """(ref, sha) where this branch left main: the size gates price growth from here, so a shrink
    on main tightens the next branch with no commit, and two branches never write one ceiling."""
    # Mid-merge the commit being made has MERGE_HEAD as a parent too: its fork, not HEAD's, is judged.
    tips = ("HEAD", "MERGE_HEAD") if git("rev-parse", "--verify", "--quiet", "MERGE_HEAD").returncode == 0 else ("HEAD",)
    for ref in ("origin/main", "main"):
        if git("rev-parse", "--verify", "--quiet", ref).returncode == 0:
            found = git("merge-base", ref, *tips)
            if found.returncode == 0:
                return ref, found.stdout.strip()
    return None, None

def skip_on_candidate(name):
    """A queue candidate carries other PRs' growth, each already judged at its own fork."""
    if os.environ.get("GITHUB_REF") == "refs/heads/queue/candidate":
        print(f"skip {name} (queue candidate: each member was judged at its own head)")
        sys.exit(0)

def fork():
    return base_commit()[1]

def texts(pattern, rev=None):
    """{repo path: text} for files under crates/ matching `pattern`, in the working tree or at `rev`."""
    if rev is None:
        return {str(p.relative_to(ROOT)): p.read_text(errors="replace") for p in sorted((ROOT / "crates").rglob("*.rs"))
                if pattern.match(str(p.relative_to(ROOT)))}
    names = [n for n in git("ls-tree", "-r", "--name-only", rev, "--", "crates").stdout.splitlines() if pattern.match(n)]
    ran = gitrun.run(("git", "-C", str(ROOT), "cat-file", "--batch"), input="".join(f"{rev}:{n}\n" for n in names).encode(), timeout=gitrun.SECS)
    if ran.returncode:
        raise gitrun.Failed(f"git cat-file --batch exited {ran.returncode}: {ran.stderr.decode(errors='replace')[-300:]}")
    batch = ran.stdout
    out, at = {}, 0
    for name in names:
        head_end = batch.index(b"\n", at)
        header = batch[at:head_end].split()
        if len(header) != 3:
            fail([f"git cat-file has no blob for {rev[:8]}:{name} ({header[-1].decode()}); fetch the full history"], "fork texts")
        size = int(header[2])
        out[name] = batch[head_end + 1:head_end + 1 + size].decode(errors="replace")
        at = head_end + 1 + size + 1
    return out

@contextlib.contextmanager
def scratch_repo(prefix, seed):
    """A git repo holding these guardrails and `seed` ({path: text or bytes}) on main, checked out on
    `topic`; yields (dir, run), run being a command in it with CARGO_TARGET_DIR unset; removed after."""
    tmp = pathlib.Path(tempfile.mkdtemp(prefix=prefix))
    env = {k: v for k, v in os.environ.items() if k not in ("CARGO_TARGET_DIR", "GITHUB_REF")}
    run = lambda *a: subprocess.run(a, cwd=tmp, capture_output=True, text=True, env=env)
    try:
        shutil.copytree(pathlib.Path(__file__).parent, tmp / "scripts/guardrails", ignore=shutil.ignore_patterns("baselines", "__pycache__"))
        shutil.copytree(ROOT / "python/yi_sdk/src/yi_sdk/kit", tmp / "python/yi_sdk/src/yi_sdk/kit", ignore=shutil.ignore_patterns("__pycache__"))
        for name, body in seed.items():
            (tmp / name).parent.mkdir(parents=True, exist_ok=True)
            (tmp / name).write_bytes(body if isinstance(body, bytes) else body.encode())
        for args in (("init", "-q", "-b", "main"), ("add", "-A"), ("commit", "-q", "-m", "seed"), ("checkout", "-q", "-b", "topic")):
            run("git", "-c", "user.name=t", "-c", "user.email=t@t", *args)
        yield tmp, run
    finally:
        shutil.rmtree(tmp)

def no_fork(name):
    fail(["no origin/main or main to find this branch's fork point; a shallow clone cannot run this gate"], name)

def fail(msgs, name):
    if msgs:
        print(f"FAIL {name}")
        for m in msgs:
            print(f"  {m}")
        sys.exit(1)
    print(f"ok   {name}")
