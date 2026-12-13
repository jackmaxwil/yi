#!/usr/bin/env python3
"""Finish a branch on the forge with verbs a session cannot get wrong.

The failure modes this replaces were all observed: baselines committed beside code
(commit_style refuses the push), subjects past 72 characters, a `git push` killed
mid-lane by a two-minute timeout, a PR opened against a closed issue (the `title` job
fails and the CLI says nothing), a green PR that will not merge because `main` moved
("head behind base" is only visible through the API), and a merge loop that retried
a refusal it never read. Every verb here does the check first and prints the fix.

Transport is `fgj api`, because fgj already holds the login and trusts the estate's
CA; python's urllib does not. Decisions are pure functions so the selfcheck can walk
them without a server.
"""
import argparse
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import time
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parents[1]


def job_secs(workflow):
    """A bot job's time limit, from the one place it is set: its workflow's `timeout-minutes`.
    The runner's own cap (the infra repository `CI_RUNNER_JOB_TIMEOUT`, 120m) must not be below it."""
    text = (ROOT / ".forgejo/workflows" / f"{workflow}.yml").read_text()
    found = re.search(r"^\s+timeout-minutes:\s*(\d+)\s*$", text, re.M)
    if not found:
        raise ValueError(f"{workflow}.yml sets no timeout-minutes, the job limit the bot budgets from")
    return int(found.group(1)) * 60
sys.path[:0] = [str(ROOT / "scripts"), str(ROOT / "python/yi_sdk/src/yi_sdk/kit")]
sys.path.insert(0, str(ROOT / "scripts/guardrails"))
import forge  # noqa: E402
import gitrun  # noqa: E402
import tape  # noqa: E402
import checkout_guard  # noqa: E402
import check_pr_metadata as gate  # noqa: E402
from check_pr_metadata import DRAFT  # noqa: E402
from forge_tracking import BOT  # noqa: E402
from _common import base_commit  # noqa: E402
import check_intent  # noqa: E402
from check_changes import pending  # noqa: E402

BASELINES = ROOT / "scripts/guardrails/baselines"
SUBJECT_LIMIT = 72
LINUX_TARGET = "x86_64-unknown-linux-gnu"
PLATFORM = sys.platform
POLL = 20
WEB = f"https://{forge.HOST}"
# Invariant: a bot pass gives every forge call one of these, so a hung fgj or fetch ends that one PR's step;
# a fetch moves history and gets the longer one.
FORGE_SECS, GIT_SECS = 60, gitrun.SECS
# A merge or an update is a git merge on the forge, hooks and a status fan-out, so it gets the longest limit here.
MERGE_SECS = GIT_SECS
# A person's commit and push run the repository's hooks, which run the gates, so they get two hours.
HOOK_SECS = 2 * 3600


def forge_env(remote, token=None):
    """This process's environment with `token` (the bot's by default) as an Authorization header for `remote`'s host alone,
    through git's environment config: never on an argv, never in a repository's config, where a pull request's code reads it."""
    token = token or os.environ.get("FGJ_TOKEN")
    if not token or not remote.startswith("http"):
        return dict(os.environ)
    parts = urllib.parse.urlsplit(remote)
    key = f"http.{parts.scheme}://{parts.netloc}/.extraheader"
    return {**os.environ, "GIT_CONFIG_COUNT": "2", "GIT_CONFIG_KEY_0": key, "GIT_CONFIG_VALUE_0": "",
            "GIT_CONFIG_KEY_1": key, "GIT_CONFIG_VALUE_1": f"Authorization: token {token}"}


def git(*args, check=False, timeout=None, quiet=False):
    """git in this checkout, its stdout stripped. A nonzero exit is SystemExit under `check` (a person's verb), the output
    as it stands under `quiet` (the caller reads a failure as an answer and says why), else gitrun.Failed. A fetch alone
    carries the token, for that one process, since the job's checkout keeps none (autofix.yml: persist-credentials)."""
    env = None
    if args[:1] == ("fetch",) and os.environ.get("FGJ_TOKEN"):
        remote = gitrun.run(("git", "-C", str(ROOT), "remote", "get-url", "origin"), timeout=GIT_SECS, text=True, errors="replace").stdout.strip()
        env = forge_env(remote)
    out = gitrun.run(("git", "-C", str(ROOT)) + args, timeout=timeout or GIT_SECS, text=True, errors="replace", env=env)
    if check and out.returncode != 0:
        raise SystemExit(f"git {' '.join(args)}: {out.stderr.strip()}")
    if out.returncode and not quiet:
        raise gitrun.Failed(f"git {' '.join(args)}: {out.stderr.strip()}")
    return out.stdout.strip()


def ahead(rev, base, check=False):
    """The commits `rev` has that `base` does not: two heads sharing one were built one on the other."""
    return set(git("rev-list", rev, f"^{base}", check=check).split())


def repo_of(url):
    """`ssh://git@forge:2222/apex/yi.git` and `https://git/apex/yi` both name apex/yi."""
    found = re.search(r"[:/]([^/:]+/[^/]+?)(?:\.git)?/?$", url.strip())
    return found.group(1) if found else None


def repo():
    name = repo_of(git("remote", "get-url", "origin"))
    if not name:
        raise SystemExit("origin is not a forge repository")
    return name


def scope():
    """`-R` and `--hostname` on every fgj verb: a worktree's `.git` is a file fgj cannot read."""
    return ("-R", repo(), "--hostname", forge.HOST)


fgj_api = forge.api


def branch():
    return git("rev-parse", "--abbrev-ref", "HEAD")


def pull(number, timeout=FORGE_SECS):
    pr = fgj_api("GET", f"repos/{repo()}/pulls/{number}", timeout=timeout)
    if not pr or "number" not in pr:
        raise SystemExit(f"#{number}: {pr.get('message') if pr else 'no such pull request'}")
    return pr


def open_pulls(timeout=FORGE_SECS):
    """Every open pull request, page by page: the forge returns 50 a page, and a reader of page one
    alone never sees the oldest. Incident: 102 were open and a pass saw #1830..#1891 only."""
    bad = []

    def transport(method, path, body):
        batch = fgj_api(method, path, body, timeout=timeout)
        if not isinstance(batch, list) and not bad:
            bad.append(batch)
        return batch

    found = list(forge.paged(transport, f"repos/{repo()}/pulls?state=open"))
    # Incident: an unsigned fgj answered the listing with an error object the loop then indexed, so
    # every page's reply is judged, and a 404 (None) is a failed page, not an empty one.
    return bad[0] if bad else found


def pull_for_branch(name):
    for pr in open_pulls() or []:
        if pr.get("head", {}).get("ref") == name:
            return pr
    return None


def pull_number(arg):
    if arg:
        return int(arg)
    pr = pull_for_branch(branch())
    if not pr:
        raise SystemExit(f"no open pull request for {branch()} — just pr open \"<title>\"")
    return pr["number"]


# --- the pure decisions ----------------------------------------------------------


GATE_LANES = ("gate (desktop)", "gate (guardrails)", "gate (lint)", "gate (test)")


def head_lanes(jobs, lanes=GATE_LANES):
    """Invariant: the forge makes every lane of the gate a `Waiting to run` status in the second it
    makes the run, so a head whose other lanes have one and whose desktop lane has none predates it."""
    predates = "gate (desktop)" not in jobs and all(lane in jobs for lane in GATE_LANES if lane != "gate (desktop)")
    return [lane for lane in lanes if lane != "gate (desktop)" or not predates]


BOT_PATHS = (".forgejo/workflows/", "scripts/hooks/", "scripts/pr_review.py", "scripts/pr_autofix.py", "scripts/pr_queue.py",
             "scripts/queue_program.py", "scripts/queue_shadow.py", "scripts/review_program.py", "scripts/fixer_program.py", "python/yi_sdk/src/yi_sdk/kit/", "scripts/forge_pr.py", "scripts/forge_tracking.py", "scripts/forgejo_pr_comment.py", "scripts/runner_retry.py", "scripts/bot_meter.py",
             "scripts/lane_needs.sh", "scripts/lane_scope.py")
# What the fixer's worker runs or is built from: a change to any of these is proven in that worker before it lands (box.yml).
BOX_PATHS = (*BOT_PATHS, "justfile", "desktop/justfile", "rust-toolchain.toml", "desktop/rust-toolchain.toml")


def every(path, words, timeout=FORGE_SECS, gone_empty=False):
    """Every page of the listing at `path`; Unanswered in the caller's `words` when a page is no listing, a 404 included
    unless `gone_empty`, where an empty answer (a 404's None) lists nothing: only the labels, where every write then refuses."""
    listed = []

    def page(method, url, _):
        answer = fgj_api(method, url, timeout=timeout)
        # Incident: the timeline answers a page past its last with `null`, not `[]`, so a timeline of exactly one
        # full page stopped every queue tick; after a page that listed, nothing is the end and not a missing listing.
        listed.append(forge.listed(answer or [] if gone_empty or listed else answer, words))
        return listed[-1]
    return list(forge.paged(page, path))


def bots(number, among=BOT_PATHS):
    """Invariant: the workflows run main's scripts, so landing a PR that edits a bot deploys it; only the owner's label does."""
    paths = (f.get(key) or "" for f in every(f"repos/{repo()}/pulls/{number}/files?x=1", f"the forge did not list #{number}'s changed files")
             for key in ("filename", "previous_filename"))
    return any(path.startswith(among) for path in paths)


def required_jobs(contexts):
    """`pr / gate (test) (pull_request)` is the job named `gate (test)`."""
    jobs = []
    for context in contexts:
        name = re.sub(r"^[\w-]+ / ", "", context)
        name = re.sub(r" \((?:pull_request(?:_target)?|push)\)$", "", name)
        jobs.append(name)
    return jobs


def failed_jobs(jobs, lanes=(*GATE_LANES, "title")):
    return [job for job in lanes if jobs.get(job) == "failure"]


def decide(pr, jobs, required, behind):
    if pr.get("merged"):
        return "merged"
    if pr.get("state") != "open":
        return "closed"
    if behind:
        return "behind"
    required = head_lanes(jobs, required)
    failed = failed_jobs(jobs, required)
    if "title" in failed:
        return "failed:title"
    if failed:
        return f"failed:{failed[0]}"
    # The forge refuses to merge a draft, so polling one for green waits on nothing.
    if pr.get("title", "").startswith(DRAFT):
        return "draft"
    if all(jobs.get(job) == "success" for job in required):
        return "green"
    return "pending"


def ratchet_subject(parts, topic):
    """`Ratchet: test LOC 1 -> 2, tui crate 3 -> 4 for the rail`, cut to the limit
    by dropping the topic, then the parts from the right."""
    parts = list(parts)
    while parts:
        subject = "Ratchet: " + ", ".join(parts) + (f" for {topic}" if topic else "")
        if len(subject) <= SUBJECT_LIMIT:
            return subject
        if topic:
            topic = ""
        else:
            parts.pop()
    return "Ratchet: baselines"


# --- the verbs --------------------------------------------------------------------


def baseline_paths():
    return sorted(str(path.relative_to(ROOT)) for path in BASELINES.iterdir() if path.is_file())


def dirty(paths):
    return [path for path in paths if git("status", "--porcelain", "--", path)]


def read_json(path):
    try:
        return json.loads((ROOT / path).read_text())
    except (OSError, json.JSONDecodeError):
        return {}


def cmd_ratchet(args):
    before = {path: read_json(path) for path in baseline_paths()}
    # The size ceilings are measured at the fork and raised in a change file; these still store one.
    for script in ("check_schemas_lock.py", "check_request_budget.py"):
        subprocess.run((sys.executable, str(ROOT / "scripts/guardrails" / script), "--update"), check=False)
    changed = dirty(baseline_paths())
    if not changed:
        print("ratchet: every baseline already matches")
        return 0
    parts = []
    for path in changed:
        was, now = before.get(path, {}), read_json(path)
        stem = pathlib.Path(path).stem
        if stem == "request_budget":
            for key in ("system", "tools", "total"):
                if was.get(key) != now.get(key):
                    parts.append(f"request budget {key} {was.get(key, '?')} -> {now.get(key, '?')}")
        else:
            parts.append(stem.replace("_", " "))
    subject = ratchet_subject(parts, args.topic)
    git("commit", "-q", "-m", subject, "--", *changed, check=True)
    print(f"ratchet: {subject}")
    return 0


def read_body(arg):
    path = pathlib.Path(arg)
    try:
        return path.read_text().strip() if path.is_file() else arg.strip()
    except OSError:
        return arg.strip()


def dirty_tree():
    return [line for line in git("status", "--porcelain", "--untracked-files=all").splitlines()
            if not line[3:].startswith(".yi/plans/")]



def cmd_commit(args):
    from check_commit_style import subject_errors

    errs = subject_errors(args.subject.strip())
    if errs:
        for err in errs:
            print(f"subject: {err}")
        return 1
    if dirty(baseline_paths()):
        print("commit: baselines moved — ratcheting them into their own commit first")
        cmd_ratchet(argparse.Namespace(topic=args.topic or ""))
    if args.paths:
        git("add", "--", *args.paths, check=True)
    if not git("diff", "--cached", "--name-only"):
        left = git("status", "--porcelain")
        print("commit: nothing staged; name the paths to commit:" if left else "commit: nothing to commit")
        print(left)
        return 1 if left else 0
    if lost := unrecorded_cuts(staged=True, paths=args.paths):
        return refuse_cuts("commit", lost, "this commit")
    message = ["-m", args.subject.strip()]
    if args.body:
        message += ["-m", read_body(args.body)]
    out = gitrun.run(("git", "-C", str(ROOT), "commit", "-q", *message, *(("--", *args.paths) if args.paths else ())), capture=False, timeout=HOOK_SECS)
    if out.returncode != 0:
        return out.returncode
    # The commit landed, so an unread short hash is only missing from this line.
    print(f"committed {git('rev-parse', '--short', 'HEAD', quiet=True)} {args.subject.strip()}")
    return 0


