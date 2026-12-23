#!/usr/bin/env python3
"""Commit subjects: one plain imperative sentence, no trailers. The same rule
judges a PR title, but from check_pr_metadata.py — `subject_errors` is the one
implementation and CI imports it rather than re-deriving it.
Incident: every commit across the five open PRs carried an assistant co-author
trailer. Scans HEAD --not origin/main, so the landed history stays untouched."""
import argparse, os, pathlib, re, subprocess, sys, tempfile
sys.path.insert(0, str(pathlib.Path(__file__).parent))
from _common import ROOT, base_commit, fail, git

ASSISTANTS = ("claude", "anthropic", "copilot", "cursor", "codex", "gemini", "devin")
NAMED = re.compile(r"\b(" + "|".join(ASSISTANTS) + r")\b", re.I)
# git's own trailer parser, not a regex over the body: the gate's first commit
# named the trailer in its prose, which any line-matching pattern would flag.
TRAILERS = "%(trailers:only,unfold,separator=%x0b)"
FORMAT = f"%H%x00%s%x00{TRAILERS}%x1e"
# The optimizer's run record is landed law (prompt-flywheel plan §8) and git
# appends the sign-off itself; every other key is the drift this gate stops.
TRAILER_OK = re.compile(r"^(Opt-(Run|Delta|Lever|Cases)|Signed-off-by)$", re.I)
# `Plan:` is the third carve-out: it indexes a commit to the todo that asked for
# it, so `git blame` resolves to the user's own words. Its value is checked
# because a trailer nothing can resolve indexes nothing.
PLAN_TRAILER = re.compile(r"^plan://[a-z0-9.-]+/[^\s]+$")
GITHUB_COMMIT = re.compile(r"[0-9a-f]{40}")
# The squash intake (scripts/intake/bridge.py) writes these from here; `GitHub-Commit` is the older import's.
INTAKE = ("GitHub-Head", "Mirror-Base", "Forge-Base")
IMPORTED = {key.lower() for key in ("GitHub-Commit", *INTAKE)}

LIMIT = 72
PREFIX = "Ratchet: "
GIT_NATIVE = re.compile(r"^(Merge|Revert)\b")
OTHER_PREFIX = re.compile(r"^([A-Za-z][A-Za-z-]*)(\([^)]*\))?!?: ")
NOT_IMPERATIVE = re.compile(
    r"^(Added|Adding|Fixed|Fixes|Fixing|Updated|Updating|Removed|Removing"
    r"|Changed|Changing|Created|Creating|Deleted|Deleting|Renamed|Renaming"
    r"|Moved|Moving|Refactored|Refactoring|Implemented|Implementing"
    r"|Bumped|Bumping|Wrote|Made)\b"
)
SCRATCH = re.compile(r"^(WIP\b|wip\b|fixup!|squash!|amend!)")
MEASURE = re.compile(r"\d+\s*->\s*\d+")
ID = re.compile(r"\b[A-Z]{1,3}\d+\b|§[\d.]+|#\d+")
STOP = frozenset("see per cf ref row rows the of in and for to a an at on with".split())


def substantive(subject):
    words = re.sub(r"[^A-Za-z0-9.'-]+", " ", ID.sub(" ", subject)).split()
    return [w for w in words if w.lower() not in STOP and not w.strip(".-'").replace(".", "").isdigit()]


def subject_errors(subject):
    if GIT_NATIVE.match(subject):
        return []
    errs = []
    if len(subject) > LIMIT:
        errs.append(f"{len(subject)} chars > {LIMIT}")
    if subject.endswith("."):
        errs.append("ends in a period")
    if SCRATCH.match(subject):
        errs.append("WIP/fixup!/squash! subject — squash it before pushing")
    prefix = OTHER_PREFIX.match(subject)
    if prefix and not subject.startswith(PREFIX):
        errs.append(f"unknown prefix {prefix.group(0)!r} — the only one is 'Ratchet: '")
    elif not subject[:1].isupper():
        errs.append("does not start with a capital letter")
    if NOT_IMPERATIVE.match(subject):
        errs.append("past or progressive verb — write the imperative ('Add', not 'Added')")
    if subject.startswith(PREFIX):
        if re.search(r"\d", subject[len(PREFIX) :]) and not MEASURE.search(subject):
            errs.append("a measured ratchet shows its move as 'X -> Y'")
    if ID.search(subject) and len(substantive(subject)) < 2:
        errs.append("ids carry no fact to a cold reader — say what changed, id in the body")
    return errs


def trailer_errors(trailers):
    errs = []
    for line in trailers.split("\x0b"):
        key, _, value = line.partition(":")
        key = key.strip()
        if not key or TRAILER_OK.match(key):
            continue
        if key.lower() in IMPORTED:
            if not GITHUB_COMMIT.fullmatch(value.strip()):
                errs.append(f"{key} trailer {value.strip()!r} is not a full commit id")
            continue
        if key.lower() == "plan":
            if not PLAN_TRAILER.match(value.strip()):
                errs.append(f"Plan trailer {value.strip()!r} is not a plan://<plan>/<todo> url")
            continue
        if key.lower() == "co-authored-by" and NAMED.search(value):
            errs.append(f"assistant co-author trailer {value.strip()!r}")
        else:
            errs.append(f"unexpected trailer {key!r}")
    return errs


BASELINES = "scripts/guardrails/baselines/"
KIT = "python/yi_sdk/src/yi_sdk/kit/"