# Incident: a push that changed one script compiled the whole workspace for Linux; these are the paths clippy reads (justfile rust-fast).
RUST_PATHS = ("crates/", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "clippy.toml", "rustfmt.toml", ".cargo/")


def changed_crates(text):
    paths = (line.split("/") for line in text.splitlines())
    return sorted({f"yi-{parts[1]}" for parts in paths if len(parts) > 2 and parts[0] == "crates" and parts[1]})


def zig_env():
    import shutil

    if PLATFORM == "linux" or not shutil.which("zig"):
        return {}
    scripts = ROOT / "scripts"
    triple = LINUX_TARGET.replace("-", "_")
    return {
        "ZIG_TARGET": LINUX_TARGET.replace("-unknown", ""),
        f"CC_{triple}": str(scripts / "zigcc.sh"),
        f"AR_{triple}": str(scripts / "zigar.sh"),
        f"CARGO_TARGET_{triple.upper()}_LINKER": str(scripts / "zigcc.sh"),
    }


def refuse_cuts(verb, lost, scope):
    print("\n".join(lost) + f"\n{verb}: refused — say what {scope} deletes on purpose, so no later branch puts it back")
    return 1


def unrecorded_cuts(staged=False, paths=()):
    base = base_commit()[1]
    if base is None:
        return []
    lost = check_intent.unrecorded(check_intent.branch_diff(base, staged), [f for _, f in pending(base)])
    named = [os.path.normpath(path) for path in paths]
    return [line for line in lost if not named or any(n == "." or (p := line.split(": ", 1)[0]) == n or p.startswith(n + "/") for n in named)]


def linux_clippy_command(crates, no_tui=False):
    command = ["cargo", "clippy"]
    if no_tui:
        command += ["-p", "yi-cli", "--no-default-features"]
    else:
        for crate in crates:
            command += ["-p", crate]
        command += ["--all-targets"] if crates else ["--workspace", "--all-targets"]
    return command + ["--target", LINUX_TARGET, "--", "-D", "warnings"]


def linux_clippy():
    try:
        targets = subprocess.run(("rustup", "target", "list", "--installed"), capture_output=True, text=True, check=False)
        if targets.returncode:
            print((targets.stdout + targets.stderr).strip())
            return targets.returncode
        if LINUX_TARGET not in targets.stdout.splitlines():
            added = subprocess.run(("rustup", "target", "add", LINUX_TARGET), capture_output=True, text=True, check=False)
            if added.returncode:
                lines = (added.stdout + added.stderr).strip().splitlines()
                reason = lines[-1] if lines else f"exit {added.returncode}"
                print(f"skip linux-clippy (rustup target add {LINUX_TARGET} failed: {reason})")
                return 0
        _, base = base_commit()
        if base is None:
            print("linux-clippy: no origin/main or main to diff against")
            return 1
        diff = git("diff", "--name-only", base, check=True)
        if not diff:
            print("skip linux-clippy (no changes relative to main)")
            return 0
        if not any(path.startswith(RUST_PATHS) for path in diff.splitlines()):
            print("skip linux-clippy (this branch changes no Rust; the forge's lint lane runs it)")
            return 0
        crates = changed_crates(diff)
        print(f"linux-clippy: {', '.join(crates) if crates else 'workspace'}")
        env = {**zig_env(), **os.environ}
        for command in (linux_clippy_command(crates), linux_clippy_command(crates, no_tui=True)):
            result = subprocess.run(command, cwd=ROOT, env=env, check=False)
            if result.returncode:
                if PLATFORM != "linux" and not zig_env():
                    print("hint: if the failure above was a C build (a missing sysroot or assert.h), install zig (brew install zig) and rerun")
                return result.returncode
        return 0
    except OSError as error:
        print(f"skip linux-clippy ({error})")
        return 0


def cmd_push(args):
    name = branch()
    if dirty_tree():
        print("push: the tree is dirty — just commit first")
        return 1
    if lost := unrecorded_cuts():
        return refuse_cuts("push", lost, "this branch")
    if linux_clippy():
        return 1
    print(f"push: {name}; the forge gate runs the lanes — `just pr status N` reads the verdict")
    out = gitrun.run(("git", "-C", str(ROOT), "push", "-u", "origin", name), capture=False, timeout=HOOK_SECS)
    return out.returncode


def pushed():
    name = branch()
    remote = git("ls-remote", "origin", f"refs/heads/{name}").split()
    return bool(remote) and remote[0] == git("rev-parse", "HEAD")


def issue_reader(method, url, payload=None):
    """check_pr_metadata's transport, bounded: an issue read that did not answer is a forge that did not say."""
    try:
        return fgj_api(method, url, payload, timeout=FORGE_SECS)
    except subprocess.TimeoutExpired:
        raise forge.Unanswered(f"the forge did not answer {url} within {FORGE_SECS} s, so the body's issues are unread") from None


def check_problems(title, body):
    errs = [f"title: {err}" for err in gate.title_errors(title.strip())]
    errs += gate.template_problems(body)
    measured, why = gate.measure()
    if why:
        return errs + [why]
    ledger_added, changelog_added, src_net, (surface_added, surface_changed) = measured
    errs += gate.surface_problems(body, surface_added, surface_changed)
    errs += gate.body_problems(issue_reader, "", repo(), body, [gate.row_key(row) for row in ledger_added], changelog_added, src_net)
    return errs


def cmd_check(args):
    if args.number:
        pr = pull(args.number)
        title, body = pr["title"], pr.get("body") or ""
    else:
        title = args.title or ""
        body = compose_body(args)
    errs = check_problems(title, body)
    for err in errs:
        print(err)
    print("check: " + ("the title job would fail" if errs else "the title job passes"))
    return 1 if errs else 0


def dedupe_counted(body, counted):
    """A section the author already wrote — matched by its level-two heading,
    case-insensitive — wins over the prefill, so `just pr open` never prints a
    section twice. The prefill's own header comment goes too: appended after the
    author's prose it would sit in their last section, which the template check
    then refuses as a placeholder."""
    have = {line[3:].strip().lower() for line in body.splitlines() if line.startswith("## ")}
    out, keep = [], False
    for line in counted.splitlines():
        if line.startswith("## "):
            keep = line[3:].strip().lower() not in have
        if keep:
            out.append(line)
    return "\n".join(out).strip()


def compose_body(args):
    body = read_body(args.body) if args.body else ""
    cites = [f"Closes #{n}" for n in args.closes] + [f"Refs #{n}" for n in args.refs]
    if cites:
        body = ", ".join(cites) + ("\n\n" + body if body else "")
    counted = subprocess.run(
        (sys.executable, str(ROOT / "scripts/pr_body.py")), capture_output=True, text=True, check=False
    ).stdout.strip()
    if counted:
        counted = dedupe_counted(body, counted)
    return body + ("\n\n" + counted if counted else "")


def cmd_open(args):
    body = compose_body(args)
    # Every PR opens as a draft; `just pr ready` is what takes the marker off.
    title = DRAFT + args.title.removeprefix(DRAFT)
    errs = check_problems(title, body)
    if errs:
        for err in errs:
            print(err)
        print("open: refused — the title job would fail; fix the above first")
        return 1
    if lost := unrecorded_cuts():
        return refuse_cuts("open", lost, "this branch")
    import owners

    if taken := owners.taken():
        print("\n".join(taken) + "\nopen: refused — another open pull request owns these files")
        return 1
    # A host-run recipe never builds: pushing here would run a child's build.rs outside the sandbox.
    if not pushed():
        print("open: this branch is not pushed — just push first")
        return 1
    try:
        out = forge.fgj(("fgj", "pr", "create", *scope(), "--head", branch(), "--base", "main", "--title", title, "--body", body),
                        timeout=FORGE_SECS)
    except subprocess.TimeoutExpired:
        print(f"open: the forge did not answer within {FORGE_SECS} s; just pr status before opening it again")
        return 1
    found = re.search(r"#(\d+)", out.stdout + out.stderr)
    if not found:
        print((out.stdout + out.stderr).strip())
        return 1
    number = int(found.group(1))
    print(f"#{number} {WEB}/{repo()}/pulls/{number}")
    return 0


def cmd_edit(args):
    payload = {}
    if args.title:
        errs = gate.title_errors(args.title)
        if errs:
            for err in errs:
                print(f"title: {err}")
            return 1
        payload["title"] = args.title
    if args.body:
        body = read_body(args.body)
        errs = check_problems(payload.get("title", pull(args.number)["title"]), body)
        if errs:
            for err in errs:
                print(err)
            print("edit: refused — the title job would fail; fix the above first")
            return 1
        payload["body"] = body
    if not payload:
        print("edit: nothing to change (--title, --body)")
        return 1
    answer = forge.answered(fgj_api, "PATCH", f"repos/{repo()}/pulls/{args.number}", payload, timeout=FORGE_SECS)
    if not answer or answer.get("message"):
        print(f"#{args.number} not edited: {(answer or {}).get('message', 'the forge answered 404')}")
        return 1
    print(f"#{args.number} edited")
    return 0


def comment(number, text, timeout=FORGE_SECS):
    """Post `text` on the pull request; the forge's answer, which carries an `id` once it took it."""
    return fgj_api("POST", f"repos/{repo()}/issues/{number}/comments", {"body": text}, timeout=timeout)


def label_ids(name, made=None, timeout=FORGE_SECS):
    """Label name to id in repository `name`, every page, after making each of `made` (name to color and description) it
    lacks, an id None where the forge made none; Unanswered when the forge did not list them, which read as no labels before."""
    have = {label["name"]: label["id"] for label in every(f"repos/{name}/labels?x=1", "the forge did not list the labels", timeout, True)}
    for label, (color, description) in (made or {}).items():
        if label not in have:
            have[label] = (forge.answered(fgj_api, "POST", f"repos/{name}/labels", {"name": label, "color": color, "description": description},
                                          timeout=timeout) or {}).get("id")
    return have


def set_label(name, number, ids, label, on, timeout=FORGE_SECS):
    """Put `label` on #`number` or take it off (`ids` None lists them first): True once the forge confirmed it, else a falsy
    forge.Unconfirmed after one line naming the pull request, the label and the forge's words: a forge that refused, did not
    answer or listed a label row with no id, and an fgj that never ran, each come back so, never as a raise."""
    what = f"#{number}'s label {label} {'on' if on else 'off'}"
    try:
        ids = label_ids(name, timeout=timeout) if ids is None else ids
        missed = None if ids.get(label) else forge.Unconfirmed(f"refused: {name} has no `{label}` label")
    except forge.Unanswered as err:
        missed = forge.Unconfirmed(f"refused: {err}")
    except subprocess.TimeoutExpired:
        missed = forge.Unconfirmed(f"unanswered: the labels were not listed within {timeout} s")
    except (KeyError, OSError) as err:
        missed = forge.Unconfirmed(f"unanswered: the labels were not read: {err!r}")
    if missed is not None:
        print(f"{what}: {missed}"[:300])
        return missed
    moved = forge.wrote(fgj_api, what, *(("POST", f"repos/{name}/issues/{number}/labels", {"labels": [ids[label]]}) if on else
                                         ("DELETE", f"repos/{name}/issues/{number}/labels/{ids[label]}")), timeout=timeout)
    return True if moved else moved


def alarms(name, timeout=FORGE_SECS):
    """The bots' own open forge-plumbing issues, every page, False when the forge did not say. Not `q`: a search page
    of a 2,000-issue repo can miss one, which reads as a green base, and so would a first page of 50 alone."""
    try:
        found = every(f"repos/{name}/issues?state=open&type=issues&labels=area:forge-ci&created_by={BOT}", "the forge did not list the alarms", timeout)
    except (forge.Unanswered, subprocess.TimeoutExpired):
        # Invariant: False keeps a head red on its base waiting; an empty list would read as a green base.
        return False
    return [i for i in found if (i.get("user") or {}).get("login") == BOT]


def alarm_of(name, title, timeout=FORGE_SECS):
    """The bots' one open alarm titled `title`; None for none, False when the forge did not say."""
    found = alarms(name, timeout)
    return found if found is False else next((i for i in found if i.get("title") == title), None)


def alarm(name, ids, title, body, have=None, timeout=FORGE_SECS):
    """Open one of the bots' alarms, or give the open one `have` this body: its number, or None after saying why (`ids` None
    lists them). Invariant: an alarm is no planned work, so no size or milestone; `area:forge-ci` is how alarm_of finds it."""
    if have:
        forge.wrote(fgj_api, f"#{have['number']}'s body", "PATCH", f"repos/{name}/issues/{have['number']}", {"body": body}, timeout=timeout)
        return have["number"]
    area = (label_ids(name, timeout=timeout) if ids is None else ids).get("area:forge-ci")
    if area is None:
        print(f"no `area:forge-ci` label, which is how the next run finds {title!r}, so it is not opened")
        return None
    made = forge.wrote(fgj_api, f"opening {title!r}", "POST", f"repos/{name}/issues", {"title": title, "body": body, "labels": [area]}, timeout=timeout)
    number = made.get("number") if isinstance(made, dict) else None
    if made:
        print(f"opening {title!r} answered {number}")
    return number


def close_alarm(name, number, why, timeout=FORGE_SECS):
    """Close alarm #`number`, saying `why`: whether the forge confirmed it, so a refused or unanswered one is never logged as closed."""
    closed = forge.wrote(fgj_api, f"{why}; closing #{number}", "PATCH", f"repos/{name}/issues/{number}", {"state": "closed"}, timeout=timeout)
    if closed:
        print(f"{why}; #{number} closed")
    return bool(closed)


def undraft(number, title, timeout=FORGE_SECS):
    """Take the pull request titled `title` out of draft: the forge's refusal, or None once it left."""
    answer = fgj_api("PATCH", f"repos/{repo()}/pulls/{number}", {"title": title.removeprefix(DRAFT)}, timeout=timeout) or {}
    return None if answer.get("number") else answer.get("message", "the forge answered 404")


def cmd_ready(args):
    import pr_review

    number = pull_number(args.number)
    pr = pull(number)
    title = pr["title"]
    if not title.startswith(DRAFT):
        print(f"#{number} is not a draft")
        return 0
    rounds = pr_review.rounds_of(pr_review.comments(repo(), number), pr_review.authors(), number)
    errs = pr_review.ready_problems(rounds, pr["head"]["sha"], pr_review.holds_for(number, pr["base"]["ref"]))
    for err in errs:
        print(f"  {err}")
    if errs and pr_review.MODE == "blocking":
        print(f"ready: refused — #{number} stays a draft until a review round is clean on its head")
        return 1
    if refused := undraft(number, title):
        print(f"#{number} not readied: {refused}")
        return 1
    print(f"#{number} is ready: {title.removeprefix(DRAFT)}")
    return 0


def ancestor(rev, sha, repo=None):
    """Whether `rev` is in `sha`'s history: git's exit 0 or 1, and gitrun.Failed on any other.
    Incident: exit 128 read as behind chose a paid conflict fix."""
    check = gitrun.run(("git", "-C", str(repo or ROOT), "merge-base", "--is-ancestor", rev, sha), timeout=GIT_SECS, text=True, errors="replace")
    if check.returncode not in (0, 1):
        raise gitrun.Failed(f"git merge-base --is-ancestor {rev} {sha[:12]}: {check.stderr.strip()}")
    return check.returncode == 0


def is_behind(pr):
    """The forge's own refusal reason, computed here so it is seen before the merge."""
    git("fetch", "-q", "origin", "main", pr["head"]["ref"])
    return not ancestor("origin/main", pr["head"]["sha"])


def required(timeout=FORGE_SECS):
    """Invariant: a merge waits on every gate lane whatever the protection rule lists, because the
    rule is a setting someone can shorten and the merge verb is where red must stop."""
    protections = fgj_api("GET", f"repos/{repo()}/branch_protections", timeout=timeout)
    protected = ["title"]
    for protection in protections if isinstance(protections, list) else []:
        if protection.get("branch_name") == "main":
            protected = required_jobs(protection.get("status_check_contexts") or [])
    # Rounds are the review's check (unreviewed): an /override leaves the job's status red for good.
    return [job for job in dict.fromkeys([*GATE_LANES, *protected]) if job != "review"]


BOX = "box"


def with_box(need, jobs):
    """`need` and the box job where it ran on this head: its paths started it, so the head is not green before it is."""
    return [*need, *([BOX] if BOX in jobs and BOX not in need else [])]


def needed(pr, jobs):
    """What a merge of `pr` waits on: `required`, and the box job where it ran or where the pull request changes what the
    fixer's worker runs, so a head that predates the job or deletes it is not merged unproven."""
    need = with_box(required(), jobs)
    return need if BOX in need or not bots(pr["number"], BOX_PATHS) else [*need, BOX]


# Invariant: a 403 or 500 answers with a message and no statuses, which must not read as nothing waiting.
UNREAD = "the commit's statuses, unreadable"


def status_rows(name, sha, timeout=FORGE_SECS):
    """The forge's own status objects on one head, in its order; None when the forge did not say."""
    combined = fgj_api("GET", f"repos/{name}/commits/{sha}/status", timeout=timeout)
    if not isinstance(combined, dict) or "message" in combined:
        return None
    return combined.get("statuses") or []


def as_jobs(rows):
    """(job, state, description) for each of a head's status objects."""
    return [(required_jobs([s["context"]])[0], s["status"], s.get("description") or "") for s in rows]


def job_states(rows):
    """Job name to its newest state among `as_jobs` rows; an `error` is a failure."""
    return {job: "failure" if status == "error" else status for job, status, _ in rows}


def head_jobs(name, sha, timeout=FORGE_SECS):
    """Job name to its newest status on one head. Incident: the task list has no row until a runner
    claims a job, so #1887's waiting rerun read as its old failure, and 60 rows is an hour or two."""
    rows = status_rows(name, sha, timeout)
    return {UNREAD: "pending"} if rows is None else job_states(as_jobs(rows))


def jobs_of(pr, timeout=FORGE_SECS):
    return head_jobs(repo(), pr["head"]["sha"], timeout)


def report(pr, jobs, need, verdict):
    print(f"#{pr['number']} {pr['title']}")
    print(f"  head {pr['head']['sha'][:8]} ({pr['head']['ref']})  state {pr['state']}"
          + ("  merged" if pr.get("merged") else ""))
    for job in need:
        print(f"  {jobs.get(job, 'not run'):<10} {job}")
    hints = {
        "draft": f"a draft; the forge will not merge it — just pr ready {pr['number']} once it is reviewed",
        "behind": f"main moved under it, which needs no update: just pr merge {pr['number']} (the queue's candidate tests it merged with main)",
        "failed:title": f"the title job refused — just pr check {pr['number']} prints why",
        "pending": "the gate is still running",
        "green": f"green — just pr merge {pr['number']}",
        "merged": "landed",
        "closed": "closed without merging",
    }
    if verdict.startswith("failed:") and verdict != "failed:title":
        hints[verdict] = (f"{verdict[7:]} failed — `just pr retry {pr['number']}` classifies its logs and retries "
                          "only runner failures; push a fix for a code failure")
    print(f"  {hints.get(verdict, verdict)}")
    if verdict == "failed:title":
        print("".join(f"  {err}\n" for err in check_problems(pr["title"], pr.get("body") or "")), end="")


def cmd_status(args):
    pr = pull(pull_number(args.number))
    jobs = jobs_of(pr)
    need = needed(pr, jobs)
    verdict = decide(pr, jobs, need, is_behind(pr))
    report(pr, jobs, need, verdict)
    return 0


def unanswered_merge(number):
    print(f"#{number}: the forge did not answer the merge within {MERGE_SECS} s, and it may still land; just pr status {number}")
    return 1


def merge_main(number, timeout=MERGE_SECS):
    """The forge's refusal to merge main into the pull request, or None once it did."""
    answer = fgj_api("POST", f"repos/{repo()}/pulls/{number}/update?style=merge", timeout=timeout)
    return answer.get("message") if answer else None


def update_refusal(pr, jobs):
    """Why `just pr update` refuses: main moving is no reason to rerun a gate, since the queue's candidate tests the PR merged
    with main. A conflict, or a red lane main may have fixed, is. Incident: nine clean updates in three days (#2951)."""
    if pr.get("mergeable") is False or failed_jobs(jobs):
        return None
    return (f"#{pr['number']} merges cleanly with main and no gate lane is red, so an update would only rerun its gate: "
            f"just pr merge {pr['number']} queues it, and the candidate tests it merged with main")


def cmd_update_asked(args):
    """`just pr update`: the person's verb, which refuses an update that only reruns the gate."""
    pr = pull(pull_number(args.number))
    if why := update_refusal(pr, jobs_of(pr)):
        print(why)
        return 1
    return cmd_update(argparse.Namespace(number=pr["number"]))


def cmd_update(args):
    number = pull_number(args.number)
    try:
        refused = merge_main(number)
    except subprocess.TimeoutExpired:
        print(f"#{number}: the forge did not answer the update within {MERGE_SECS} s, and it may still land; just pr status {number}")
        return 1
    if refused:
        print(refused)
        return 1
    print(f"#{number} brought up to date with main; the gate reruns")
    return 0


def rerun_waits(pr, timeout=FORGE_SECS):
    """The gate's jobs still waiting on this head. The review job is left out: a round runs for hours."""
    jobs = jobs_of(pr, timeout)
    return [job for job in (*required(timeout), UNREAD) if jobs.get(job) == "pending"]


# Invariant: the queue reruns a re-pointed child inside its 10-minute job, so a rerun's reads and reopens get a
# quarter of FORGE_SECS; the close alone gets FORGE_SECS, since a close landing late leaves the PR closed.
RERUN_SECS = FORGE_SECS // 4


def fgj_pr(verb, number, secs):
    """(exit, words) of `fgj pr <verb>`: 0 once done, a refusal's code and words, None when it did not answer in `secs`."""
    try:
        out = forge.fgj(("fgj", "pr", verb, *scope(), str(number)), timeout=secs)
    except subprocess.TimeoutExpired:
        return None, f"no answer within {secs} s"
    return out.returncode, (out.stderr or out.stdout).strip()[-200:]


def pull_state(number):
    """(state, the forge's words): None when the read failed or did not answer, which is no state at all."""
    try:
        return pull(number, RERUN_SECS).get("state"), ""
    except (SystemExit, subprocess.TimeoutExpired) as err:
        return None, str(err)


def cmd_rerun(args):
    number = pull_number(args.number)
    try:
        # Incident: a second reopen on #1887 cancelled the run still waiting and wrote failure on every context.
        waiting = rerun_waits(pull(number, RERUN_SECS), RERUN_SECS)
    except subprocess.TimeoutExpired as err:
        print(f"#{number}: a read before the close did not answer within {err.timeout} s, so nothing reran")
        return 1
    if waiting:
        print(f"#{number}: a run is already waiting on {', '.join(waiting)}; a reopen would cancel it")
        return 1
    code, said = fgj_pr("close", number, FORGE_SECS)
    state = "closed" if code == 0 else pull_state(number)[0]
    if code and state == "open":
        print(f"#{number}: the close was refused (`{said}`) and the PR is still open, so nothing reran")
        return 1
    # Invariant: a close that did not answer may still land, so the PR is read every few seconds for half of
    # FORGE_SECS more before the rerun decides it never closed.
    until = time.monotonic() + FORGE_SECS // 2
    while code is None and state != "closed" and time.monotonic() < until:
        time.sleep(3)
        state = pull_state(number)[0]
    if state != "closed":
        fgj_pr("reopen", number, RERUN_SECS)
        print(f"#{number}: its close answered `{said}` and it did not read closed, so the gate may not have rerun, and a close "
              f"landing later leaves it CLOSED; just pr status {number}")
        return 1
    time.sleep(2)
    # Invariant: a rerun never leaves the PR closed, and reopens again only after a read says closed: a reopen
    # whose answer was lost may have landed, and a second one cancels the run it started.
    why = ""
    for _ in range(3):
        if state == "closed":
            why = fgj_pr("reopen", number, RERUN_SECS)[1]
        state, read = pull_state(number)
        if state == "open":
            print(f"#{number} closed and reopened; the gate reruns")
            return 0
        time.sleep(2)
    print(f"#{number} may be left CLOSED: three reopens did not read open ({why or read or state}); fgj pr reopen {number}")
    return 1

def cmd_retry(args):
    import runner_retry

    return runner_retry.cmd_retry(args)


def queue_mode():
    """The queue's switch as the tick reads it: the forge's repository variable, and the environment only
    when that read fails, because a workflow exports the variable to the tick and a shell has nothing."""
    answer = forge.answered(fgj_api, "GET", f"repos/{repo()}/actions/variables/MERGE_QUEUE", timeout=FORGE_SECS)
    mode = answer.get("data") if isinstance(answer, dict) else None
    if mode in ("off", "shadow", "on"):
        return mode
    why = answer.get("message") if isinstance(answer, dict) else "no answer"
    told = os.environ.get("MERGE_QUEUE")
    if not told:
        # Invariant: an unread switch is never "off": that would merge past a queue that may be on.
        raise forge.Unanswered(f"merge: the forge did not say whether the queue is on ({why}), and no MERGE_QUEUE is set here, "
                               "so nothing merges")
    print(f"merge: the forge did not read MERGE_QUEUE ({why}), so the environment says {told}")
    return told


def cmd_merge(args):
    import pr_queue, pr_review

    number = pull_number(args.number)
    if getattr(args, "now", False):
        return pr_queue.cmd_merge_now(number)
    mode = queue_mode()
    deadline = time.monotonic() + args.timeout * 60
    while True:
        pr = pull(number)
        jobs = jobs_of(pr)
        need = needed(pr, jobs)
        verdict = decide(pr, jobs, need, is_behind(pr))
        if verdict == "behind" and pr.get("mergeable") is not False and mode != "on":
            # Invariant: main's rule no longer blocks an outdated branch, so a clean behind PR merges as it stands.
            verdict = decide(pr, jobs, need, False)
        if verdict == "merged":
            print(f"#{number} merged")
            return 0
        if verdict == "behind":
            if pr.get("mergeable") is False:
                print(f"#{number} conflicts with main; updating to surface it")
                if cmd_update(argparse.Namespace(number=number)):
                    print(f"merge: stopped — the forge refused to update #{number}; merge origin/main by hand")
                    return 1
            else:
                print(f"#{number} is behind main without a conflict; queueing it")
                return pr_queue.cmd_queue(argparse.Namespace(number=number), mode)
        elif verdict == "green":
            if errs := pr_review.unreviewed(number, pr):
                for err in errs:
                    print(f"  {err}")
                print(f"merge: refused — #{number} needs a review round clean on its head")
                return 1
            # The head the gates were read on: the forge refuses a head that moved since.
            try:
                answer = fgj_api("POST", f"repos/{repo()}/pulls/{number}/merge", {"Do": "merge", "head_commit_id": pr["head"]["sha"]},
                                 timeout=MERGE_SECS)
            except subprocess.TimeoutExpired:
                return unanswered_merge(number)
            if answer and answer.get("message"):
                print(f"merge refused: {answer['message']}")
                if "behind" not in answer["message"]:
                    return 1
                if mode != "on":
                    # Incident: with main's rule back on, this POST was re-posted every POLL until the
                    # deadline, so the verb never reached the update that could resolve the refusal.
                    print(f"merge: the forge wants #{number} up to date first; updating it")
                    return cmd_update(argparse.Namespace(number=number))
        elif verdict.startswith("failed:") or verdict in ("closed", "draft"):
            if args.wait and verdict.startswith("failed:") and verdict != "failed:title" and cmd_retry(argparse.Namespace(number=str(number))) == 0:
                time.sleep(POLL)
                continue
            report(pr, jobs, need, verdict)
            return 1
        elif not args.wait:
            report(pr, jobs, need, verdict)
            return 2
        if time.monotonic() > deadline:
            print(f"#{number}: gave up after {args.timeout} minutes")
            return 2
        time.sleep(POLL)