def code_path(path):
    if path.startswith("crates/") and "/src/" in path:
        return True
    return path == "justfile" or path.startswith(KIT) or (path.startswith("scripts/") and not path.startswith(BASELINES))


def mix_errors(parents, edits):
    """A baseline modification never rides beside code; a merge is exempt. A deletion rides with the
    gate that stopped reading it: a gate still reading the file crashes, and check_orphans refuses
    one nobody reads, so only a modification can hide growth. A new baseline seeds with its gate."""
    if parents > 1:
        return []
    baselines = sum(1 for status, f in edits if f.startswith(BASELINES) and status == "M")
    code = sum(1 for _, f in edits if code_path(f))
    if baselines and code:
        return [f"{baselines} baseline edit(s) ride beside {code} code file(s); a baseline edit lands in its own commit (a new baseline may seed with its gate)"]
    return []


def hook_refuses(message, reason=""):
    """The real commit-msg hook under a real `git commit`: refused for `reason`, or accepted ([])."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")} | {"GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
    with tempfile.TemporaryDirectory() as tmp:
        (pathlib.Path(tmp) / "hooks").mkdir()
        (pathlib.Path(tmp) / "hooks/commit-msg").symlink_to(ROOT / "scripts/hooks/commit-msg")
        subprocess.run(["git", "init", "-q", tmp], env=env, check=True)
        ran = subprocess.run(["git", "-C", tmp, "-c", f"core.hooksPath={tmp}/hooks", "-c", "user.name=t", "-c", "user.email=t@t",
                              "commit", "-q", "--allow-empty", "-F", "-"], input=message, capture_output=True, text=True, env=env)
    said = ran.stdout + ran.stderr
    return [said] if ran.returncode and reason in said else []


def selfcheck():
    b, code = BASELINES + "panic_budget.json", "scripts/guardrails/check_panic.py"
    cases = {
        "a modified baseline beside code": (mix_errors(1, [("M", b), ("M", code)]), True),
        "a modified baseline beside a src file": (mix_errors(1, [("M", b), ("M", "crates/a/src/lib.rs")]), True),
        "a modified baseline beside the bots' kit": (mix_errors(1, [("M", b), ("M", KIT + "gitrun.py")]), True),
        "a modified baseline alone": (mix_errors(1, [("M", b)]), False),
        "a deleted baseline beside its gate": (mix_errors(1, [("D", b), ("M", code)]), False),
        "a new baseline seeding with its gate": (mix_errors(1, [("A", b), ("A", code)]), False),
        "a merge carrying both": (mix_errors(2, [("M", b), ("M", code)]), False),
        "a doc beside a baseline": (mix_errors(1, [("M", b), ("M", "docs/FORGE.md")]), False),
        "a forge source trailer": (trailer_errors("GitHub-Commit: d9417b163c2d704763d347b1eecb066b79183a91"), False),
        "a malformed forge source trailer": (trailer_errors("GitHub-Commit: d941"), True),
        "the squash intake's trailers": (trailer_errors("\x0b".join(f"{key}: {'a1' * 20}" for key in INTAKE)), False),
        "a malformed intake trailer": (trailer_errors("Mirror-Base: main"), True),
        "the commit-msg hook on a 72-char subject": (hook_refuses("Add " + "x" * 68 + "\n\nbody\n"), False),
        "the commit-msg hook on a 73-char subject": (hook_refuses("Add " + "x" * 69 + "\n", "73 chars > 72"), True),
        "the commit-msg hook on a co-author trailer": (hook_refuses("Add a thing\n\nCo-authored-by: Claude <c@a.invalid>\n",
                                                                    "assistant co-author trailer"), True),
    }
    fail([f"{name}: {'not refused' if refuse else 'refused'}" for name, (errs, refuse) in cases.items() if bool(errs) != refuse],
         "commit_style selfcheck")


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--range", help="git revision range (default: HEAD --not origin/main)")
    ap.add_argument("--selfcheck", action="store_true")
    args = ap.parse_args()
    if args.selfcheck:
        selfcheck()
        sys.exit(0)

    if args.range:
        span, hint = (args.range,), args.range
    else:
        hint = "origin/main"
        base = base_commit()[0]
        if base is None:
            print("FAIL commit_style")
            print("  no origin/main or main to compare against; a shallow clone cannot")
            print("  run this gate, and passing blind is what it exists to prevent")
            sys.exit(1)
        span = ("HEAD", "--not", base)

    log = git("log", f"--format={FORMAT}", *span)
    if log.returncode != 0:
        print("FAIL commit_style")
        print(f"  git log failed: {log.stderr.strip()}")
        sys.exit(1)

    def composition_errors(sha):
        show = git("show", "--name-status", "--format=%P", sha)
        if show.returncode != 0:
            return [f"git show failed: {show.stderr.strip()}"]
        lines = show.stdout.splitlines()
        edits = [(parts[0][:1], parts[-1]) for parts in (line.split("\t") for line in lines[1:]) if len(parts) >= 2]
        return mix_errors(len(lines[0].split()) if lines else 1, edits)


    errs, seen = [], 0
    for record in log.stdout.split("\x1e"):
        if not record.strip():
            continue
        sha, subject, trailers = record.strip("\n").split("\x00", 2)
        seen += 1
        for e in subject_errors(subject) + trailer_errors(trailers) + composition_errors(sha):
            errs.append(f"{sha[:8]} {subject} — {e}")
    if errs:
        errs.append(f"rewrite the messages: git rebase -i {hint}")
    fail(errs, f"commit_style ({seen} commits)")