def refresh_from_main():
    """Merge origin/main in when it conflicts, letting the baseline driver take the conflicts it owns, then re-measure.
    A clean merge is left out: its push reruns every lane, and the queue's candidate tests the branch merged anyway."""
    # Incident: a merge into a checkout holding a person's uncommitted edits mixed them into a conflict.
    why = checkout_guard.refusal(ROOT, "forge_pr")
    if why:
        print(f"land: {why}")
        return 1
    git("fetch", "--no-tags", "origin", "main", check=True)
    git("config", "merge.baseline.driver", f"{sys.executable} scripts/merge_baseline.py %O %A %B", check=True)
    if gitrun.run(("git", "-C", str(ROOT), "merge-base", "--is-ancestor", "origin/main", "HEAD"), timeout=GIT_SECS).returncode == 0:
        print("land: up to date with origin/main")
        return 0
    # Exit 1 is git's "conflicts"; any other answer falls through to the merge, which says what went wrong.
    clean = gitrun.run(("git", "-C", str(ROOT), "merge-tree", "--write-tree", "--quiet", "origin/main", "HEAD"), timeout=GIT_SECS)
    if clean.returncode == 0:
        print("land: main moved but merges cleanly, so the branch stays as pushed; the queue's candidate tests it merged with main")
        return 0
    merged = gitrun.run(("git", "-C", str(ROOT), "merge", "--no-edit", "origin/main"), text=True, timeout=GIT_SECS)
    if merged.returncode != 0:
        # The merge already failed and says so below; the list is what a person resolves, empty when unread.
        left = git("diff", "--name-only", "--diff-filter=U", quiet=True)
        print("land: origin/main merged with conflicts a person resolves:")
        for path in left.splitlines():
            print(f"  {path}")
        return 1
    print("land: merged origin/main")
    return 0


def cmd_land(args):
    if refresh_from_main():
        return 1
    cmd_ratchet(argparse.Namespace(topic=args.title))
    code = cmd_open(args)
    if code:
        return code
    # A PR lands through its review rounds: until two are clean on its head it stays a draft.
    args.number = None
    if cmd_ready(args):
        return 1
    args.wait = True
    return cmd_merge(args)


def selfcheck():
    # Incident: FIXER_STOPS, set by the fixer's job, reached a selfcheck there (2026-12-03): every name the bots' jobs set
    # but a secret is one forge.sealed clears, except the build's own tuning.
    texts = [(ROOT / f".forgejo/workflows/{job}.yml").read_text() for job in ("autofix", "review", "queue")]
    set_ = {name for text in texts for name in re.findall(r"^\s+([A-Z][A-Z0-9_]*): (?!\$\{\{ secrets\.)", text, re.M)
            + re.findall(r'echo "([A-Z][A-Z0-9_]*)=[^"]*" >> "\$GITHUB_ENV"', text)}
    assert not (loose := set_ - set(forge.SWITCHES) - {"CARGO_BUILD_JOBS"}), f"the bots' jobs set {sorted(loose)}, which no seal clears"
    # The bots' budgets read the workflows' own limit; a workflow that loses it fails here, not mid-run.
    assert job_secs("review") > 0 and job_secs("autofix") > 0
    try:
        job_secs("does-not-exist")
        raise AssertionError("a missing workflow read as a limit")
    except FileNotFoundError:
        pass
    # The listing pages: 102 open pulls are three pages, and a reader of page one never sees the oldest.
    served = [{"number": n, "head": {"ref": f"b{n}"}} for n in range(102)]

    def listing(method, path, payload=None, timeout=None):
        if "pulls?state=open" not in path:
            return {"message": "not this one"}
        page = int(re.search(r"page=(\d+)", path).group(1))
        return served[(page - 1) * 50:page * 50]

    real = globals()["fgj_api"], globals()["repo"]
    globals()["fgj_api"], globals()["repo"] = listing, lambda: "o/r"
    try:
        assert [pr["number"] for pr in open_pulls()] == list(range(102)), "the open listing skipped a page's worth"
        assert pull_for_branch("b101")["number"] == 101, "a pull request past the first page is not found by branch"
    finally:
        globals()["fgj_api"], globals()["repo"] = real
    globals()["fgj_api"] = lambda *a, **k: {"message": "no token"}
    try:
        assert open_pulls()["message"] == "no token", "an error object read as a page"
    finally:
        globals()["fgj_api"] = real[0]
    # A page after the first answering with an error object is returned, never spliced into the list.
    globals()["fgj_api"] = lambda m, path, payload=None, timeout=None: served[:50] if path.endswith("page=1") else {"message": "no token"}
    try:
        late = open_pulls()
        assert not isinstance(late, list) and late["message"] == "no token", f"a later page's error object read as {late[50:]!r}"
    finally:
        globals()["fgj_api"] = real[0]
    for gone, where in ((lambda *a, **k: None, "first"), (lambda m, path, payload=None, timeout=None: served[:50] if path.endswith("page=1") else None, "later")):
        globals()["fgj_api"] = gone
        try:
            assert open_pulls() is None, f"a 404 on the {where} page read as a listing"
        finally:
            globals()["fgj_api"] = real[0]
    globals()["fgj_api"] = lambda *a, **k: served[:50]
    try:
        assert len(open_pulls()) == 50, "a forge that ignores `page` served its first page forever"
    finally:
        globals()["fgj_api"] = real[0]
    assert repo_of("ssh://git@forge.example.invalid:2222/apex/yi.git") == "apex/yi"
    assert repo_of("https://git.example.invalid/apex/yi") == "apex/yi"
    assert repo_of("git@github.com:jackmaxwil/yi.git") == "jackmaxwil/yi"
    assert required_jobs(["review / review (pull_request_target)"]) == ["review"], "the review job runs on the target event"
    assert required_jobs(["pr / gate (test) (pull_request)", "pr / title (pull_request)"]) == [
        "gate (test)", "title",
    ]
    jobs = {"title": "success", "gate (test)": "success"}
    need = ["gate (test)", "title"]
    open_pr = {"state": "open", "merged": False}
    assert decide({"merged": True}, {}, need, False) == "merged"
    assert decide(open_pr, jobs, need, True) == "behind", "behind is judged before the jobs"
    assert decide(open_pr, jobs, need, False) == "green"
    assert decide(open_pr, {"title": "success"}, need, False) == "pending"
    assert decide(open_pr, {"title": "failure", "gate (test)": "failure"}, need, False) == "failed:title"
    assert decide(open_pr, {"title": "success", "gate (test)": "failure"}, need, False) == "failed:gate (test)"
    assert decide({"state": "closed", "merged": False}, {}, need, False) == "closed"
    draft = dict(open_pr, title=DRAFT + "Keep the gate")
    assert decide(draft, jobs, need, False) == "draft", "a green draft is still a draft"
    assert decide(draft, {"title": "success", "gate (test)": "failure"}, need, False) == "failed:gate (test)", "a red job outranks the draft"
    assert decide(dict(open_pr, title="Keep the WIP: marker out"), jobs, need, False) == "green"
    short = ratchet_subject(["test LOC 1 -> 2"], "the rail")
    assert short == "Ratchet: test LOC 1 -> 2 for the rail", short
    long = ratchet_subject(["test LOC 36636 -> 36696", "tui crate 10922 -> 10984", "request budget total 100 -> 120"], "the console pane and its avatars")
    assert len(long) <= SUBJECT_LIMIT and long.startswith("Ratchet: test LOC"), long
    assert ratchet_subject([], "x") == "Ratchet: baselines"
    assert changed_crates("crates/tools/src/document.rs\ncrates/cli/build.rs\ncrates/tools/tests/read.rs\ndocs/FORGE.md\ncrates/README.md\n") == ["yi-cli", "yi-tools"]
    assert linux_clippy_command(["yi-cli", "yi-tools"]) == [
        "cargo", "clippy", "-p", "yi-cli", "-p", "yi-tools", "--all-targets", "--target", LINUX_TARGET, "--", "-D", "warnings",
    ]
    assert linux_clippy_command([])[:4] == ["cargo", "clippy", "--workspace", "--all-targets"]
    assert linux_clippy_command([], no_tui=True)[:5] == ["cargo", "clippy", "-p", "yi-cli", "--no-default-features"]
    counted = "<!-- prefilled -->\n\n## Summary\n\nprefill\n\n## Files edited\n\nprefill files\n"
    kept = dedupe_counted("## Summary\n\nmine\n", counted)
    assert "mine" not in kept and "prefill files" in kept and kept.count("## Summary") == 0, kept
    kept = dedupe_counted("## summary\n\nmine\n", counted)
    assert "## Summary" not in kept, "the heading match is case-insensitive"
    assert dedupe_counted("", counted) == counted.split("\n", 2)[2].strip(), "no author prose keeps every section"
    assert "<!--" not in dedupe_counted("## Summary\n\nmine\n", counted), "the header comment never lands in a section"
    assert dedupe_counted("## Summary\n\na\n\n## Files edited\n\nb\n", counted) == "", "nothing owed, nothing appended"
    # Incident: measure() grew the surface delta and this unpack still took three, so
    # `just pr open`, `pr check` and `land` died on a ValueError before asking anything.
    def fake_measure(measured):
        """Replaces check_pr_metadata.measure with one returning `measured`; returns (the saved measure, the body with every REQUIRED section)."""
        saved = gate.measure
        gate.measure = lambda: (measured, None)
        return saved, "".join(f"## {title}\n\nwords\n\n" for title in gate.REQUIRED)


    real_repo = globals()["repo"]
    real_measure, filled = fake_measure(([], [], 0, ([], ["tool:bash"])))
    globals()["repo"] = lambda: "apex/yi"
    try:
        errs = check_problems("Lock the tool surface", filled)
        drafted = check_problems(DRAFT + "Lock the tool surface", "## Summary\n\nwords\n")
    finally:
        gate.measure, globals()["repo"] = real_measure, real_repo
    assert len(errs) == 1 and "## Claims ledger" in errs[0] and "tool:bash" in errs[0], errs
    assert not [e for e in drafted if e.startswith("title:")], "a draft title passes the title rule"
    assert any("no `## Why needed`" in e for e in drafted), "`just pr open` runs the template check"
    import contextlib, io, types
    import pr_review

    real_fgj, real_pull, real_git = globals()["fgj_api"], globals()["pull"], pr_review.forge_pr.git
    real_rounds = pr_review.comments, pr_review.authors
    # Incident: the ready case fetched the PR from the real forge, and only the runner, holding no credential, said so.
    pr_review.forge_pr.git = lambda *a, **k: "" if a[0] == "fetch" else real_git(*a, **k)
    globals()["pull"] = lambda n: {"number": n, "title": DRAFT + "Keep the gate", "head": {"sha": "abc1234"}, "base": {"ref": "main"}}
    globals()["fgj_api"] = lambda method, path, payload=None, timeout=None: {"message": "edits are forbidden"}
    clean = [{"id": n, "user": {"login": "jack"}, "body": f"<!-- yi-round {n} -->\n<!-- yi-round-meta pr=7 sha=abc1234 verdict=clean -->\n"} for n in (1, 2)]
    pr_review.authors = lambda: {"jack"}
    try:
        pr_review.comments = lambda repo, number: []
        with contextlib.redirect_stdout(io.StringIO()) as said:
            unread = cmd_ready(argparse.Namespace(number=7))
        pr_review.comments = lambda repo, number: clean
        with contextlib.redirect_stdout(io.StringIO()) as patched:
            stopped = cmd_ready(argparse.Namespace(number=7))
    finally:
        globals()["fgj_api"], globals()["pull"], pr_review.forge_pr.git = real_fgj, real_pull, real_git
        pr_review.comments, pr_review.authors = real_rounds
    assert unread == 1 and "refused" in said.getvalue(), "a draft with no rounds is not readied"
    assert stopped == 1 and "not readied" in patched.getvalue(), "a refused title PATCH stops the ready verb"
    def stub(**names):
        """Stand in for this module's names and for the review's `unreviewed`, which the merge verb asks."""
        pr_review.unreviewed = names.pop("unreviewed", pr_review.unreviewed)
        globals().update(names)
    fakes = {**{name: globals()[name] for name in ("pull", "jobs_of", "required", "is_behind", "decide", "fgj_api")}, "unreviewed": pr_review.unreviewed}
    def forge_variable(mode, sink=None, merge=None):
        """A forge whose MERGE_QUEUE answers `mode` (None: the token may not read it); other calls land in `sink`."""
        def forge(method, path, payload=None, timeout=None):
            if "actions/variables" in path:
                return {"message": "403 the token may not read variables"} if mode is None else {"name": "MERGE_QUEUE", "data": mode}
            if sink is not None:
                sink.append(path)
            return (merge or {}) if path.endswith("/merge") else {}
        return forge

    posted = []
    stub(pull=lambda n: {"number": n, "title": "Keep the gate", "head": {"sha": "abc1234"}, "base": {"ref": "main"}},
                     jobs_of=lambda pr: {}, required=lambda: [], is_behind=lambda pr: False, decide=lambda *a: "green",
                     unreviewed=lambda n, pr: ["0 review round(s); a PR needs one"],
                     fgj_api=forge_variable("off", posted))
    try:
        with contextlib.redirect_stdout(io.StringIO()) as merging:
            held = cmd_merge(argparse.Namespace(number=7, timeout=1, wait=False))
    finally:
        stub(**fakes)
    assert held == 1 and not posted and "needs a review round" in merging.getvalue(), "a green PR without rounds is not merged"
    stub(pull=lambda n: {"number": n, "title": "Keep the gate", "mergeable": False,
                                     "head": {"sha": "abc1234"}, "base": {"ref": "main"}},
                     jobs_of=lambda pr: {}, required=lambda: [], is_behind=lambda pr: True, decide=lambda *a: "behind",
                     fgj_api=lambda method, path, payload=None, timeout=None: {"message": "merge conflict"})
    try:
        with contextlib.redirect_stdout(io.StringIO()) as conflicted, __import__("unittest.mock").mock.patch.dict(__import__("os").environ, {"MERGE_QUEUE": "off"}):
            refused = cmd_merge(argparse.Namespace(number=7, timeout=0, wait=True))
    finally:
        stub(**fakes)
    assert refused == 1 and "refused to update" in conflicted.getvalue(), "a refused update stops the merge loop"
    import os, pr_queue
    from unittest import mock

    # The switch is the forge's repository variable: queue.yml exports it to the tick, and a shell has nothing.
    stub(fgj_api=forge_variable("on"))
    try:
        with mock.patch.dict(os.environ, {"MERGE_QUEUE": "off"}), contextlib.redirect_stdout(io.StringIO()):
            told = queue_mode()
    finally:
        stub(**fakes)
    assert told == "on", f"the queue's switch was read from the shell while the forge said on: {told}"
    stub(fgj_api=forge_variable(None))
    try:
        with mock.patch.dict(os.environ, {"MERGE_QUEUE": "shadow"}), contextlib.redirect_stdout(io.StringIO()) as unread:
            told = queue_mode()
    finally:
        stub(**fakes)
    assert told == "shadow" and "403 the token may not read variables" in unread.getvalue() and "shadow" in unread.getvalue(), (
        f"a forge that cannot answer MERGE_QUEUE fell back without saying which it used: {told}, {unread.getvalue()!r}")
    # A switch nothing names is never "off": unread with no environment, the merge says so and lands nothing.
    def slow(method, path, payload=None, timeout=None):
        raise subprocess.TimeoutExpired("fgj", timeout)
    for unread_forge in (forge_variable(None), slow):
        stub(fgj_api=unread_forge)
        try:
            with mock.patch.dict(os.environ, {"MERGE_QUEUE": ""}), contextlib.redirect_stdout(io.StringIO()):
                told = queue_mode()
        except forge.Unanswered as err:
            told = str(err)
        finally:
            stub(**fakes)
        assert "did not say whether the queue is on" in told, f"an unread queue switch with no environment read as {told!r}"
    merges = []
    def timed_out(method, path, payload=None, timeout=None):
        if path.endswith("/merge") or "/update" in path:
            merges.append(timeout)
            raise subprocess.TimeoutExpired("fgj", timeout)
        return forge_variable("off")(method, path, payload, timeout)
    stub(pull=lambda n: {"number": n, "title": "Keep the gate", "head": {"sha": "abc1234"}, "base": {"ref": "main"}},
                     jobs_of=lambda pr: {}, required=lambda: [], is_behind=lambda pr: False, decide=lambda *a: "green",
                     unreviewed=lambda n, pr: [], fgj_api=timed_out)
    try:
        with contextlib.redirect_stdout(io.StringIO()) as slow_merge:
            got = cmd_merge(argparse.Namespace(number=7, timeout=0, wait=False)), cmd_update(argparse.Namespace(number=7))
    finally:
        stub(**fakes)
    assert got == (1, 1) and merges == [GIT_SECS] * 2 and "merge refused" not in slow_merge.getvalue() \
        and slow_merge.getvalue().count("may still land; just pr status 7") == 2, \
        f"a merge and an update that did not answer said {slow_merge.getvalue()!r} with limits {merges}, exits {got}"
    stub(fgj_api=slow)
    try:
        issue_reader("GET", "repos/o/r/issues/5")
        read = "an answer"
    except forge.Unanswered as err:
        read = str(err)
    finally:
        stub(**fakes)
    assert "did not answer" in read, f"an issue read that did not answer read as {read}"

    behind = {"number": 7, "title": "Keep the gate", "mergeable": True, "head": {"sha": "abc1234"}, "base": {"ref": "main"}}
    queued = []
    stub(pull=lambda n: behind, jobs_of=lambda pr: {}, required=lambda: [], is_behind=lambda pr: True,
                     decide=lambda pr, jobs, need, is_behind: "behind" if is_behind else "green", unreviewed=lambda n, pr: [],
                     fgj_api=forge_variable("on", queued))
    try:
        with mock.patch.dict(os.environ, {"MERGE_QUEUE": "off"}), \
                mock.patch.object(pr_queue, "cmd_queue", lambda args, mode: queued.append((args.number, mode)) or 0), \
                contextlib.redirect_stdout(io.StringIO()):
            clean = cmd_merge(argparse.Namespace(number=7, timeout=0, wait=False))
    finally:
        stub(**fakes)
    assert clean == 0 and queued == [(7, "on")], (
        f"a behind, clean PR did not reach the queue the forge says is on: exit={clean}, calls={queued}")
    merged = []
    stub(pull=lambda n: {"number": n, "title": "Keep the gate", "mergeable": True, "merged": bool(merged),
                                     "state": "open", "head": {"sha": "abc1234"}, "base": {"ref": "main"}},
                     jobs_of=lambda pr: {}, required=lambda: [], is_behind=lambda pr: True, unreviewed=lambda n, pr: [],
                     decide=lambda pr, jobs, need, behind: "merged" if pr["merged"] else "behind" if behind else "green",
                     fgj_api=forge_variable("off", merged))
    try:
        with mock.patch.dict(os.environ, {"MERGE_QUEUE": "on"}), contextlib.redirect_stdout(io.StringIO()):
            cmd_merge(argparse.Namespace(number=7, timeout=0, wait=False))
    finally:
        stub(**fakes)
    assert merged and merged[-1].endswith("pulls/7/merge"), (
        f"a behind, clean PR was queued for a forge whose variable is off: {merged}")
    updated = []
    stub(pull=lambda n: {"number": n, "title": "Keep the gate", "mergeable": True, "merged": False,
                                     "state": "open", "head": {"sha": "abc1234"}, "base": {"ref": "main"}},
                     jobs_of=lambda pr: {}, required=lambda: [], is_behind=lambda pr: False,
                     decide=lambda pr, jobs, need, behind: "green", unreviewed=lambda n, pr: [],
                     fgj_api=forge_variable("off", updated, merge={"message": "This branch is behind main; the merge was refused"}))
    try:
        with mock.patch.dict(os.environ, {"MERGE_QUEUE": "off"}), contextlib.redirect_stdout(io.StringIO()):
            code = cmd_merge(argparse.Namespace(number=7, timeout=0, wait=True))
    finally:
        stub(**fakes)
    assert code == 0 and [path.rsplit("/pulls/7/", 1)[-1] for path in updated] == ["merge", "update?style=merge"], (
        f"a green merge the forge refused as out of date never reached the update: exit={code}, calls={updated}")

    def merge_on_fake_forge(protected, statuses):
        """cmd_merge for #7 against a forge whose rule lists `protected` and whose head `abc1234` ran
        `statuses`: (exit code, the bodies posted to /merge)."""
        posts = []

        def forge(method, path, payload=None, timeout=None):
            if path.endswith("/merge"):
                posts.append(payload)
                return {}
            if path.endswith("/branch_protections"):
                return [{"branch_name": "main", "status_check_contexts": protected}]
            if path.endswith("/commits/abc1234/status"):
                return {"statuses": [{"context": f"pr / {job} (pull_request)", "status": status} for job, status in statuses.items()]}
            return {"number": 7, "title": "Keep the gate", "state": "closed" if posts else "open", "merged": bool(posts),
                    "head": {"sha": "abc1234", "ref": "x"}, "base": {"ref": "main"}}

        saved = {**{name: globals()[name] for name in ("fgj_api", "repo", "is_behind", "POLL")}, "unreviewed": pr_review.unreviewed}
        stub(fgj_api=forge, repo=lambda: "apex/yi", is_behind=lambda pr: False,
                         unreviewed=lambda n, pr: [], POLL=0)
        try:
            with contextlib.redirect_stdout(io.StringIO()), __import__("unittest.mock").mock.patch.dict(__import__("os").environ, {"MERGE_QUEUE": "off"}):
                code = cmd_merge(argparse.Namespace(number=7, timeout=1, wait=False))
        finally:
            stub(**saved)
        return code, posts

    green = {**dict.fromkeys(GATE_LANES, "success"), "title": "success"}
    listed = ["pr / title (pull_request)"]
    code, posts = merge_on_fake_forge(listed, green)
    assert code == 0 and posts == [{"Do": "merge", "head_commit_id": "abc1234"}], ("the merge names the head the gates ran on", posts)
    code, posts = merge_on_fake_forge(listed, dict(green, **{"gate (test)": "failure"}))
    assert code == 1 and not posts, "a red gate (test) on the head is not merged even when the rule does not list it"
    code, posts = merge_on_fake_forge(listed, dict(green, **{"gate (desktop)": "failure"}))
    assert code == 1 and not posts, "a red gate (desktop) on the head is not merged: the forge is where the app is built"
    before = {job: s for job, s in green.items() if job != "gate (desktop)"}
    code, posts = merge_on_fake_forge(listed, before)
    assert code == 0 and len(posts) == 1, "a head pushed before the desktop lane existed waits on a lane that never runs"
    code, posts = merge_on_fake_forge(listed, {job: s for job, s in green.items() if job != "gate (lint)"})
    assert code == 2 and not posts, "a gate that has not run on the head is not merged"
    assert "0 review round(s)" in said.getvalue(), "ready says what the rounds still owe"
    assert required_jobs(["pr / gate (test) (push)", "bench-smoke / smoke (pull_request)"]) == ["gate (test)", "smoke"]
    # The real order on f84b43871: failure, then the reopen's pending, while no runner has claimed a job.
    head_status = {"statuses": [{"context": "pr / gate (test) (pull_request)", "status": "pending"},
                           {"context": "pr / gate (lint) (pull_request)", "status": "error"},
                           {"context": "review / review (pull_request_target)", "status": "pending"}]}
    saved_forge = globals()["fgj_api"], globals()["repo"], globals()["pull"], subprocess.run
    closed = []
    globals().update(fgj_api=lambda *a, **k: head_status, repo=lambda: "o/r", pull=lambda n, timeout=None: {"number": n, "state": state, "head": {"sha": "abc1234"}})
    state = "open"
    subprocess.run = lambda cmd, **kw: closed.append(cmd) or subprocess.CompletedProcess(cmd, 0, "", "")
    try:
        seen = jobs_of({"head": {"sha": "abc1234"}})
        assert seen.get("gate (test)") == "pending" and seen.get("gate (lint)") == "failure", ("a waiting run read as its old failure", seen)
        with contextlib.redirect_stdout(io.StringIO()):
            assert cmd_rerun(argparse.Namespace(number=7)) == 1 and not closed, "a second reopen cancels the waiting run"
            served, head_status = head_status, {"message": "forbidden"}
            assert cmd_rerun(argparse.Namespace(number=7)) == 1 and not closed, "an unreadable status lets a reopen cancel a waiting run"
            head_status = served
            head_status["statuses"][0] = {"context": "pr / gate (test) (pull_request)", "status": "failure"}
            real_sleep, time.sleep = time.sleep, lambda s: None
            try:
                assert cmd_rerun(argparse.Namespace(number=7)) == 0 and len(closed) == 2, "a pending review holds a rerun back"
                state = "closed"
                assert cmd_rerun(argparse.Namespace(number=7)) == 1 and len(closed) == 6, "a refused reopen was reported as a rerun"
                state = "open"
            finally:
                time.sleep = real_sleep
    finally:
        subprocess.run = saved_forge[3]
        globals().update(fgj_api=saved_forge[0], repo=saved_forge[1], pull=saved_forge[2])
    # An error object from a token without admin rights, and a rule naming the review job.
    for answer, want in (({"message": "forbidden"}, ["title"]), (None, ["title"]),
                         ([{"branch_name": "main", "status_check_contexts": ["pr / title (pull_request)", "review / review (pull_request_target)"]}], ["title"])):
        globals().update(fgj_api=lambda *a, **k: answer, repo=lambda: "o/r")
        try:
            assert required() == [*GATE_LANES, *want], ("required()", answer, required())
            assert "gate (desktop)" in required(), "a merge does not wait on the desktop lane"
        finally:
            globals().update(fgj_api=saved_forge[0], repo=saved_forge[1])
    # The box job is waited on where it ran, and where the pull request's own paths start it and it never did.
    passed, real_bots = {**dict.fromkeys(GATE_LANES, "success"), "title": "success"}, bots
    globals().update(fgj_api=lambda *a, **k: None, repo=lambda: "o/r")
    try:
        for touched, jobs, waits in ((False, passed, False), (False, {**passed, BOX: "pending"}, True), (True, passed, True), (True, {**passed, BOX: "success"}, True)):
            globals()["bots"] = lambda number, among=None: touched and among == BOX_PATHS
            need = needed({"number": 7}, jobs)
            assert (BOX in need) == waits and need.count(BOX) <= 1, ("needed()", touched, jobs.get(BOX), need)
            green = decide({"state": "open", "title": "t"}, jobs, need, False) == "green"
            assert green == (not waits or jobs.get(BOX) == "success"), ("a merge's verdict with the box job", touched, jobs.get(BOX))
    finally:
        globals()["bots"] = real_bots
        globals().update(fgj_api=saved_forge[0], repo=saved_forge[1])
    real_measure, _ = fake_measure(([], [], 0, ([], [])))
    with tempfile.NamedTemporaryFile(
        "w", prefix="forge_pr_selfcheck_body-", suffix=".md", delete=False
    ) as handle:
        handle.write("## Summary\n\nwords\n")
    body_file = pathlib.Path(handle.name)
    globals()["pull"] = lambda n: {"number": n, "title": "Keep the gate"}
    try:
        with contextlib.redirect_stdout(io.StringIO()) as seen:
            stopped = cmd_edit(argparse.Namespace(number=7, title=None, body=str(body_file)))
    finally:
        gate.measure = real_measure
        globals()["pull"] = real_pull
        body_file.unlink()
    assert stopped == 1, "an incomplete body is refused by edit"
    globals()["fgj_api"] = lambda method, path, payload=None, timeout=None: {"message": "pull request is closed"}
    try:
        with contextlib.redirect_stdout(io.StringIO()):
            stopped = cmd_edit(argparse.Namespace(number=7, title="Keep the gate", body=None))
    finally:
        globals()["fgj_api"] = real_fgj
    assert stopped == 1, "a refused PATCH is not reported as an edit"
    assert any("no `## Why needed`" in line for line in seen.getvalue().splitlines()), seen.getvalue()
    gate.measure = lambda: (([], [], 200, ([], [])), None)
    prefill = "## UI changes\n\nNone.\n"
    unlisted = "".join(f"## {title}\n\nwords\n\n" for title in gate.REQUIRED if title != "UI changes")
    with tempfile.NamedTemporaryFile(
        "w", prefix="forge_pr_selfcheck_check-", suffix=".md", delete=False
    ) as handle:
        handle.write(unlisted)
    body_file = pathlib.Path(handle.name)
    issue_ok, judged, real_check, real_run = gate.issue_problems, [], check_problems, subprocess.run
    gate.issue_problems = lambda *a: []
    globals()["check_problems"] = lambda title, body: judged.append(body) or real_check(title, body)
    subprocess.run = lambda cmd, *a, **k: types.SimpleNamespace(stdout=prefill) if "pr_body.py" in str(cmd) else real_run(cmd, *a, **k)
    try:
        for closes, want in (([1], 0), ([], 1)):
            with contextlib.redirect_stdout(io.StringIO()):
                code = cmd_check(argparse.Namespace(number=None, title="Keep the gate", body=str(body_file), closes=closes, refs=[]))
            assert code == want, ("pr check judges the body as pr open composes it", closes, code)
    finally:
        gate.measure, gate.issue_problems, subprocess.run = real_measure, issue_ok, real_run
        globals()["check_problems"] = real_check
        body_file.unlink()
    assert judged[0] == "Closes #1\n\n" + unlisted.strip() + "\n\n" + prefill.strip(), ("pr check judges the body pr open submits", judged[0])
    # Incident: a merge resolution dropped the check verb's flags and every gate stayed green;
    # the parser is built and every wired name resolved here, so neither repeats.
    flags = {}
    try:
        flags = vars(build_parser().parse_args(["pr", "check", "--closes", "1", "--refs", "2"]))
    except SystemExit:
        pass
    assert flags.get("closes") == ["1"] and flags.get("refs") == ["2"], ("pr check takes the flags pr open takes", flags)
    # Incident: review round 1's fixer deleted `def cmd_commit` and every hook stayed green.
    linux_clippy_selfcheck()
    commit_selfcheck()
    import runner_retry
    assert runner_retry.selfcheck() == 0, "runner retry selfcheck"
    land_guard_selfcheck()
    assert not (bad := update_cases() + land_refresh_cases()), bad
    # The refute pass: each rule disabled in turn must fail its case.
    from unittest import mock
    real_run = gitrun.run
    conflicted = lambda cmd, **kw: subprocess.CompletedProcess(cmd, 1) if "merge-tree" in cmd else real_run(cmd, **kw)
    with mock.patch.object(gitrun, "run", conflicted):
        assert land_refresh_cases(), "land passes with its clean-merge skip disabled"
    with mock.patch.object(sys.modules[__name__], "update_refusal", lambda pr, jobs: None):
        assert update_cases(), "pr update passes with its refusal disabled"
    assert not (bad := rerun_cases() + git_failure_cases("forge_pr.git", git) + behind_cases()), bad
    for off in ("timeout", "close-timeout", "close-short", "close", "read"):
        assert rerun_cases(off), f"a rerun with its {off} rule disabled passes every case, so the case refutes nothing"
    assert (spent := rerun_worst()) <= 270, f"a rerun whose every call answers at its limit takes {spent} s, past 270"
    with __import__("unittest.mock").mock.patch.object(sys.modules[__name__], "RERUN_SECS", FORGE_SECS):
        assert rerun_worst() > 270, "a rerun on FORGE_SECS calls still fits 270 s, so the budget case refutes nothing"
    print("ok   forge_pr selfcheck")


def rerun_worst():
    """The seconds a rerun takes when every call answers at its limit: the close unanswered and seen closed only at the
    end of its wait, then every reopen refused."""
    import contextlib, io
    from unittest import mock

    clock, closed_at = [0.0], []

    def run(cmd, **kw):
        clock[0] += kw["timeout"]
        if cmd[2] == "close":
            closed_at.append(clock[0] + FORGE_SECS // 2 + RERUN_SECS)
            raise subprocess.TimeoutExpired(cmd, kw["timeout"])
        return subprocess.CompletedProcess(cmd, 1, "", "HTTP 500")

    def api(method, path, payload=None, timeout=None):
        clock[0] += timeout
        return {"statuses": []} if path.endswith("/status") else [] if path.endswith("branch_protections") else \
            {"number": 7, "state": "closed" if closed_at and clock[0] >= closed_at[0] else "open", "head": {"sha": "abc1234"}}
    module = sys.modules[__name__]
    with mock.patch.object(subprocess, "run", run), mock.patch.object(module, "fgj_api", api), mock.patch.object(module, "repo", lambda: "o/r"), \
            mock.patch.object(time, "sleep", lambda s: clock.__setitem__(0, clock[0] + s)), mock.patch.object(time, "monotonic", lambda: clock[0]), \
            contextlib.redirect_stdout(io.StringIO()) as said:
        cmd_rerun(argparse.Namespace(number=7))
    return clock[0] if "may be left CLOSED" in said.getvalue() else f"not the longest path: {said.getvalue()!r}"

def rerun_cases(off=""):
    """A rerun bounds every forge call, waits out a close that did not answer, and never hides a closed PR."""
    import contextlib, io
    from unittest import mock

    bad, rows = [], [{"context": "pr / gate (test) (pull_request)", "status": "failure"},
                     {"context": "review / review (pull_request_target)", "status": "pending"}]
    # The close: ok; hang, done and answered at its limit; slow, it lands 70 s after it was sent (the third review's
    # probe); after, it lands once the rerun returned (the second review's); lost; refused. Reads: ok, hang after the
    # close, or prehang, the reads before the close.
    for close, reopen, read, code, said, reopened in (
            ("ok", "ok", "ok", 0, "reruns", True), ("hang", "ok", "ok", 0, "reruns", True), ("slow", "ok", "ok", 0, "reruns", True),
            ("after", "ok", "ok", 1, "may not have rerun", True), ("lost", "ok", "ok", 1, "may not have rerun", True),
            ("refused", "ok", "ok", 1, "still open", False), ("hang", "ok", "hang", 1, "may not have rerun", True),
            ("ok", "lost", "ok", 1, "CLOSED", True), ("ok", "refused", "ok", 1, "CLOSED", True), ("ok", "ok", "hang", 1, "CLOSED", True),
            ("ok", "ok", "prehang", 1, "nothing reran", False)):
        acts, state, lands, clock = [], ["open"], [], [0.0]

        def settle():
            if lands and clock[0] >= lands[0]:
                state[0] = "closed"
                lands.clear()

        def run(cmd, **kw):
            if kw.get("timeout") is None:
                raise RuntimeError(f"`{' '.join(cmd[:3])}` ran with no timeout")
            acts.append(cmd[2])
            how = close if cmd[2] == "close" else reopen
            if how in ("ok", "hang"):
                state[0] = "closed" if cmd[2] == "close" else "open"
            if how == "slow":
                lands.append(clock[0] + 70)
            if how in ("hang", "lost", "slow", "after"):
                clock[0] += kw["timeout"]
                settle()
                raise subprocess.TimeoutExpired(cmd, kw["timeout"])
            return subprocess.CompletedProcess(cmd, int(how == "refused"), "", "HTTP 403 forbidden" if how == "refused" else "")

        def api(method, path, payload=None, timeout=None):
            if timeout is None:
                raise RuntimeError(f"{method} {path} read with no timeout")
            if len(acts) + clock[0] > 10 ** 4:
                raise RuntimeError("the rerun kept reading the PR for hours")
            if read == "prehang" and not acts or read == "hang" and acts:
                clock[0] += timeout
                raise subprocess.TimeoutExpired("fgj", timeout)
            settle()
            if path.endswith("/status") or path.endswith("branch_protections"):
                return {"statuses": rows} if path.endswith("/status") else []
            return {"number": 7, "state": state[0], "head": {"sha": "abc1234"}}
        module, out = sys.modules[__name__], io.StringIO()
        refute = {"timeout": mock.patch.object(module, "RERUN_SECS", None),
                  "close-timeout": mock.patch.object(module, "fgj_pr", lambda verb, number, secs, real=fgj_pr: real(verb, number, None if verb == "close" else secs)),
                  "close-short": mock.patch.object(module, "fgj_pr", lambda verb, number, secs, real=fgj_pr: real(verb, number, RERUN_SECS)),
                  "close": mock.patch.object(module, "fgj_pr", lambda verb, number, secs, real=fgj_pr: (0, "") if verb == "close" else real(verb, number, secs)),
                  "read": mock.patch.object(module, "pull_state", lambda number: (pull(number, RERUN_SECS).get("state"), ""))}
        with mock.patch.object(subprocess, "run", run), mock.patch.object(module, "fgj_api", api), mock.patch.object(module, "repo", lambda: "o/r"), \
                mock.patch.object(time, "sleep", lambda s: clock.__setitem__(0, clock[0] + s)), mock.patch.object(time, "monotonic", lambda: clock[0]), \
                refute.get(off, contextlib.nullcontext()), contextlib.redirect_stdout(out):
            try:
                got = cmd_rerun(argparse.Namespace(number=7))
            except (Exception, SystemExit) as err:
                got = f"a raise: {err!r}"
        if close == "after" or lands:
            state[0] = "closed"
        if got != code or said not in out.getvalue() or ("reopen" in acts) != reopened or state[0] == "closed" and "CLOSED" not in out.getvalue() \
                or read == "prehang" and acts or read == "hang" and acts.count("reopen") > 1:
            bad.append(f"close {close}, reopen {reopen}, read {read}: answered {got} saying {out.getvalue().strip()!r} with {acts}, "
                       f"not {code} naming {said!r} {'with' if reopened else 'without'} a reopen; the PR ends {state[0]}")
    return bad


def git_failure_cases(name, call):
    """`call(*args)`, a wrapper running git in ROOT, against a scratch repository: a failure is never its answer."""
    from unittest import mock
    bad = []
    with tempfile.TemporaryDirectory() as tmp, mock.patch.object(sys.modules[__name__], "ROOT", pathlib.Path(tmp)):
        gitrun.run(("git", "init", "-q", tmp), timeout=30)
        path = os.environ.get("PATH", "")
        for why, args, secs, path in (("exit 1", ("config", "--get", "no.such.key"), GIT_SECS, path), ("exit 128", ("rev-parse", "nope"), GIT_SECS, path),
                                      ("a timeout", ("-c", "alias.slow=!sleep 5", "slow"), 0.5, path), ("git missing from PATH", ("status",), GIT_SECS, tmp)):
            with mock.patch.dict(os.environ, {"PATH": path}), mock.patch.object(sys.modules[__name__], "GIT_SECS", secs):
                try:
                    bad.append(f"{name}: {why} read as the answer {call(*args)!r}")
                except (gitrun.Failed, SystemExit, subprocess.TimeoutExpired, OSError):
                    pass
    return bad


def helper_cases(real_bots):
    """The label and alarm calls the fixer, the queue and the heartbeat share: a listing that failed is no labels, a label
    the repository lacks is never sent, and an alarm write the forge refused or did not answer neither raises nor reads as done."""
    import contextlib, io
    from unittest import mock
    bad, calls = [], []

    def forge_(answer):
        def call(method, path, payload=None, timeout=None):
            calls.append((method, path))
            if isinstance(answer, Exception):
                raise answer
            return answer
        return mock.patch.object(sys.modules[__name__], "fgj_api", call)
    with forge_({"message": "database is locked"}):
        try:
            bad.append(f"a label listing that failed read as {label_ids('o/r')}")
        except forge.Unanswered as err:
            bad += [] if "database is locked" in str(err) else [f"a label listing that failed said {err}"]
    calls.clear()
    with forge_({"id": 1}), contextlib.redirect_stdout(io.StringIO()):
        if set_label("o/r", 7, {"autofix": None}, "autofix", True) or calls:
            bad.append(f"a label the forge never made was sent as {calls}")
    # A label write is moved only when the forge confirmed it; a refusal, a silence and a failed listing are falsy, said, and never raise.
    for answer, ids, words in (({"message": "database is locked"}, {"queue": 1}, "refused: database is locked"),
                               (subprocess.TimeoutExpired("fgj", 60), {"queue": 1}, "unanswered within 60 s"),
                               ({"message": "database is locked"}, None, "refused: the forge did not list the labels: database is locked"),
                               (subprocess.TimeoutExpired("fgj", 60), None, "unanswered: the labels were not listed within 60 s"), ([], {"queue": 1}, "")):
        with forge_(answer), contextlib.redirect_stdout(io.StringIO()) as said:
            try:
                moved = set_label("o/r", 7, ids, "queue", False)
            except Exception as err:
                moved = f"a raise: {err!r}"
        if not (moved is True if not words else not moved and words in str(moved) and f"#7's label queue off: {words}" in said.getvalue()):
            bad.append(f"a label write answered {answer!r} (labels {ids}) read as {moved!r}, saying {said.getvalue()!r}")
    # A listing row with no id, or an fgj that never ran, is a label that did not move, never a raise out of the bot's step.
    for broken in ([{"name": "queue"}], FileNotFoundError("fgj")):
        with forge_(broken), contextlib.redirect_stdout(io.StringIO()):
            try:
                if moved := set_label("o/r", 7, None, "queue", False):
                    bad.append(f"a label write over {broken!r} read as {moved!r}")
            except Exception as err:
                bad.append(f"a label write over {broken!r} raised {err!r}")
    # Every page is read: a label, a changed bot file and a 404 past the first fifty rows.
    def pages(first, second):
        return lambda method, path, payload=None, timeout=None: first if "page=1" in path else second if "page=2" in path else []
    with mock.patch.object(sys.modules[__name__], "fgj_api", pages([{"name": f"l{i}", "id": i} for i in range(50)], [{"name": "queue", "id": 99}])):
        if label_ids("o/r").get("queue") != 99:
            bad.append("a label on the second page of labels read as missing")
    with mock.patch.object(sys.modules[__name__], "fgj_api", pages([{"filename": f"docs/{i}.md"} for i in range(50)], [{"filename": "scripts/pr_queue.py"}])), \
            mock.patch.object(sys.modules[__name__], "repo", lambda: "o/r"):
        if not real_bots(7):
            bad.append("a bot script past the 50th changed file read as touching no bot")
    # Invariant: run as a script this module is `__main__`, and the bots read the imported `forge_pr`, so both are stood in for.
    import forge_pr as lib
    with mock.patch.object(sys.modules[__name__], "fgj_api", lambda *a, **k: None), mock.patch.object(sys.modules[__name__], "repo", lambda: "o/r"), \
            mock.patch.object(lib, "fgj_api", lambda *a, **k: None), mock.patch.object(lib, "repo", lambda: "o/r"):
        try:
            bad.append(f"a listing the forge answered 404 read as {every('x?y=1', 'listing')} where no caller asked for that")
        except forge.Unanswered:
            pass
        if every("x?y=1", "listing", gone_empty=True) != []:
            bad.append("a caller that reads a 404 as gone got something else")
        # A 404 reads as nothing only for the labels, where every write then refuses; a spend, a bot file, a round or a
        # person's stop read as nothing would let a bot pay or act, so those raise.
        import bot_meter, pr_queue, pr_review
        for name, read in (("bots", lambda: real_bots(7)), ("since", lambda: bot_meter.since("o/r", "t")),
                           ("comments", lambda: pr_review.comments("o/r", 7)), ("timeline", lambda: pr_queue.timeline(7))):
            try:
                bad.append(f"{name} read a 404 as {read()!r}")
            except forge.Unanswered:
                pass
        if label_ids("o/r") != {}:
            bad.append("a 404 on the labels read as something")
    full = [{"id": i} for i in range(30)]
    with mock.patch.object(lib, "fgj_api", pages(full, None)), mock.patch.object(lib, "repo", lambda: "o/r"):
        try:
            if pr_queue.timeline(7) != full:
                bad.append("a timeline of one full page lost rows")
        except forge.Unanswered as err:
            bad.append(f"a timeline whose second page the forge answers `null` read as unlisted: {err}")
    with forge_(subprocess.TimeoutExpired("fgj", 60)), contextlib.redirect_stdout(io.StringIO()) as said:
        try:
            opened = alarm("o/r", {"area:forge-ci": 5}, "t", "b")
            close_alarm("o/r", 9, "x")
            if opened is not None or "#9 closed" in said.getvalue():
                bad.append(f"an alarm write that did not answer read as done: {said.getvalue()!r}")
        except subprocess.TimeoutExpired:
            bad.append("an alarm write that did not answer raised out of the bot's step")
    with forge_({"message": "403 forbidden"}), contextlib.redirect_stdout(io.StringIO()) as said:
        close_alarm("o/r", 9, "x")
    if "#9 closed" in said.getvalue() or "403 forbidden" not in said.getvalue():
        bad.append(f"an alarm close the forge refused said {said.getvalue()!r}")
    return bad


def behind_cases():
    """`is_behind` against a real origin: exit 0 and 1 are its answers, and a fetch or an ancestry check that failed is none."""
    from unittest import mock
    bad = []
    with tempfile.TemporaryDirectory() as tmp:
        origin, here = pathlib.Path(tmp, "origin"), pathlib.Path(tmp, "here")
        run = lambda *a: gitrun.out(("git", "-C", str(origin), "-c", "user.name=t", "-c", "user.email=t@t", *a), timeout=30).strip()
        gitrun.run(("git", "init", "-q", "-b", "main", str(origin)), timeout=30)
        run("commit", "-q", "--allow-empty", "-m", "fork")
        run("checkout", "-q", "-b", "topic")
        run("commit", "-q", "--allow-empty", "-m", "topic")
        topic = run("rev-parse", "HEAD")
        run("checkout", "-q", "main")
        run("commit", "-q", "--allow-empty", "-m", "main moved")
        gitrun.run(("git", "clone", "-q", str(origin), str(here)), timeout=30)
        with mock.patch.object(sys.modules[__name__], "ROOT", here):
            for head, want in (({"ref": "main", "sha": run("rev-parse", "main")}, False), ({"ref": "topic", "sha": topic}, True),
                               ({"ref": "gone", "sha": topic}, "a fetch that failed"), ({"ref": "topic", "sha": "f" * 40}, "exit 128")):
                try:
                    said = is_behind({"head": head})
                    if said is not want:
                        bad.append(f"is_behind: {want if isinstance(want, str) else head['ref']} read as behind={said}")
                except gitrun.Failed:
                    if not isinstance(want, str):
                        bad.append(f"is_behind: {head['ref']} raised where git answered")
    return bad


def land_guard_selfcheck():
    """`just land` in a checkout holding someone's uncommitted edit stops before it fetches or merges."""
    import contextlib, io
    global ROOT, git
    called = []
    with tempfile.TemporaryDirectory() as tmp:
        saved = ROOT, git
        ROOT, git = pathlib.Path(tmp), lambda *args, **kw: called.append(args) or ""
        try:
            subprocess.run(("git", "-C", tmp, "init", "-q"), check=True)
            (ROOT / "README.md").write_text("the owner's uncommitted edit\n")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                code = refresh_from_main()
        finally:
            ROOT, git = saved
    assert code == 1 and "README.md" in out.getvalue() and not called, (
        "land went on to fetch and merge into a checkout with uncommitted work", code, called, out.getvalue())


def update_cases():
    """`just pr update`, parsed as a person types it, refuses a clean PR with no red lane and makes no update call, and
    updates a conflicted or a red one."""
    import contextlib, io
    from unittest import mock
    bad, module = [], sys.modules[__name__]
    for pr, jobs, want in (({"mergeable": True}, {"gate (test)": "success", "gate (lint)": "pending"}, False),
                           ({"mergeable": False}, {}, True), ({"mergeable": True}, {"gate (lint)": "failure"}, True)):
        posted = []
        args = build_parser().parse_args(["pr", "update", "7"])
        with mock.patch.object(module, "pull", lambda n, timeout=None: {"number": 7, **pr}), mock.patch.object(module, "repo", lambda: "o/r"), \
                mock.patch.object(module, "jobs_of", lambda pr, timeout=None: jobs), \
                mock.patch.object(module, "fgj_api", lambda method, path, *a, **k: posted.append(path)), contextlib.redirect_stdout(io.StringIO()):
            args.run(args)
        if bool(posted) != want:
            bad.append(f"`just pr update` on {pr} with lanes {jobs} {'updated' if posted else 'did not update'} it")
    return bad


def land_refresh_cases():
    """`just land` leaves a branch main merges into cleanly as pushed, and still merges a conflicting main."""
    import contextlib, io
    global ROOT
    bad, saved = [], ROOT
    with tempfile.TemporaryDirectory() as tmp:
        run = lambda cwd, *a: subprocess.run(("git", "-C", str(cwd), "-c", "user.name=t", "-c", "user.email=t@t", *a),
                                             check=True, capture_output=True, text=True).stdout.strip()
        origin, work = pathlib.Path(tmp, "origin"), pathlib.Path(tmp, "work")
        origin.mkdir()
        run(origin, "init", "-q", "-b", "main")
        for name in ("a.txt", "b.txt"):
            (origin / name).write_text(f"{name}\n")
        run(origin, "add", "-A")
        run(origin, "commit", "-q", "-m", "seed")
        run(tmp, "clone", "-q", str(origin), str(work))
        run(work, "config", "user.name", "t")
        run(work, "config", "user.email", "t@t")
        run(work, "checkout", "-q", "-b", "topic")
        (work / "a.txt").write_text("topic\n")
        run(work, "commit", "-q", "-am", "topic")
        ROOT = work
        try:
            for name, text, merges in (("b.txt", "main\n", False), ("a.txt", "main\n", True)):
                (origin / name).write_text(text)
                run(origin, "commit", "-q", "-am", f"main moves {name}")
                head = run(work, "rev-parse", "HEAD")
                with contextlib.redirect_stdout(io.StringIO()) as said:
                    code = refresh_from_main()
                moved = run(work, "rev-parse", "HEAD") != head or (work / ".git/MERGE_HEAD").exists()
                if moved != merges:
                    bad.append(f"main moving {name} {'conflicts' if merges else 'cleanly'}, and land "
                               f"{'merged' if moved else 'did not merge'} it (exit {code}): {said.getvalue().strip()}")
                subprocess.run(("git", "-C", str(work), "merge", "--abort"), capture_output=True)
        finally:
            ROOT = saved
    return bad


def linux_clippy_selfcheck():
    import contextlib, io

    saved = {name: globals()[name] for name in ("base_commit", "branch", "git", "unrecorded_cuts")}
    real_run = subprocess.run

    def drive(diff, installed=LINUX_TARGET, add=0, cargo=0, absent="", base=("main", "base"), push=False, cuts=()):
        calls = []
        globals()["base_commit"] = lambda: base
        globals()["unrecorded_cuts"] = lambda: list(cuts)

        def fake_git(*args, check=False):
            if args[0] == "merge-base":
                return "base"
            if args[0] == "status":
                return ""
            assert args[0] == "diff", args
            return diff

        def fake_run(command, **kwargs):
            calls.append(command)
            if command[:3] == ("rustup", "target", "list"):
                if absent == "rustup":
                    raise FileNotFoundError("rustup")
                return subprocess.CompletedProcess(command, 0, installed + "\n" if installed else "", "")
            if command[:3] == ("rustup", "target", "add"):
                return subprocess.CompletedProcess(command, add, "", "error: toolchain download failed\n" if add else "")
            assert command[0] == "cargo", command
            drive.env = kwargs.get("env")
            if absent == "cargo":
                raise FileNotFoundError("cargo")
            return subprocess.CompletedProcess(command, cargo, "", "")

        globals()["git"] = fake_git
        globals()["branch"] = lambda: "topic"
        subprocess.run = fake_run
        try:
            with contextlib.redirect_stdout(io.StringIO()) as said:
                code = cmd_push(argparse.Namespace(topic="")) if push else linux_clippy()
            return code, calls, said.getvalue()
        finally:
            subprocess.run = real_run

    try:
        code, calls, _ = drive("crates/tools/src/document.rs\n", cargo=1, push=True)
        assert code == 1 and tuple(calls[-1][:4]) == ("cargo", "clippy", "-p", "yi-tools"), "a Linux clippy failure must stop the push"
        assert "--all-targets" in calls[-1] and "--tests" not in calls[-1], calls[-1]
        code, calls, _ = drive("crates/cli/src/main.rs\n")
        cargo = [call for call in calls if call[0] == "cargo"]
        assert code == 0 and len(cargo) == 2, cargo
        assert "--no-default-features" in cargo[1] and "--all-targets" in cargo[0], cargo
        code, calls, _ = drive("Cargo.lock\n")
        cargo = [call for call in calls if call[0] == "cargo"]
        assert code == 0 and cargo and "--workspace" in cargo[0], cargo
        code, calls, said = drive("scripts/forge_pr.py\ndocs/FORGE.md\n")
        assert code == 0 and not any(call[0] == "cargo" for call in calls) and "changes no Rust" in said, "a branch with no Rust change skips the Linux compile, and says so"
        code, calls, _ = drive("")
        assert code == 0 and not [call for call in calls if call[0] == "cargo"], calls
        code, calls, _ = drive("crates/cli/src/main.rs\n", installed="")
        assert code == 0 and any(call[:3] == ("rustup", "target", "add") for call in calls), calls
        assert any(call[0] == "cargo" for call in calls), "the installed target was not used"
        code, calls, said = drive("crates/cli/src/main.rs\n", installed="", add=1)
        assert code == 0 and not [call for call in calls if call[0] == "cargo"], calls
        assert "skip linux-clippy (rustup target add x86_64-unknown-linux-gnu failed: error: toolchain download failed)" in said, said
        code, _, said = drive("crates/cli/src/main.rs\n", absent="rustup")
        assert code == 0 and "skip linux-clippy" in said and "rustup" in said, said
        code, _, said = drive("crates/cli/src/main.rs\n", absent="cargo")
        assert code == 0 and "skip linux-clippy" in said and "cargo" in said, said
        code, calls, said = drive("crates/cli/src/main.rs\n", base=(None, None))
        assert code == 1 and "no origin/main or main" in said, (code, said)
        assert not [call for call in calls if call[0] == "cargo"], calls
        lost = ["crates/x.rs: 6 substantive line(s) deleted on net; record why with `cut: crates/x.rs | <line> | <why>`"]
        code, calls, said = drive("crates/cli/src/main.rs\n", push=True, cuts=lost)
        assert code == 1 and "push: refused" in said and "cut: crates/x.rs" in said, (code, said)
        assert not [call for call in calls if call[0] == "cargo"], "a push refused for its cuts must not run clippy first"
        wanted = {"ZIG_TARGET", "CC_x86_64_unknown_linux_gnu", "AR_x86_64_unknown_linux_gnu", "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER"}

        def driven(zig, cargo=0, own=None):
            with tempfile.TemporaryDirectory() as bin_dir:
                if zig:
                    fake = pathlib.Path(bin_dir) / "zig"
                    fake.write_text("#!/bin/sh\n")
                    fake.chmod(0o755)
                path, platform = os.environ["PATH"], PLATFORM
                os.environ["PATH"] = bin_dir
                os.environ.update(own or {})
                globals()["PLATFORM"] = "darwin"
                try:
                    code, _, said = drive("crates/cli/src/main.rs\n", cargo=cargo)
                    return code, said, drive.env
                finally:
                    os.environ["PATH"] = path
                    globals()["PLATFORM"] = platform
                    for key in own or {}:
                        os.environ.pop(key, None)

        code, said, passed = driven(zig=True)
        assert code == 0 and wanted <= set(passed), (code, passed)
        code, said, passed = driven(zig=True, own={"ZIG_TARGET": "mine"})
        assert passed["ZIG_TARGET"] == "mine", "a variable the developer exported must win over the repo's default"
        code, said, passed = driven(zig=True, cargo=1)
        assert code == 1 and "hint:" not in said, (code, said)
        code, said, passed = driven(zig=False, cargo=1)
        assert code == 1 and "hint:" in said and "brew install zig" in said, (code, said)
        assert not (wanted & set(passed) - set(os.environ)), "without zig the repo exports nothing"
    finally:
        subprocess.run = real_run
        globals().update(saved)


def commit_selfcheck():
    """`commit` in a scratch repository holding one named and one unnamed untracked file."""
    import contextlib, io, os

    names = {"GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@t"}
    saved = {name: globals()[name] for name in ("ROOT", "baseline_paths", "unrecorded_cuts", "base_commit", "pending")}
    real_git = check_intent.git
    with tempfile.TemporaryDirectory() as scratch:
        os.environ.update(names)
        subprocess.run(("git", "-C", scratch, "init", "-q"), check=True)
        globals().update(ROOT=pathlib.Path(scratch), baseline_paths=lambda: [])
        check_intent.git = lambda *args: subprocess.run(("git", "-C", scratch) + args, capture_output=True, text=True, check=False)
        parse = build_parser().parse_args
        try:
            (pathlib.Path(scratch) / "a.txt").write_text("a\n")
            (pathlib.Path(scratch) / "b.txt").write_text("b\n")
            with contextlib.redirect_stdout(io.StringIO()) as said:
                refused = cmd_commit(parse(["commit", "Add the files"]))
            assert refused == 1 and "b.txt" in said.getvalue() and not git("log", "--oneline", quiet=True), ("nothing named, nothing staged", said.getvalue())
            with contextlib.redirect_stdout(io.StringIO()):
                done = cmd_commit(parse(["commit", "Add the named file", "a.txt"]))
            assert done == 0 and git("show", "--name-only", "--format=", "HEAD") == "a.txt", git("show", "--name-only", "--format=", "HEAD")
            assert git("status", "--porcelain") == "?? b.txt", "a path the caller did not name stays out of the commit"
            git("add", "--", "b.txt", check=True)
            (pathlib.Path(scratch) / "c.txt").write_text("c\n")
            with contextlib.redirect_stdout(io.StringIO()):
                done = cmd_commit(parse(["commit", "Add the third file", "c.txt"]))
            assert done == 0 and git("show", "--name-only", "--format=", "HEAD") == "c.txt", "a file staged by someone else rides into a named-path commit"
            assert git("diff", "--cached", "--name-only") == "b.txt", "the unrelated staged file stays staged"
            with contextlib.redirect_stdout(io.StringIO()):
                done = cmd_commit(parse(["commit", "Add the staged file"]))
            assert done == 0 and git("show", "--name-only", "--format=", "HEAD") == "b.txt", "no paths named commits what is staged"
            long_prose = " inline prose " * 30
            (pathlib.Path(scratch) / "d.txt").write_text("d\n")
            with contextlib.redirect_stdout(io.StringIO()):
                done = cmd_commit(parse(["commit", "Add with inline body", "d.txt", "--body", long_prose]))
            assert done == 0 and "inline prose" in git("log", "-1", "--format=%b"), "inline --body text was rejected as a filename"
            asked = []
            globals()["unrecorded_cuts"] = lambda staged=False, paths=(): asked.append((staged, tuple(paths))) or (["e.txt: 6 substantive line(s) deleted on net"] if not paths or "e.txt" in paths else [])
            (pathlib.Path(scratch) / "e.txt").write_text("e\n")
            with contextlib.redirect_stdout(io.StringIO()) as said:
                refused = cmd_commit(parse(["commit", "Delete six lines", "e.txt"]))
            assert refused == 1 and asked == [(True, ("e.txt",))] and "e.txt: 6 substantive" in said.getvalue(), ("commit judges the staged net deletion", refused, asked)
            assert git("log", "-1", "--format=%s") != "Delete six lines", "a net deletion with no cut line was committed"
            (pathlib.Path(scratch) / "g.txt").write_text("g\n")
            git("add", "--", "e.txt", check=True)
            with contextlib.redirect_stdout(io.StringIO()):
                done = cmd_commit(parse(["commit", "Add the clean file", "g.txt"]))
            assert done == 0 and git("show", "--name-only", "--format=", "HEAD") == "g.txt", "a clean named file is refused over an unnamed staged deletion"
            git("reset", "-q", "--", "e.txt", check=True)
            (pathlib.Path(scratch) / "e.txt").unlink()
            globals()["unrecorded_cuts"] = saved["unrecorded_cuts"]
            moved = [f"a substantive line number {i} that moves to another file" for i in range(6)]
            (pathlib.Path(scratch) / "m.txt").write_text("\n".join(moved) + "\n")
            (pathlib.Path(scratch) / "n.txt").write_text("\n".join(line.replace("moves", "is cut") for line in moved) + "\n")
            git("add", "--", "m.txt", "n.txt", check=True)
            git("commit", "-q", "-m", "Seed the fork", check=True)
            fork = ("main", git("rev-parse", "HEAD"))
            globals().update(base_commit=lambda: fork, pending=lambda base: [])
            (pathlib.Path(scratch) / "o.txt").write_text("\n".join(moved) + "\n")
            git("add", "--", "o.txt", check=True)
            git("commit", "-q", "-m", "Move the lines", check=True)
            (pathlib.Path(scratch) / "m.txt").write_text("")
            (pathlib.Path(scratch) / "n.txt").write_text("")
            git("add", "--", "m.txt", "n.txt", check=True)
            assert unrecorded_cuts(staged=True, paths=["m.txt"]) == [], "lines another committed file re-adds were refused as a cut"
            lost = unrecorded_cuts(staged=True, paths=["n.txt"])
            assert len(lost) == 1 and lost[0].startswith("n.txt: 6 substantive"), ("a named net deletion was not reported", lost)
            git("reset", "-q", "--hard", check=True)
            plans = pathlib.Path(scratch) / ".yi/plans/demo"
            plans.mkdir(parents=True)
            (plans / "ops.jsonl").write_text("{}\n")
            assert not dirty_tree(), "untracked .yi/plans dirtied the push check"
        finally:
            globals().update(saved)
            check_intent.git = real_git
            for name in names:
                del os.environ[name]


def build_parser():
    parser = argparse.ArgumentParser(prog="just")
    verbs = parser.add_subparsers(dest="verb", required=True)
    ratchet = verbs.add_parser("ratchet")
    ratchet.add_argument("topic", nargs="?", default="")
    ratchet.set_defaults(run=cmd_ratchet)
    commit = verbs.add_parser("commit")
    commit.add_argument("subject")
    commit.add_argument("paths", nargs="*")
    commit.add_argument("--body")
    commit.add_argument("--topic", default="")
    commit.set_defaults(run=cmd_commit)
    verbs.add_parser("push").set_defaults(run=cmd_push)
    verbs.add_parser("linux-clippy").set_defaults(run=lambda args: linux_clippy())
    pr = verbs.add_parser("pr").add_subparsers(dest="pr_verb", required=True)

    def opener(name, run):
        sub = pr.add_parser(name) if name != "land" else verbs.add_parser(name)
        sub.add_argument("title")
        sub.add_argument("--body", metavar="PATH", help="path of a file holding the PR body, not the text itself")
        sub.add_argument("--closes", action="append", default=[])
        sub.add_argument("--refs", action="append", default=[])
        sub.add_argument("--timeout", type=int, default=40)
        sub.set_defaults(run=run)

    opener("open", cmd_open)
    opener("land", cmd_land)
    check = pr.add_parser("check")
    check.add_argument("number", nargs="?")
    check.add_argument("--title")
    check.add_argument("--body")
    check.add_argument("--closes", action="append", default=[])
    check.add_argument("--refs", action="append", default=[])
    check.set_defaults(run=cmd_check)
    edit = pr.add_parser("edit")
    edit.add_argument("number", type=int)
    edit.add_argument("--title")
    edit.add_argument("--body")
    edit.set_defaults(run=cmd_edit)
    import pr_review

    for name, run in (("status", cmd_status), ("ready", cmd_ready), ("update", cmd_update_asked), ("rerun", cmd_rerun),
                      ("retry", cmd_retry), ("review", pr_review.cmd_review)):
        sub = pr.add_parser(name)
        sub.add_argument("number", nargs="?")
        sub.set_defaults(run=run)
    pr.choices["review"].add_argument("--dry-run", action="store_true", help="print the round, post nothing")
    pr.choices["review"].add_argument("--again", action="store_true", help="go past the retry cap of a head whose rounds lost a lens, reading only that lens; a head a round read whole is never read again")
    pr.add_parser("sweep").set_defaults(run=pr_review.cmd_sweep)
    import pr_autofix

    autofix = pr.add_parser("autofix", help="fix conflicts with the base: one PR now, or one pass oldest first")
    autofix.add_argument("number", nargs="?")
    autofix.set_defaults(run=pr_autofix.cmd_autofix)
    pr.add_parser("box", help="run every gate lane over this checkout in the fixer's worker").set_defaults(run=pr_autofix.cmd_box)
    import bot_meter

    spend = pr.add_parser("spend", help="what the review and autofix bots spent, from their comments")
    spend.add_argument("--days", type=int, default=1)
    spend.set_defaults(run=bot_meter.cmd_spend)
    replay = pr.add_parser("replay")
    replay.add_argument("numbers", nargs="+", type=int)
    replay.add_argument("--label", required=True, help="what the PR is known to be: bad, kept, closed")
    replay.add_argument("--out", required=True, help="the JSON-lines file each reading is appended to")
    replay.set_defaults(run=pr_review.cmd_replay)
    calibrate = pr.add_parser("calibrate", help="precision and recall of a high finding on replay files")
    calibrate.add_argument("files", nargs="+")
    calibrate.set_defaults(run=pr_review.cmd_calibrate)
    merge = pr.add_parser("merge")
    merge.add_argument("number", nargs="?")
    merge.add_argument("--no-wait", dest="wait", action="store_false")
    merge.add_argument("--timeout", type=int, default=40)
    merge.add_argument("--now", action="store_true", help="the owner's explicit ask: force the merge, past the queue")
    merge.set_defaults(run=cmd_merge)
    import pr_queue

    queue = pr.add_parser("queue", help="add a reviewed PR to the merge queue; no number prints the queue")
    queue.add_argument("number", nargs="?")
    queue.set_defaults(run=pr_queue.cmd_queue)
    pr.add_parser("parked", help="every open PR past the clock of its state, oldest first; writes nothing").set_defaults(run=pr_queue.cmd_parked)
    return parser


def main(argv):
    if "--selfcheck" in argv:
        with forge.watched(), forge.sealed():
            assert not (bad := helper_cases(bots)), bad
            # Invariant: a case's stand-in forge serves no file list, so the box rule's read of one answers "none" unless the case says.
            with __import__("unittest.mock").mock.patch.object(sys.modules[__name__], "bots", lambda number, among=None: False):
                selfcheck()
        return 0
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        return args.run(args)
    except (forge.Unanswered, gitrun.Failed) as err:
        print(err)
        return 1


if __name__ == "__main__":
    code = 1
    try:
        code = main(sys.argv[1:])
    except SystemExit as err:
        code = err.code
        raise
    finally:
        # Invariant: the call's exit is the review check's colour, which a shadow of the review compares.
        tape.ended(code)
    sys.exit(code)
