#!/usr/bin/env python3
"""The merge queue's tick as a program: `acts_of` deciding Acts over a Snapshot, and `perform` doing them.

    queue_program.py run           one live tick: each act done as it is decided, each read made where `pr_queue.main` makes it
    queue_program.py --selfcheck   the rows, heartbeat and git cases through `pr_queue.main`, `run` and the shadow's path

Nothing calls `run` yet: it sits beside scripts/pr_queue.py, whose tables, facts, readers and act code it reuses, until a
week in shadow (`read`, then `reconcile` over the frozen snapshot, then `perform` over that list) compares the two on the
forge (#2546) and queue.yml moves onto it (#2744). `run` keeps the listing for its report as the live tick does, and
re-reads only what that tick re-reads. Where it differs: a read that fails while deciding exits 1 with its message on
stderr where the live tick may print a traceback. What the selfcheck cannot see: stderr; a stopped tick's message past
300 characters; a candidate pushed with the same tree and message on a different parent (`push_row`); and when within a
tick the clock is read, since each tick's clock stands still."""
import contextlib, dataclasses, functools, inspect, io, json, os, pathlib, re, subprocess, sys, tempfile, textwrap, time
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "scripts"), str(ROOT / "scripts/guardrails"), str(ROOT / "python/yi_sdk/src/yi_sdk/kit")]
import forge, forge_pr, gitrun, pr_queue as q, pr_review
from table import Table

RULES = Table("rules", q.RULES)
STATES = Table("states", [(name, when, owner, clock, act) for name, owner, clock, when, act in q.STATES])
# Invariant: the checkout the live tick runs in; the recorder refuses any git command there.
LIVE = q.ROOT


class Unread(BaseException):
    """A fact the snapshot does not hold. A BaseException, so no handler that reads a forge error as an answer hides it."""


def read_candidate():
    """The candidate as `observe` reads it, or None when there is no `queue/candidate` ref."""
    if not q.git("ls-remote", "origin", f"refs/heads/{q.CANDIDATE}").stdout.strip():
        return None
    q.git("fetch", "-q", "origin", f"+refs/heads/{q.CANDIDATE}:refs/remotes/origin/{q.CANDIDATE}")
    tip = q.git("rev-parse", f"origin/{q.CANDIDATE}").stdout.strip()
    in_main = q.git("merge-base", "--is-ancestor", tip, "origin/main", check=False).returncode == 0
    body = q.git("log", "-1", "--format=%B", tip).stdout
    base, retries = q.base_of(tip, body, in_main), q.RETRY.findall(body)
    if base is None:
        return {"candidate": tip, "base": None}
    return {"candidate": tip, "in_main": in_main, "base": base, "members": q.members_of(tip, base),
            "lanes": forge_pr.head_jobs(forge_pr.repo(), tip), "time": int(q.git("log", "-1", "--format=%ct", tip).stdout.strip()),
            "retries": int(retries[-1]) if retries else 0}


def read_holds(number, base, reviewed, head, merged):
    """Whether the round on `reviewed` still reads `head`: only the base merged in since, or the head itself."""
    if pr_review.on_head(reviewed, head):
        return True
    if (number, base) not in merged:
        merged[number, base] = pr_review.holds_for(number, base)
    return merged[number, base](reviewed, head)


def aloud(read, *args):
    """`read`'s answer, the lines it printed, and the error it raised after them, if any: the tick says the lines where the
    live tick prints them, not when the snapshot is read."""
    answer, err = None, None
    with contextlib.redirect_stdout(io.StringIO()) as said:
        try:
            answer = read(*args)
        except (Exception, SystemExit) as raised:
            err = raised
    return answer, said.getvalue().splitlines(), err


def told(snap, kind, *args, also=(), pr=None):
    """A read made `aloud`: the lines it printed said as `pr`'s (none: the tick's), then its answer or its failure."""
    answer, heard, err = snap.get(kind, *args, also=also)
    yield from (Act("say", pr, line) for line in heard)
    if err is not None:
        raise err
    return answer


# The closed set of reads a tick asks the forge and git, by kind; a snapshot holds each answer under (kind, *args).
READS = {
    "fetch": lambda: q.git("fetch", "-q", "origin", "main").returncode,
    "open": lambda: q.listing(forge_pr.open_pulls(), "the open pull requests"),
    "main": lambda: q.git("rev-parse", "origin/main").stdout.strip(),
    "candidate": read_candidate,
    "notes": lambda number: pr_review.comments(forge_pr.repo(), number, q.FORGE_SECS),
    "statuses": lambda sha: forge_pr.status_rows(forge_pr.repo(), sha, timeout=q.FORGE_SECS),
    "holds": read_holds,
    "timeline": lambda number: q.timeline(number, q.FORGE_SECS),
    "bots": forge_pr.bots,
    "parent": lambda base, every: aloud(q.parent_of, base, every),
    "in_main": lambda sha: q.git("merge-base", "--is-ancestor", sha, "origin/main", check=False).returncode == 0,
    "records": lambda watched, now: q.job_records(watched, now, lambda found: len(q.finished(found)) >= 3),
    "repo": lambda: forge_pr.repo(),
    "alarm": lambda watched, repo: forge_pr.alarm_of(repo, q.beat_title(watched)),
    "who": lambda: frozenset(pr_review.authors()),
    # Invariant: pr_queue's own readers, so each makes the reads, and fails, exactly where `observe` does.
    "order": lambda pulls: aloud(q.order, pulls),
    "jobs": lambda sha, pr: forge_pr.jobs_of(pr),
    "unreviewed": lambda number, pr: pr_review.unreviewed(number, pr),
    "said": q.already_said,
}


@dataclasses.dataclass(frozen=True)
class Snapshot:
    """Everything one tick decides from. `answers` maps a read to its answer or the error it raised; while `reading`, a
    read not yet held is made and kept, and once frozen a missing one is Unread. A live one (`keeps` set) makes every
    read of a kind outside `keeps` again each time it is asked, and runs on the clock (`now` None)."""
    now: float | None
    queue: str
    report: bool
    rows: str
    who: frozenset | None
    answers: dict
    watched: str = "autofix.yml"
    reading: bool = False
    merged: dict = dataclasses.field(default_factory=dict, compare=False)
    paths: dict = dataclasses.field(default_factory=dict, compare=False)
    # Invariant: another bot's program (scripts/review_program.py) holds its own closed set of reads in the same snapshot.
    reads: dict = dataclasses.field(default=None, compare=False)
    keeps: tuple | None = None

    def get(self, kind, *args, also=()):
        """The answer to read `kind` of `args`; `also` is what the read needs beside its key (the listing, the clock)."""
        key = (kind, *args)
        if key not in self.answers or self.keeps is not None and kind not in self.keeps:
            if not self.reading:
                raise Unread(f"the snapshot holds no {kind} {args}")
            try:
                self.answers[key] = ("ok", (self.reads or READS)[kind](*args, *also))
            except (Exception, SystemExit) as err:
                self.answers[key] = ("raised", err)
        held, answer = self.answers[key]
        if held == "raised":
            raise answer
        return answer


def switches():
    queue, report, rows = q.switches()
    return {"queue": queue, "report": report, "rows": rows, "who": None}


def read(now=None, watched="autofix.yml"):
    """The snapshot of the forge and git as a tick finds them: it asks exactly what `reconcile` asks, by running it once."""
    snap = Snapshot(now=time.time() if now is None else now, **switches(), answers={}, watched=watched, reading=True)
    transport = forge_pr.fgj_api

    def kept(method, path, payload=None, timeout=None):
        answer = transport(method, path, payload, timeout=timeout)
        if method == "GET":
            snap.paths.setdefault(path, answer)
        return answer
    with mock.patch.object(forge_pr, "fgj_api", kept):
        reconcile(snap)
    return dataclasses.replace(snap, reading=False)


def live():
    """The snapshot a live tick reads through: each read made when the tick asks it, and only the listing kept, as
    `pr_queue.main` keeps `obs["open"]` for its report; the comments `observe` read go to the report as `report` takes them."""
    return Snapshot(now=None, **switches(), answers={}, reading=True, keeps=("open",))


def timed(snap):
    """`snap` on its own clock; a live one on the clock as it reads now, where the live tick reads `time.time()`."""
    return snap if snap.now is not None else dataclasses.replace(snap, now=time.time())


@dataclasses.dataclass(frozen=True)
class Act:
    """One thing the tick does. `kind` is closed: KINDS; `what` is the kind's own payload."""
    kind: str
    pr: dict | None = None
    what: object = None

    def __post_init__(self):
        if self.kind not in KINDS:
            raise ValueError(f"no act {self.kind!r}")


def labels(pr):
    return {label["name"] for label in pr.get("labels") or []}


def holder(snap, pr):
    number, base, merged = pr["number"], pr["base"]["ref"], snap.merged if snap.keeps is None else {}
    return lambda reviewed, head: snap.get("holds", number, base, reviewed, head, also=(merged,))


def state(found, off=""):
    row = STATES.first(found, off)
    return (row[0], row[2], found["since"], row[3]) if row else ("none", "person", found["since"], 0)


def tick_acts(snap, held, off=""):
    """`observe` and `step` over the snapshot, each read where `observe` makes it and each dequeue as it is decided;
    `held` takes the comments read here, which the report reuses as `report` does."""
    snap.get("fetch")
    every, pulls = snap.get("open"), []
    for pr in q.queued_pulls(every):
        if "autofix:failed" not in labels(pr):
            held[pr["number"]] = snap.get("notes", pr["number"])
        who = None if "autofix:failed" in labels(pr) else snap.get("who")
        if reason := q.dequeue_reason(pr, held.get(pr["number"], []), who):
            yield Act("dequeue", pr, reason)
        else:
            pulls.append(pr)
    obs = {"candidate": None, "in_main": False, "base": None, "main": snap.get("main"), "stale_member": None, "lanes": {},
           "age_minutes": 0, "retries": 0, "members": [], "queued": [], "pulls": pulls, "open": every, "notes": held}
    if found := snap.get("candidate"):
        if found["base"] is None:
            raise SystemExit(f"queue: {q.CANDIDATE} at {found['candidate'][:10]} is in main under a refused base marker, so its "
                             f"members are unreadable; take `{q.LABEL}` off and close their issues by hand, then delete the ref")
        obs.update({k: v for k, v in found.items() if k != "time"}, age_minutes=(timed(snap).now - found["time"]) / 60)
        obs["stale_member"] = q.stale_member(obs["members"], pulls, lambda number, pr: snap.get("unreviewed", number, also=(pr,)))
    else:
        dated = yield from told(snap, "order", also=(pulls,))
        for pr in dated:
            head = pr["head"]["sha"]
            problem = q.eligible_problem(pr, snap.get("jobs", head, also=(pr,)), []) or \
                next((err.strip() for err in snap.get("unreviewed", pr["number"], also=(pr,))), None)
            if problem is None and snap.get("in_main", head):
                problem = "its head is already in main"
            if problem is None and snap.queue == "shadow" and snap.get("said", pr["number"], head):
                problem = "shadow already said it would land"
            if problem:
                yield Act("say", what=f"queue: #{pr['number']} skipped: {problem}")
            else:
                obs["queued"].append(pr)
    action, why = q.step(obs, off)
    yield Act("say", what=f"queue: {action} ({why}){' ' + obs['stale_member'] if obs['stale_member'] else ''}")
    yield Act("tick", what=(action, obs, snap.queue))


def pr_acts(snap, pr, every, who, held, off=""):
    """`report`'s one PR over the snapshot, reading what `report` reads in its order: its `yi/state`, its `yi/would`, and
    under rows `on` the act it owes."""
    number, base, head, parent = pr["number"], pr["base"]["ref"], pr["head"]["sha"], None
    notes = held[number] if number in held else snap.get("notes", number)
    if snap.rows != "off" and base != "main":
        parent = yield from told(snap, "parent", base, also=(every,), pr=pr)
    rows, holds = snap.get("statuses", head), holder(snap, pr)
    if rows is None:
        raise SystemExit(forge_pr.UNREAD)
    found, act = q.facts(pr, notes, rows, holds, who, parent), None
    if snap.rows != "off":
        found, act = q.judge(pr, found, notes, rows, holds, who, lambda: snap.get("timeline", number), lambda: snap.get("bots", number))
    name, owner, since, clock = state(found, off)
    for context, text in ((q.STATE, snap.report and q.describe(name, owner, since, clock, snap.now)),
                          (q.WOULD, snap.rows != "off" and q.would_text(name, act, since, rows))):
        if text and q.said(q.old_status(rows, context)) != q.said(text):
            yield Act("status", pr, (rows, context, text))
    if act and snap.rows == "on":
        yield Act(act, pr, notes)


def beat_acts(snap):
    if snap.rows != "on":
        return
    snap = timed(snap)
    try:
        repo = snap.get("repo")
        records, have = snap.get("records", snap.watched, also=(snap.now,)), snap.get("alarm", snap.watched, also=(repo,))
        if have is False:
            raise SystemExit("the forge did not list the open issues")
        owed = q.beat(snap.watched, records, have, snap.now)
    except (Exception, SystemExit) as err:
        yield Act("say", what=f"heartbeat: {snap.watched} unread, so nothing is said of it: {err}"[:300])
        return
    if owed:
        yield Act("beat", what=(snap.watched, owed, have, repo))


def deciding(snap, off=""):
    """The tick and its report, as `pr_queue.main` runs them inside its try: a failure ends both in a `stop`."""
    ticking, held = snap.queue in ("shadow", "on"), {}
    try:
        if ticking:
            try:
                yield from tick_acts(snap, held, off)
            # Invariant: `pr_queue.tick` says an unanswered read of its observation as the queue's own stop.
            except forge.Unanswered as err:
                raise SystemExit(f"queue: {err}") from err
        else:
            yield Act("say", what=f"queue: MERGE_QUEUE is {snap.queue}; nothing to do but the state report and the rows")
        if snap.report or snap.rows != "off":
            every, snap = snap.get("open"), timed(snap)
            who = snap.get("who")
            for pr in every:
                try:
                    yield from pr_acts(snap, pr, every, who, held, off)
                except Skipped:
                    yield None
                # Invariant: one PR's unread fact skips that PR alone, as the live report does.
                except (Exception, SystemExit) as err:
                    yield Act("say", what=f"queue: no state for #{pr['number']}: {err}"[:300])
            if snap.report:
                yield Act("tally", what=len(every))
    except (Exception, SystemExit) as err:
        yield Act("stop", what=str(err))


class Halted(BaseException):
    """Thrown into a live tick's acts where one of them failed: the phase it is in decides nothing more."""


class Skipped(BaseException):
    """Thrown into a live tick's acts where one PR's act failed: nothing more is decided for that PR."""


def acts_of(snap, off=""):
    """The tick's acts as it decides them, then the heartbeat's, as `pr_queue.main`'s finally runs it after any failure,
    an interrupt in a read included, which is raised again once the heartbeat is done."""
    raised = None
    for phase in (deciding(snap, off), beat_acts(snap)):
        try:
            yield from phase
        except Halted:
            yield None
        except GeneratorExit:
            raise
        except BaseException as err:
            raised = err
    if raised is not None:
        raise raised


def reconcile(snap, off=""):
    """The tick's acts from the snapshot alone, in the order the live tick does them, without the lines it prints;
    `off` switches one table row off."""
    return [act for act in acts_of(snap, off) if act.kind not in ("say", "tally")]


DO = {
    "dequeue": lambda act: q.dequeue(act.pr, act.what),
    "stop": lambda act: (_ for _ in ()).throw(SystemExit(act.what)),
    "tick": lambda act: q.dispatch(*act.what),
    "status": lambda act: q.post(act.pr, *act.what),
    "enqueue": lambda act: q.do(act.pr, "enqueue", act.what),
    "promote": lambda act: q.do(act.pr, "promote", act.what),
    "repoint": lambda act: q.do(act.pr, "repoint", act.what),
    "beat": lambda act: q.beat_do(*act.what),
    "say": lambda act: print(act.what),
    "tally": None,
}
KINDS = tuple(DO)
TICK = ("dequeue", "stop", "tick")


def perform(acts, unread=None):
    """Do the acts as the live tick would: a tick act that fails stops all but the heartbeat, a PR's failure that PR alone.
    An act that needed a read the snapshot lacks fails the same way and is named in `unread`. A line that cannot be
    printed fails as its PR's act, or as a tick act when it has none. `acts` may be decided as they are done (`acts_of`);
    a `tally` prints how many `yi/state` rows were written of its count of open heads, as `report` does."""
    failed, skipped, wrote, unread, acts = None, set(), 0, [] if unread is None else unread, iter(acts)
    for act in acts:
        number = act.pr and act.pr["number"]
        if act.kind not in ("beat", "say", "tally") and (failed is not None or number in skipped and act.kind not in TICK):
            continue
        try:
            try:
                if act.kind == "tally":
                    print(f"queue: state written on {wrote} of {act.what} open heads")
                else:
                    DO[act.kind](act)
                wrote += act.kind == "status" and act.what[1] == q.STATE
            except (Exception, SystemExit, Unread) as err:
                if isinstance(err, Unread):
                    unread.append((act.kind, number, str(err)))
                if act.kind in TICK or act.kind in ("say", "tally") and act.pr is None:
                    raise
                print(f"heartbeat: {act.what[0]} unread, so nothing is said of it: {err}"[:300] if act.kind == "beat"
                      else f"queue: no state for #{number}: {err}"[:300])
                skipped.add(number)
                if number is not None and hasattr(acts, "throw"):
                    acts.throw(Skipped)
        # Invariant: as an exception out of `pr_queue.main`'s try or finally, a failed tick act, printed line or line
        # about a failure ends the phase it is in; a tick decided as it is done is told so, and decides nothing more there.
        except BaseException as err:
            failed = err if not isinstance(err, Unread) else SystemExit(f"unread: {err}")
            if hasattr(acts, "throw"):
                acts.throw(Halted)
    if failed is not None:
        raise failed


def run(snap, off=""):
    """One live tick as the program, each act done as it is decided: 0, or the failure that stopped the tick, raised."""
    perform(acts_of(snap, off))
    return 0


def stub(method, path, payload):
    """A write's answer when nothing answers it: the empty success the forge gives, carrying what the caller reads back."""
    if method == "POST" and path.endswith("/labels"):
        return []
    answer, number = {"message": "", **(payload or {})}, re.search(r"/(?:pulls|issues)/(\d+)", path)
    if number:
        answer["number"] = int(number.group(1))
    if "base" in (payload or {}):
        answer["base"] = {"ref": payload["base"]}
    return answer


def verb(command):
    """The git subcommand of `command`, past `-C <dir>` and `-c <key=value>`."""
    rest = list(command[1:])
    while rest[:1] in (["-C"], ["-c"]):
        rest = rest[2:]
    return rest[0] if rest else ""


def push_row(command):
    """A push as a write row; a sha pushed to the candidate or to main becomes its tree and message, since each side builds
    its own commit (the candidate's merges, the landing's record) and only the commit time differs. Its `Queue base` names
    that base by tree for the same reason: a candidate built on each side's own record names two shas of one tree.
    Incident: the first landing in shadow read `differed` on main, both sides pushing one record commit made seconds apart."""
    at = command.index("push")
    cwd = command[command.index("-C") + 1] if "-C" in command[:at] else None
    git = lambda *a: subprocess.run(("git", "-C", cwd or ".", *a), capture_output=True, text=True, check=False).stdout.strip()
    row = ["push", *command[at + 1:]]
    for i, spec in enumerate(row):
        sha, _, ref = spec.partition(":")
        if ref in (f"refs/heads/{q.CANDIDATE}", "refs/heads/main"):
            shown = q.FORK.sub(lambda base: f"Queue base tree {git('rev-parse', base.group(1) + '^{tree}')}.", git("show", "-s", "--format=%T%n%B", sha))
            row[i] = f"tree {shown}:{ref}"
    return tuple(row)


def local(url):
    return "://" not in url and not re.match(r"[\w.-]+@", url)


@contextlib.contextmanager
def recording(reads=None, answers=None, heads=None):
    """The executor's seams for shadow. Every forge write, `fgj pr` command and push is a row in the yielded list, answered
    by `answers` (a stand-in forge) or `stub` and never sent; a read goes to `reads` alone (a stand-in, or the snapshot's
    paths), else it is Unread; git runs only inside a scratch clone whose one remote is a local path. A fetch of a ref in
    `heads` (`main`, `refs/pull/N/head`) is answered with its sha from the objects the clone shares, and Unread without them."""
    writes, real_run, record, heads = [], gitrun.run, q.record_main, heads or {}
    reads = reads or (lambda method, path, payload=None, timeout=None: (_ for _ in ()).throw(Unread(f"the snapshot holds no read of {path}")))
    with tempfile.TemporaryDirectory(prefix="yi-queue-program-") as tmp:
        box, scratch, origin = pathlib.Path(tmp).resolve(), pathlib.Path(tmp) / "w", q.ROOT

        def api(method, path, payload=None, timeout=None):
            if method == "GET":
                return reads(method, path, payload, timeout)
            writes.append((method, path, payload))
            return answers(method, path, payload, timeout) if answers else stub(method, path, payload)

        def fgj(command, *, timeout, input=None, **options):
            if command[1:2] != ["api"]:
                writes.append(("fgj", *command[1:]))
                return subprocess.CompletedProcess(command, 0, "", "")
            method, path = command[command.index("-X") + 1], command[command.index("-X") + 2]
            answer = api(method, path, json.loads(input) if input else None, timeout)
            return subprocess.CompletedProcess(command, 1 if answer is None else 0, "" if answer is None else json.dumps(answer),
                                               "HTTP 404" if answer is None else "")

        def must(*command):
            """A git step of the recorder's own: its stdout, or Unread when it failed, so a shadow tick built on a step that
            did not happen is never compared as if it had."""
            done = real_run(("git", *command), timeout=gitrun.SECS, text=True, errors="replace")
            if done.returncode:
                raise Unread(f"the recorder's own git failed: {' '.join(command)[:200]}: {(done.stderr or '').strip()[:200]}")
            return done.stdout.strip()

        def served(command):
            for ref in [arg for arg in command if arg in heads]:
                must("-C", str(scratch), "cat-file", "-e", f"{heads[ref]}^{{commit}}")
                if ref == "main":
                    must("-C", str(scratch), "update-ref", "refs/remotes/origin/main", heads[ref])
            return tuple(arg for arg in command if arg not in heads)

        def run(command, **options):
            where = pathlib.Path(command[command.index("-C") + 1] if "-C" in command else options.get("cwd") or os.getcwd()).resolve()
            env = options.get("env") or os.environ
            # Invariant: no global option but -C and -c reaches git, so `--git-dir=` cannot point it at the live checkout.
            if not where.is_relative_to(box) or any(k in env for k in ("GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR")) or verb(command).startswith("-") \
                    or verb(command) in ("fetch", "push", "ls-remote", "pull", "clone", "remote") and not all(local(str(arg)) for arg in command):
                raise RuntimeError(f"the recorder runs git only in its scratch clone, on a local remote: {' '.join(map(str, command))}")
            if not scratch.exists():
                url = real_run(("git", "-C", str(origin), "remote", "get-url", "origin"), timeout=gitrun.SECS, text=True).stdout.strip()
                must("clone", "-q", "--shared", "--no-checkout", str(origin), str(scratch))
                must("-C", str(scratch), "remote", "set-url", "origin", url if url and local(url) else str(origin))
                served(("main",)) if "main" in heads else must("-C", str(scratch), "fetch", "-q", "origin", "+refs/heads/main:refs/remotes/origin/main")
            if verb(command) == "fetch" and heads and len(rest := served(command)) < len(command):
                if rest[-1] == "origin":
                    return subprocess.CompletedProcess(command, 0, "", "")
                command = rest
            if verb(command) == "push":
                writes.append(push_row(command))
                # Invariant: a push the forge took moves the tracking ref, and the next step builds on it (a record, then the candidate).
                for src, _, ref in (spec.partition(":") for spec in command[command.index("push") + 1:] if ":" in spec):
                    sha = must("-C", str(where), "rev-parse", "--verify", f"{src}^{{commit}}")
                    must("-C", str(where), "update-ref", f"refs/remotes/origin/{ref.removeprefix('refs/heads/')}", sha)
                return subprocess.CompletedProcess(command, 0, "", "")
            return real_run(command, **options)
        with mock.patch.object(forge_pr, "fgj_api", api), mock.patch.object(forge, "api", api), mock.patch.object(forge, "fgj", fgj), \
                mock.patch.object(gitrun, "run", run), mock.patch.object(tempfile, "tempdir", str(box)), \
                mock.patch.object(q, "ROOT", scratch), mock.patch.object(forge_pr, "ROOT", scratch), \
                mock.patch.object(q, "record_main", lambda root=None: record(scratch)):
            yield writes


def shadow():
    """One tick decided and recorded, writing nothing and asking the forge nothing past the snapshot: the snapshot, the
    acts, and the rows the acts would write, an act that needed a read the snapshot lacks among them as `unread`."""
    snap, unread = read(), []
    acts = reconcile(snap)
    held = lambda method, path, payload=None, timeout=None: snap.paths[path] if path in snap.paths else \
        (_ for _ in ()).throw(Unread(f"the snapshot holds no read of {path}"))
    with recording(held) as writes:
        try:
            perform(acts, unread)
        except (Exception, SystemExit) as err:
            writes.append(("stopped", str(err)[:300]))
        writes += [("unread", *row) for row in unread]
    return snap, acts, writes

ROWS = q.ROOT / "scripts/fixtures/queue_rows/recorded.json"
PARKED = q.ROOT / "scripts/fixtures/pr_state/recorded.json"
JOBS = q.ROOT / "scripts/fixtures/queue_rows/tasks.json"


def refused(*a, **k):
    raise RuntimeError("the selfcheck reached the forge")


@contextlib.contextmanager
def world(env, answer, writes, holds=True):
    """The seams both sides share: the stand-in forge, the round authors, and the job's switches; `holds` stands the
    round-holding check in for a forge with no git behind it."""
    verb = lambda name: lambda ns: writes[-1].append(("verb", name, ns.number)) or 0
    stand_in = mock.patch.object(pr_review, "holds_for", lambda number, base="main": pr_review.on_head) if holds else contextlib.nullcontext()
    with mock.patch.object(forge_pr, "fgj_api", answer), mock.patch.object(forge_pr, "repo", lambda: "apex/yi"), stand_in, \
            mock.patch.object(forge_pr, "cmd_update", verb("cmd_update")), mock.patch.object(forge_pr, "cmd_rerun", verb("cmd_rerun")), \
            mock.patch.object(forge_pr, "required", lambda timeout=None: [*q.LANES, "title"]), \
            mock.patch.dict(os.environ, {"YI_ROUND_AUTHORS": "yi-bot,jack", **env}), contextlib.redirect_stdout(io.StringIO()):
        yield


def old_tick(answer, writes, tick=lambda: q.main([])):
    """A tick, the live one (`pr_queue.main`) unless `tick` is another, with its writes kept from the stand-in forge's
    answers and every push from git, then its exit code and printed lines."""
    writes.append([])
    real = gitrun.run

    def run(command, **options):
        if verb(command) == "push":
            writes[-1].append(push_row(command))
        return real(command, **options)

    def kept(method, path, payload=None, timeout=None):
        if method != "GET":
            writes[-1].append((method, path, payload))
        return answer(method, path, payload, timeout)
    said = io.TextIOWrapper(io.BytesIO(), encoding=STDOUT)
    with mock.patch.object(forge_pr, "fgj_api", kept), mock.patch.object(gitrun, "run", run), contextlib.redirect_stdout(said):
        try:
            code = tick()
        except (Exception, SystemExit, KeyboardInterrupt) as err:
            writes[-1].append(("stopped", str(err)[:300]))
            code = 1
    said.flush()
    writes.append((code, *said.buffer.getvalue().decode(STDOUT).splitlines()))


# The encoding of the stdout a tick prints to; a case sets it to ascii to stand for a job whose stdout is not UTF-8.
STDOUT = "utf-8"


def new_tick(answer, writes, off=""):
    """`run` over the same stand-in forge and git as `old_tick`, through the command's own `main(["run"])` unless a
    refute switches a row `off`."""
    old_tick(answer, writes, (lambda: run(live(), off)) if off else (lambda: main(["run"])))


def frozen_tick(answer, writes, off="", now=None, answers=None):
    """The shadow's path over the same forge: `read`, `reconcile`, and the acts recorded with the stand-in's answers."""
    try:
        snap = read(now)
    except (Exception, SystemExit, KeyboardInterrupt) as err:
        writes.append([("stopped", f"the snapshot could not be read: {err}"[:300])])
        return
    with recording(answer, answer if answers is None else answers) as rows:
        writes.append(rows)
        try:
            perform(reconcile(snap, off))
        except (Exception, SystemExit) as err:
            rows.append(("stopped", str(err)[:300]))


# Invariant: a scenario's checkout and the recorder's clone sit in temp directories named apart on each side, and a line
# cut short may end inside the name, so the name is masked whole or in part before two sides are compared.
SCRATCH = re.compile(r"yi-queue-program-(?:scenario-)?\w*")


# The cases the shadow's path rightly parts from the live tick on, by what it cannot do that `run` does.
FROZEN_APART = {
    "two PRs on one head": "it reads each head's status rows once, before any write",
    "a round blocked while the candidate is pushed": "it reads every comment before the tick's act",
    "a closed stdout before the dispatch": "it prints none of the tick's own lines",
    "a closed stdout at the tally": "it prints none of the tick's own lines",
    "an unreadable parent whose line cannot be printed": "it prints none of the tick's own lines",
    "an interrupt in the parent read": "it reads every fact before its first act, so an interrupt there leaves it none",
}


def apart(case, name, live, run, frozen):
    """Where a case's sides part: `run` from the live tick in every byte, the shadow's path from it in the writes alone
    unless FROZEN_APART names the case."""
    bare = lambda writes: json.loads(SCRATCH.sub("~", json.dumps(writes, default=str)))
    wrote, live, run, frozen = bare([w for w in live if isinstance(w, list)]), bare(live), bare(run), bare(frozen)
    return ([f"{name}: the live tick wrote {live}, `run` {run}"[:1500]] if live != run else []) + \
        ([f"{name}: the live tick wrote {wrote}, the shadow's path {frozen}"[:1500]] if wrote != frozen and case not in FROZEN_APART else [])


def breaking(start):
    """`print`, failing as a closed stdout does on a line that starts with `start`."""
    real = print

    def broken(*args, **options):
        if start and args and str(args[0]).startswith(start):
            raise BrokenPipeError(f"stdout closed at {start!r}")
        return real(*args, **options)
    return mock.patch("builtins.print", broken)


def rows_variants(cases, parked):
    """Every recorded moment the rows read, as recorded and in each hand variant `pr_queue`'s selfcheck builds of it."""
    enqueue = next(c["pr"]["number"] for c in cases if c.get("act") == "enqueue")
    child = next(c for c in cases if c.get("act") == "repoint")
    took, eject = (next(c for c in cases if c["state"] == state) for state in ("taken out of the queue", "ejected"))
    plain = next(c for c in cases if c["pr"]["number"] == enqueue)
    push = {"type": "pull_push", "user": {"login": "jack"}, "body": "", "created_at": "2026-11-07T04:51:30Z", "label": None}
    base = child["pr"]["base"]["ref"]
    yield "recorded", cases, {}
    yield "parked", [{**c, "timeline": [], "files": []} for c in parked], {}
    yield "a moved head", cases, {"moved": {enqueue}}
    yield "a refused read", cases, {"refuse": {f"issues/{enqueue}/comments"}}
    yield "a stranger's PR", [{**c, "pr": {**c["pr"], "user": {"login": "someone"}}} for c in cases if c.get("act") == "enqueue"], {}
    yield "a raced label", [c if c["pr"]["number"] != enqueue else {**c, "pr": {**c["pr"], "labels": c["pr"]["labels"] + [{"name": q.LABEL}]}}
                            for c in cases], {}
    yield "a push after the take-out", [{**took, "timeline": took["timeline"] + [push]}], {}
    yield "a push after an eject", [{**eject, "timeline": eject["timeline"] + [push]}], {}
    yield "a rename out of a bot path", [{**plain, "files": [{"filename": "scripts/queue_rows.py", "previous_filename": "scripts/pr_queue.py"}]}], {}
    yield "a child re-pointed already", cases, {"rebased": {child["pr"]["number"]}}
    for how, answer, gone in (("a parent closed unmerged", {base: {**child["parent"], "merged": False}}, False),
                              ("a fork's parent", {base: {**child["parent"], "head": {"ref": base, "repo": {"full_name": "fork/yi"}}}}, False),
                              ("no parent PR", {base: None}, False), ("a deleted base", {base: None}, True),
                              ("an unreadable parent", {base: {"message": "500 database is locked"}}, False)):
        yield how, [child], {"parents": answer, "gone": gone}
    for refusal in ("base", "update"):
        yield f"a refused {refusal}", [{**child, "refuse": (refusal,)}], {}
    yield "two PRs on one head", [plain, {**plain, "pr": {**plain["pr"], "number": 10**6}}], {}
    yield "an unreadable parent and a hung status read", [child], {"parents": {base: {"message": "500 database is locked"}},
                                                                   "hang": (f"commits/{child['pr']['head']['sha']}",)}
    yield "the round authors unread", cases, {"hang": ("user",), "env": {"YI_ROUND_AUTHORS": ""}}
    yield "a closed stdout at the tally", cases, {"broken": "queue: state written"}
    yield "a closed stdout at a refused write's line", cases, {"refuse": {"/statuses/"}, "broken": "queue: no state"}
    yield "a refused state write", cases, {"refuse": {f"/statuses/{plain['pr']['head']['sha']}"}}
    yield "an unreadable parent whose line cannot be printed", [child, plain], {"parents": {base: {"message": "500 base verrouillée"}},
                                                                               "stdout": "ascii"}
    yield "an interrupt in the parent read", [child, plain], {"interrupt": ("pulls/main/",)}


def hung(answer, words, stops=()):
    """`answer`, but a call on a path holding one of `words` raises as an fgj call that timed out does, and one holding
    one of `stops` as an interrupt does."""
    def call(method, path, payload=None, timeout=None):
        if any(word in path for word in stops):
            raise KeyboardInterrupt(path)
        if any(word in path for word in words):
            raise subprocess.TimeoutExpired(["fgj", "api", path], timeout or 0)
        return answer(method, path, payload, timeout)
    return call


# (QUEUE_ROWS, STATE_REPORT) for a first and a second tick; the last turns the rows off under a `yi/would` the first wrote.
SWITCHES = ((("shadow", "off"),) * 2, (("on", "off"),) * 2, (("on", "on"),) * 2, (("off", "on"),) * 2, (("shadow", "on"), ("off", "on")))


# Incident: the rows cases aged their recorded moments against the real clock, each half reading it on its own, so a
# run that crossed an hour of some PR's age between the live tick and the program wrote two `yi/state`s and went red.
ROWS_NOW = 1796256000.0


def rows_cases(off="", quick=False):
    """Each rows moment, under each switch the job reads, for two ticks: the live tick and this program write the same
    bytes, both on the one clock ROWS_NOW (2026-12-03T00:00Z, after every recorded moment). `quick` runs the two recorded
    sets under every switch on, which a refute tries before the rest."""
    bad = []
    cases, parked = json.loads(ROWS.read_text()), json.loads(PARKED.read_text())
    for name, moment, given in list(rows_variants(cases, parked))[:2 if quick else None]:
        for ticks in SWITCHES[2:3] if quick else SWITCHES:
            sides = []
            for tick in (old_tick, functools.partial(new_tick, off=off), functools.partial(frozen_tick, off=off)):
                kept = {k: v for k, v in given.items() if k not in ("hang", "env", "broken", "interrupt", "stdout")}
                answer, writes = hung(q.rows_forge(moment, **kept)[0], given.get("hang", ()), given.get("interrupt", ())), []
                for rows, report in ticks:
                    with world({"MERGE_QUEUE": "off", "QUEUE_ROWS": rows, "STATE_REPORT": report, **given.get("env", {})}, answer, writes), \
                            mock.patch.object(time, "time", lambda: ROWS_NOW), breaking(given.get("broken")), \
                            mock.patch.object(sys.modules[__name__], "STDOUT", given.get("stdout", "utf-8")):
                        tick(answer, writes)
                sides.append(writes)
            bad += apart(name, f"{name} under (QUEUE_ROWS, STATE_REPORT) {ticks}", *sides)
    return bad


def beat_cases():
    """The recorded job records every half hour across their fortnight: both sides open, leave and close one alarm alike."""
    recs, when, bad = json.loads(JOBS.read_text()), pr_review.when, []
    start, end = when(min(r["created_at"] for r in recs)), when(max(r["updated_at"] for r in recs)) + 4 * 3600
    worlds = ([], [])

    def forge_of(issues):
        def answer(method, path, payload=None, timeout=None):
            rest = path.split("/", 3)[3]
            if rest.startswith("actions/tasks"):
                t = issues[0]
                seen = [dict(r, status=r["status"] if when(r["updated_at"]) <= t else "running") for r in recs if when(r["created_at"]) <= t]
                return {"workflow_runs": sorted(seen, key=lambda r: r["created_at"], reverse=True) if rest.endswith("page=1") else []}
            if rest.startswith("pulls?state=open"):
                return []
            if rest.startswith("issues?state=open"):
                return [i for i in issues[1:] if i["state"] == "open"] if rest.endswith("page=1") else []
            if rest.startswith("labels?"):
                return [{"name": "area:forge-ci", "id": 5}] if rest.endswith("page=1") else []
            if method == "POST":
                issues.append({**payload, "number": 9, "state": "open", "user": {"login": pr_review.BOT}})
                return issues[-1]
            if method == "PATCH":
                issues[-1].update(payload)
                return issues[-1]
            raise AssertionError(f"the heartbeat asked {method} {path}")
        return answer
    sides = [[0.0], [0.0], [0.0]]
    for t in range(int(start), int(end), 1800):
        got = []
        for side, tick in zip(sides, (old_tick, new_tick, frozen_tick)):
            side[0], writes = t, []
            answer = forge_of(side)
            with world({"MERGE_QUEUE": "off", "QUEUE_ROWS": "on", "STATE_REPORT": "off"}, answer, writes), \
                    mock.patch.object(time, "time", lambda: t):
                tick(answer, writes)
            got.append(writes)
        bad += apart("heartbeat", f"the heartbeat at {t}", *got)
    return bad + ([] if any(len(s) > 1 for s in sides) and sides[0][1:] == sides[1][1:] == sides[2][1:] else [f"the alarm worlds read {sides}"])


BLOCKING = [{"lens": "reuse", "severity": "high", "claim": "c", "path": "a.py", "line": 1, "quote": "x = 1"}]


def dates(clock):
    """The git environment that dates every commit at `clock`, so two worlds built alike hold the same shas."""
    return {"GIT_AUTHOR_DATE": f"@{clock} +0000", "GIT_COMMITTER_DATE": f"@{clock} +0000"}


@contextlib.contextmanager
def scenario(specs, clock=None, shared=False, red=None, refused_base=False, stall=None, deaf=None, late=None, unpulled=(), lost=(), broken=None):
    """A real origin and checkout behind a stand-in forge for the tick's own decisions, its commits made at `clock` so two
    built alike are alike. `specs` maps a PR number to how it stands: `by` who added `queue` (the owner by default), `user`
    its author, `base`, `labels` beside `queue`, `queued` (no `queue` when false), `draft`, `round` (clean, blocked, lost,
    or older: clean on a head main has since been merged into), `gate` (green or none), and `in_main`. `stall` makes every
    fetch naming that ref time out, `deaf` maps a PR to the comments listings answered before the rest go unanswered,
    `late` blocks that PR's round once the candidate is pushed, `unpulled` PRs answer no read of themselves, `lost` PRs no
    timeline, and `broken` closes stdout at a line starting so."""
    deaf = dict(deaf or {})
    with tempfile.TemporaryDirectory(prefix="yi-queue-program-scenario-") as tmp, mock.patch.dict(os.environ, {} if clock is None else dates(clock)):
        tmp = pathlib.Path(tmp)
        root, origin = tmp / "w", tmp / "origin.git"
        sh = lambda *a: subprocess.run(("git", "-C", str(root), "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", *a),
                                       capture_output=True, text=True, check=False)
        subprocess.run(("git", "init", "-q", "--bare", "-b", "main", str(origin)), check=True)
        subprocess.run(("git", "clone", "-q", str(origin), str(root)), capture_output=True, check=True)
        (root / "seed.txt").write_text("seed\n")
        if shared:
            (root / "shared.txt").write_text("base\n")
        sh("add", "."), sh("commit", "-qm", "seed"), sh("push", "-q", "origin", "HEAD:main"), sh("fetch", "-q", "origin", "main")
        base = sh("rev-parse", "HEAD").stdout.strip()
        prs, notes, events = {}, {}, {}
        for n, spec in specs.items():
            sh("checkout", "-q", "--detach", base)
            (root / ("shared.txt" if shared else f"pr-{n}.txt")).write_text(f"pr {n}\n")
            sh("add", "."), sh("commit", "-qm", f"pr {n}")
            reviewed = head = sh("rev-parse", "HEAD").stdout.strip()
            if spec.get("round") == "older" or spec.get("in_main"):
                sh("fetch", "-q", "origin", "main"), sh("checkout", "-q", "--detach", "origin/main")
                if spec.get("in_main"):
                    sh("merge", "-q", "--no-ff", "-m", f"merge {n}", head)
                else:
                    (root / f"main-{n}.txt").write_text("main moved\n"), sh("add", "."), sh("commit", "-qm", f"main moves under {n}")
                sh("push", "-q", "origin", "HEAD:main")
                if spec.get("round") == "older":
                    sh("checkout", "-q", "--detach", reviewed), sh("merge", "-q", "--no-ff", "-m", "main into the branch", "origin/main")
                    head = sh("rev-parse", "HEAD").stdout.strip()
            sh("push", "-q", "origin", f"{head}:refs/pull/{n}/head")
            title = f"{forge_pr.DRAFT if spec.get('draft') else ''}PR {n}"
            prs[n] = {"number": n, "title": title, "body": "", "state": "open", "user": {"login": spec.get("user", "jack")},
                      "labels": [{"name": name} for name in ((q.LABEL,) if spec.get("queued", True) else ()) + tuple(spec.get("labels", ()))],
                      "base": {"ref": spec.get("base", "main")},
                      "head": {"sha": head, "ref": f"topic-{n}", "repo": {"full_name": "apex/yi"}}, "mergeable": True, "updated_at": "2026-11-01T00:00:00Z"}
            kind = spec.get("round", "clean")
            notes[n] = [{"id": 100 + n, "user": {"login": pr_review.BOT}, "created_at": "2026-11-01T00:00:00Z",
                         "body": pr_review.render(1, n, reviewed, base, BLOCKING if kind == "blocked" else [], 0, None, pr_review.MODE,
                                                  unanswered=("reuse lens",) if kind == "lost" else ())}]
            events[n] = [{"type": "label", "label": {"name": q.LABEL}, "user": {"login": spec.get("by", "jack")}, "body": "1",
                          "created_at": f"2026-11-01T00:00:{n:02d}Z"}]
        if refused_base:
            sh("fetch", "-q", "origin", "main"), sh("checkout", "-q", "--detach", "origin/main")
            sh("commit", "-q", "--allow-empty", "-m", f"a landed candidate\n\nQueue base {prs[min(prs)]['head']['sha']}.")
            sh("push", "-q", "origin", "HEAD:main", f"HEAD:refs/heads/{q.CANDIDATE}")
        green = [{"context": f"pr / {job} (pull_request)", "status": "success"} for job in (*q.LANES, "title")]

        posted = {}

        def statuses(sha):
            return [s for s in gate(sha) if s["context"] not in {p["context"] for p in posted.get(sha, [])}] + posted.get(sha, [])

        def gate(sha):
            if pr := next((pr for pr in prs.values() if pr["head"]["sha"] == sha), None):
                return [] if specs[pr["number"]].get("gate") == "none" else green
            body = sh("log", "-1", "--format=%B", sha).stdout
            fork = q.FORK.findall(body)
            subjects = sh("log", "--first-parent", "--format=%s", f"{fork[-1]}..{sha}").stdout if fork else ""
            reds = red is not None and f"(#{red}) from " in subjects
            return green[:-2] + [{**green[-2], "status": "failure" if reds else "success"}, green[-1]]

        issues = []

        def answer(method, path, payload=None, timeout=None):
            # Invariant: the forge answers each read with fresh JSON, so no caller holds an object a later write changes.
            return json.loads(json.dumps(served(method, path, payload)))

        def served(method, path, payload):
            rest, first = path.split("/", 3)[3], lambda rows: rows if path.endswith("page=1") else []
            if rest.startswith("pulls?state=open"):
                return first([pr for pr in prs.values() if pr["state"] == "open"])
            if rest.startswith("labels?"):
                return first([{"name": q.LABEL, "id": 1}, {"name": "autofix", "id": 2}, {"name": "area:forge-ci", "id": 5}])
            if rest.startswith("commits/"):
                return {"statuses": statuses(rest.split("/")[1])}
            if rest.startswith("statuses/") and method == "POST":
                sha = rest.split("/")[1]
                posted[sha] = [s for s in posted.get(sha, []) if s["context"] != payload["context"]] + [
                    {"context": payload["context"], "status": payload["state"], "description": payload["description"]}]
                return payload
            if rest.startswith("branches/") and method == "DELETE":
                sh("push", "-q", "origin", "--delete", q.CANDIDATE)
                return {"message": ""}
            if rest.startswith("actions/tasks"):
                return {"workflow_runs": []}
            if rest.startswith("issues?state=open"):
                return first(issues)
            if rest == "issues" and method == "POST":
                issues.append({**payload, "number": 99, "state": "open", "user": {"login": pr_review.BOT}})
                return issues[-1]
            n, tail = re.match(r"(?:pulls|issues)/(\d+)(.*)", rest).groups()
            pr, n = prs[int(n)], int(n)
            if tail == "" and method == "GET":
                return {"message": "500 database is locked"} if n in unpulled else pr
            if tail == "" and method == "PATCH":
                return pr.update(payload) or pr
            if tail.startswith("/comments?") and n in deaf:
                deaf[n] -= path.endswith("page=1")
                return None if deaf[n] < 0 else first(notes[n])
            if tail.startswith("/comments?"):
                return first(notes[n])
            if tail == "/comments":
                notes[n].append({"id": 1000 + len(notes[n]), "user": {"login": pr_review.BOT}, "body": payload["body"], "created_at": "2026-11-02T00:00:00Z"})
                return notes[n][-1]
            if tail.startswith("/timeline?"):
                return None if n in lost else first(events[n])
            if tail.startswith("/files?"):
                return first([{"filename": f"pr-{n}.txt"}])
            if tail == "/labels":
                pr["labels"].append({"name": {1: q.LABEL, 2: "autofix"}[payload["labels"][0]]})
                return []
            if tail.startswith("/labels/"):
                gone = {"1": q.LABEL, "2": "autofix"}[tail.rsplit("/", 1)[1]]
                pr["labels"] = [label for label in pr["labels"] if label["name"] != gone]
                return {"message": ""}
            if tail.startswith("/update"):
                return {"message": ""}
            raise AssertionError(f"the scenario asked {method} {path}")
        merges, real = functools.partial(pr_review.merges_since, repo=root), gitrun.run

        def stalled(command, **options):
            if stall and str(root) in command and "fetch" in command and stall in command:
                raise subprocess.TimeoutExpired(command, gitrun.SECS)
            if late and verb(command) == "push" and any(str(arg).endswith(f"refs/heads/{q.CANDIDATE}") for arg in command):
                notes[late].append({**notes[late][0], "id": 901, "body": pr_review.render(2, late, prs[late]["head"]["sha"], base, BLOCKING, 0, None,
                                                                                          pr_review.MODE)})
            return real(command, **options)
        with breaking(broken), mock.patch.object(gitrun, "run", stalled), mock.patch.object(q, "ROOT", root), mock.patch.object(forge_pr, "ROOT", root), mock.patch.object(pr_review, "merges_since", merges), \
                mock.patch.object(q, "record_main", lambda root=None: True), mock.patch.object(q, "record_candidate", lambda candidate: (candidate, True)):
            yield answer, {"prs": prs, "notes": notes, "base": base, "root": str(tmp), "deaf": deaf}


# (name, PR specs, scenario keywords, the job's switches, ticks at most, what happens between ticks)
SCENARIOS = (
    ("a green batch of four", {n: {} for n in (1, 2, 3, 4)}, {}, {}, 8, None),
    ("a batch of four with #4 red", {n: {} for n in (1, 2, 3, 4)}, {"red": 4}, {}, 12, None),
    ("two PRs on one line", {1: {}, 2: {}}, {"shared": True}, {}, 8, None),
    ("a lone red PR", {1: {}}, {"red": 1}, {}, 5, None),
    ("dequeues and the eligibility filters", {1: {}, 2: {"round": "blocked"}, 3: {"labels": ("autofix:failed",)}, 4: {"gate": "none"},
                                               5: {"round": "older"}, 6: {"round": "lost"}}, {}, {}, 6, None),
    ("a head already in main", {1: {"in_main": True}}, {}, {}, 3, None),
    ("a member's round lost after the build", {1: {}, 2: {}}, {}, {}, 5,
     lambda at, w: at == 0 and w["notes"][1].append({"id": 900, "user": {"login": pr_review.BOT}, "created_at": "2026-11-03T00:00:00Z",
                                                      "body": pr_review.render(2, 1, w["prs"][1]["head"]["sha"], w["base"], [], 0, None,
                                                                               pr_review.MODE, unanswered=("reuse lens",))})),
    ("bot labels under rows on", {1: {"by": pr_review.BOT}, 2: {"by": pr_review.BOT, "user": "someone"}}, {}, {"QUEUE_ROWS": "on"}, 6, None),
    ("a bot label under rows off", {1: {"by": pr_review.BOT}}, {}, {}, 3, None),
    ("a shadow queue that announced its landing", {1: {}, 2: {}}, {}, {"MERGE_QUEUE": "shadow"}, 5, None),
    ("a candidate in main under a refused base", {1: {"round": "blocked"}, 2: {}}, {"refused_base": True},
     {"QUEUE_ROWS": "shadow", "STATE_REPORT": "on"}, 2, None),
    ("a fetch of main that times out", {1: {}, 2: {"round": "blocked"}}, {"stall": "main"}, {"QUEUE_ROWS": "on"}, 1, None),
    ("a comments listing unanswered", {1: {}}, {"deaf": {1: 0}}, {}, 1, None),
    ("a dequeue before an unanswered comments listing", {1: {"round": "blocked"}, 2: {}}, {"deaf": {2: 0}}, {}, 1, None),
    ("a comments listing unanswered when the round is read", {1: {}}, {"deaf": {1: 1}}, {}, 1, None),
    ("a queued PR on a deleted base, its round older than its head", {1: {"base": "gone", "round": "older"}, 2: {}}, {}, {}, 2, None),
    ("a round on its head and a fetch of that head that times out", {1: {}}, {"stall": "refs/pull/1/head"}, {}, 1, None),
    ("a bot's label on a pull request that cannot be read", {1: {"by": pr_review.BOT}}, {"unpulled": (1,)}, {"QUEUE_ROWS": "on"}, 1, None),
    ("a closed stdout before the dispatch", {1: {}}, {"broken": "queue: build"}, {}, 1, None),
    ("a line said in the enqueue order before a later timeline fails", {1: {"by": pr_review.BOT}, 2: {}}, {"unpulled": (1,), "lost": (2,)},
     {"QUEUE_ROWS": "on"}, 1, None),
    ("a round blocked while the candidate is pushed", {1: {}, 2: {"draft": True, "queued": False}}, {"late": 2}, {"QUEUE_ROWS": "on"}, 1, None),
)


# Scenarios where both sides rightly write nothing: a named refute is what shows each one sees its filter.
QUIET = ("a head already in main", "a bot label under rows off")


def scenario_cases(only=None, first=False):
    """The queue's git scenarios, each built twice alike on one clock a minute a tick: in one the shadow's path then the
    live tick, as on the forge, in the other `run` alone. `run` must match the live tick in every byte and the shadow's
    path in its writes; `first` stops at the first difference."""
    bad = []
    for name, specs, given, switches, ticks, between in SCENARIOS:
        if only and name not in only:
            continue
        start, landed, got = int(time.time()), 0, {old_tick: [], new_tick: [], frozen_tick: []}
        for ticking in ((frozen_tick, old_tick), (new_tick,)):
            with scenario(specs, start, **given) as (answer, w):
                for at in range(ticks if old_tick in ticking else len(got[old_tick])):
                    clock = start + 60 * (at + 1)
                    for tick in ticking:
                        writes = []
                        with world({"MERGE_QUEUE": "on", "QUEUE_ROWS": "off", "STATE_REPORT": "off", **switches}, answer, writes, holds=False), \
                                mock.patch.object(time, "time", lambda: clock), mock.patch.dict(os.environ, dates(clock)):
                            if tick is frozen_tick:
                                # Invariant: the shadow's path spends none of a budgeted answer the live tick is meant to meet.
                                spent = dict(w["deaf"])
                                frozen_tick(answer, writes, now=clock, answers=lambda *a: stub(*a[:3]))
                                w["deaf"].update(spent)
                            else:
                                tick(answer, writes)
                        got[tick].append(writes)
                    if between:
                        between(at, w)
                    if old_tick in ticking:
                        landed += sum(row[0] in ("push", "POST", "DELETE", "stopped") for row in got[old_tick][-1][0])
                        if not got[old_tick][-1][0]:
                            break
        for at, sides in enumerate(zip(got[old_tick], got[new_tick], got[frozen_tick])):
            bad += apart(name, f"{name}, tick {at}", *sides)
            if bad and first:
                return bad
        if not landed and name not in QUIET:
            bad.append(f"{name} wrote nothing, so it compared nothing")
    return bad


def stepped_cases():
    """A machine slow enough that the real clock steps an hour between the live tick and the program changes nothing in
    the rows differential, whose `yi/state` words carry ages in hours: both halves read ROWS_NOW."""
    clock, here = [time.time()], sys.modules[__name__]

    def late(half):
        def run(*args, **options):
            clock[0] += 3600
            return half(*args, **options)
        return run
    with mock.patch.object(here, "new_tick", late(new_tick)), mock.patch.object(here, "old_tick", late(old_tick)), \
            mock.patch.object(here, "frozen_tick", late(frozen_tick)), mock.patch.object(time, "time", lambda: clock[0]):
        found = rows_cases(quick=True)
    return [f"with the clock stepped between the halves: {line}" for line in found]


def clock_cases():
    """A known difference, explained: the shadow's path decides on the clock it read its snapshot at, the live report on
    the clock after the tick's own acts, minutes later. Held a day apart, the two differ in `yi/state` rows and nothing else."""
    cases = json.loads(ROWS.read_text())
    t = max(pr_review.when(c["pr"]["updated_at"]) for c in cases) + 60
    sides = []
    for tick in (old_tick, functools.partial(frozen_tick, now=t)):
        answer, *_ = q.rows_forge(cases)
        writes = []
        with world({"MERGE_QUEUE": "off", "QUEUE_ROWS": "shadow", "STATE_REPORT": "on"}, answer, writes), mock.patch.object(time, "time", lambda: t + 86400):
            tick(answer, writes)
        sides.append(writes[0])
    apart = [row for row in sides[0] + sides[1] if (row in sides[0]) != (row in sides[1])]
    if not apart or [row for row in apart if (row[2] or {}).get("context") != q.STATE]:
        return [f"a day between the clocks moved {apart}, not some `yi/state` rows alone"[:900]]
    return []


def list_cases():
    """The shadow's path over a list: after a tick act that fails, none of the report's acts the list holds is done, and
    the heartbeat's still is."""
    with scenario({1: {}}) as (answer, _), world({"MERGE_QUEUE": "on", "QUEUE_ROWS": "on", "STATE_REPORT": "on"}, answer, [[]], holds=False):
        acts = reconcile(read())
        with recording(answer) as writes, mock.patch.dict(DO, {"tick": refused}), contextlib.suppress(RuntimeError):
            perform(acts)
    after = [act.kind for act in acts][[act.kind for act in acts].index("tick"):]
    if "status" not in after or "beat" not in after:
        return [f"the list held no report and heartbeat after its tick to skip and keep: {after}"]
    if [row for row in writes if "/statuses/" in str(row[1])] or not [row for row in writes if str(row[1]).endswith("/issues")]:
        return [f"after its tick act failed the list path wrote {writes}"[:900]]
    return []


def decision_cases(off=""):
    """`pr_queue`'s hand cases: each candidate observation through `step` and the rules table, each facts through both state readers."""
    bad = [f"{obs} read {q.step(obs)[0]} live and {(RULES.first(obs, off) or (0, 0, 'none'))[2]} here"
           for obs in ({**q.OBS, **change} for _, change, _ in q.CASES) if q.step(obs)[0] != (RULES.first(obs, off) or (0, 0, "none"))[2]]
    for _, change in q.STATE_CASES:
        facts = {**q.FACTS, **change}
        if q.state_of(facts)[0] != state(facts, off)[0]:
            bad.append(f"{change} read {q.state_of(facts)[0]} live and {state(facts, off)[0]} here")
    return bad


def unreached_cases():
    """The program cannot reach the forge: a frozen snapshot decides with every transport and git refusing, a fact it
    lacks is Unread past every handler, and the recorder sends no write to the transport and refuses the live checkout."""
    bad, cases = [], json.loads(ROWS.read_text())
    answer, *_ = q.rows_forge(cases)
    asked = {}

    def kept(method, path, payload=None, timeout=None):
        if method != "GET":
            raise AssertionError(f"a write reached the forge: {method} {path}")
        asked[path] = answer(method, path, payload, timeout)
        return asked[path]
    with world({"MERGE_QUEUE": "off", "QUEUE_ROWS": "on", "STATE_REPORT": "on"}, kept, [[]]):
        snap = read()
        live = [(a.kind, a.pr and a.pr["number"], repr(a.what)) for a in reconcile(snap)]
        with mock.patch.object(forge_pr, "fgj_api", refused), mock.patch.object(gitrun, "run", refused), mock.patch.object(forge, "fgj", refused):
            frozen = [(a.kind, a.pr and a.pr["number"], repr(a.what)) for a in reconcile(snap)]
        if frozen != live or not live:
            bad.append(f"a frozen snapshot decided {frozen}, not {live}")
        lacking = dataclasses.replace(snap, answers={k: v for k, v in snap.answers.items() if k[0] != "timeline"})
        try:
            reconcile(lacking)
            bad.append("a snapshot without its timelines decided anyway")
        except Unread:
            pass
        unasked = []
        # The executor's own fresh reads (a head re-read before a label write) are answered; a write never is.
        replay = lambda method, path, payload=None, timeout=None: answer(method, path, payload, timeout) if method == "GET" else unasked.append(path)
        with mock.patch.object(forge_pr, "fgj_api", replay), recording() as writes:
            perform(reconcile(snap))
        if unasked or not [w for w in writes if w[0] == "POST"]:
            bad.append(f"the recorder sent the writes {unasked} to the transport and kept {writes}")
        with recording():
            try:
                q.git("status", cwd=LIVE)
                bad.append("the recorder ran git in the live checkout")
            except RuntimeError:
                pass
    return bad


def shadow_cases():
    """`shadow` asks the forge nothing past its snapshot. With `forge.fgj` itself faked (the transport under `forge.api`), the
    snapshot's reads are answered, an act that needs a fresh read the snapshot lacks is `unread`, and no write and no
    later read reaches fgj."""
    answer, *_ = q.rows_forge(json.loads(ROWS.read_text()))
    reached, done, real_read = [], [], read

    def fgj(command, *, timeout, input=None, **options):
        method, path = command[command.index("-X") + 1], command[command.index("-X") + 2]
        if method != "GET" or done:
            reached.append((method, path))
            return subprocess.CompletedProcess(command, 1, "", "refused")
        got = answer(method, path, json.loads(input) if input else None, timeout)
        return subprocess.CompletedProcess(command, 1 if got is None else 0, "" if got is None else json.dumps(got), "HTTP 404" if got is None else "")
    env = {"YI_ROUND_AUTHORS": "yi-bot,jack", "MERGE_QUEUE": "off", "QUEUE_ROWS": "on", "STATE_REPORT": "on"}
    with mock.patch.object(forge, "fgj", fgj), mock.patch.object(forge_pr, "fgj_api", forge.api), mock.patch.object(forge_pr, "repo", lambda: "apex/yi"), \
            mock.patch.object(pr_review, "holds_for", lambda number, base="main": pr_review.on_head), mock.patch.dict(os.environ, env), \
            mock.patch.object(sys.modules[__name__], "read", lambda: (real_read(), done.append(1))[0]), contextlib.redirect_stdout(io.StringIO()):
        _, acts, writes = shadow()
    kinds = {row[0] for row in writes}
    if reached or "stopped" in kinds or "POST" not in kinds or not [row for row in writes if row[0] == "unread" and row[1] in ("enqueue", "promote", "repoint")]:
        return [f"shadow over a faked fgj reached it with {reached} and wrote {writes}"[:900]]
    return []


def allow_cases():
    """Under recording git runs only inside the scratch clone, on a local remote: a path under the live checkout, a
    command with no directory, a forge URL and a GIT_DIR are each refused. A checkout of its own whose origin is the
    forge's URL, as the queue job's is, gives the scratch clone that checkout for its remote, and it answers for main."""
    bad = []
    with scenario({}):
        subprocess.run(("git", "-C", str(q.ROOT), "remote", "set-url", "origin", "https://git.example.invalid/apex/yi.git"), check=True)
        bad += allowed(q.ROOT)
    return bad


def allowed(checkout):
    bad = []
    with recording():
        scratch = q.ROOT
        for command, env, how in (((str(LIVE / "docs"), "status"), None, "a directory inside the live checkout"),
                                  ((str(LIVE), "status"), None, "the live checkout"),
                                  ((str(scratch), "fetch", "-q", "https://git.example.invalid/apex/yi.git", "main"), None, "a forge URL"),
                                  ((str(scratch), "status"), {**os.environ, "GIT_DIR": str(LIVE / ".git")}, "a GIT_DIR")):
            try:
                gitrun.run(("git", "-C", *command), timeout=gitrun.SECS, env=env)
                bad.append(f"the recorder ran git on {how}")
            except RuntimeError:
                pass
        try:
            gitrun.run(("git", "status"), timeout=gitrun.SECS)
            bad.append("the recorder ran git with no directory, in the process's own")
        except RuntimeError:
            pass
        if gitrun.run(("git", "-C", str(scratch), "rev-parse", "origin/main"), timeout=gitrun.SECS).returncode:
            bad.append("the scratch clone did not answer for its own main")
        url = gitrun.run(("git", "-C", str(scratch), "remote", "get-url", "origin"), timeout=gitrun.SECS, text=True).stdout.strip()
        if url != str(checkout):
            bad.append(f"the scratch clone's remote is {url}, not the checkout it was cloned from")
    return bad


def mutated(target, old, new):
    """The patches putting a copy of `target` (a function or `Class.method` here) with `old` replaced by `new` in its place."""
    owner, name = (globals()[target.split(".")[0]], target.split(".")[1]) if "." in target else (sys.modules[__name__], target)
    source = textwrap.dedent(inspect.getsource(getattr(owner, name)))
    if old not in source:
        raise ValueError(f"the mutant of {target} names text it does not hold: {old!r}")
    scope = dict(globals())
    exec(source.replace(old, new, 1), scope)
    patches = [mock.patch.object(owner, name, scope[name])]
    patches += [mock.patch.dict(READS, {kind: scope[name]}) for kind, read in READS.items() if read is getattr(owner, name)]
    return patches


# The program's own decisions, each with a planted bug and the case that must see it: (decision, function, text, bug, case).
MUTANTS = (
    ("a queued PR blocked or given up on leaves the queue", "tick_acts", 'yield Act("dequeue", pr, reason)', "pulls.append(pr)",
     "dequeues and the eligibility filters"),
    ("main is fetched before the listing", "tick_acts", 'snap.get("fetch")\n    every', "every", "a fetch of main that times out"),
    ("a head already in main is skipped", "tick_acts", 'if problem is None and snap.get("in_main", head):', "if False:", "a head already in main"),
    ("shadow skips a landing it announced", "tick_acts", 'if problem is None and snap.queue == "shadow" and snap.get("said", pr["number"], head):',
     "if False:", "a shadow queue that announced its landing"),
    ("a candidate under a refused base stops the tick", "tick_acts", 'if found["base"] is None:', "if False:", "a candidate in main under a refused base"),
    ("a member whose round no longer holds makes the candidate stale", "tick_acts", 'lambda number, pr: snap.get("unreviewed", number, also=(pr,))',
     "lambda number, pr: []", "a member's round lost after the build"),
    ("a candidate's retries come from its body", "read_candidate", '"retries": int(retries[-1]) if retries else 0}', '"retries": 0}',
     "a lone red PR"),
    ("`yi/state` is written only under STATE_REPORT", "pr_acts", "(q.STATE, snap.report and q.describe(", "(q.STATE, q.describe(", "rows"),
    ("`yi/would` is written only under QUEUE_ROWS", "pr_acts", '(q.WOULD, snap.rows != "off" and q.would_text(', "(q.WOULD, q.would_text(",
     "rows"),
    ("a row's act is taken only under QUEUE_ROWS on", "pr_acts", 'if act and snap.rows == "on":', "if act:", "rows"),
    ("the report runs after a tick", "deciding", 'if snap.report or snap.rows != "off":',
     'if not ticking and (snap.report or snap.rows != "off"):', "bot labels under rows on"),
    ("any failure in the tick still runs the heartbeat", "deciding", 'except (Exception, SystemExit) as err:\n        yield Act("stop"',
     'except SystemExit as err:\n        yield Act("stop"', "a fetch of main that times out"),
    ("the heartbeat runs only under QUEUE_ROWS on", "beat_acts", 'if snap.rows != "on":', "if False:", "a green batch of four"),
    ("a failed tick act stops all but the heartbeat", "perform", "(failed is not None or number in skipped", "(number in skipped", "list"),
    ("a line that cannot be printed stops the tick", "perform", 'if act.kind in TICK or act.kind in ("say", "tally") and act.pr is None:',
     "if act.kind in TICK:", "a closed stdout before the dispatch"),
    ("the heartbeat runs after a failed tick act", "perform", 'if act.kind not in ("beat", "say", "tally") and (', "if (", "a fetch of main that times out"),
    ("a stopped tick exits nonzero", "run", "perform(acts_of(snap, off))", "with contextlib.suppress(Exception, SystemExit): perform(acts_of(snap, off))",
     "a fetch of main that times out"),
)


def mutant_case(index):
    """The differential with one planted bug: the failures its case finds, which must not be none."""
    name, target, old, new, case = MUTANTS[index]
    patches = mutated(target, old, new)
    forge.FENCED.clear()
    with contextlib.ExitStack() as stack, mock.patch.object(forge, "fgj", refused), forge.fenced():
        for patch in patches:
            stack.enter_context(patch)
        found = rows_cases() if case == "rows" else list_cases() if case == "list" else scenario_cases(only=(case,), first=True)
    return found + [f"a case reached for the forge with no stand-in: {call}" for call in forge.FENCED]


def scenarios_alone(name):
    forge.FENCED.clear()
    with mock.patch.object(forge, "fgj", refused), forge.fenced():
        try:
            with forge.watched():
                found = scenario_cases(only=(name,))
        except SystemExit:
            found = [f"{name} made a forge call with no timeout; its site is printed above"]
    return found + [f"a case reached for the forge with no stand-in: {call}" for call in forge.FENCED]


def selfcheck():
    import concurrent.futures, queue_program
    # Invariant: at most three processes, the machine's share for one check; each scenario and mutant is its own git world.
    # Incident: run as a script, a spawned worker loads this file as __mp_main__ and no planted bug reached its cases.
    with concurrent.futures.ProcessPoolExecutor(max_workers=3) as pool:
        scenarios = pool.map(queue_program.scenarios_alone, [name for name, *_ in SCENARIOS])
        mutants = pool.map(queue_program.mutant_case, range(len(MUTANTS)))
        with mock.patch.object(forge, "fgj", refused), forge.fenced():
            with forge.watched():
                bad = decision_cases() + rows_cases() + beat_cases() + unreached_cases() + allow_cases() + clock_cases() + list_cases() + stepped_cases()
            bad += shadow_cases()
            bad += [f"rule `{name}` off changes no outcome here" for name in RULES.refute(decision_cases)]
            bad += [f"state `{name}` off changes no outcome here"
                    for name in STATES.refute(lambda off: decision_cases(off) or rows_cases(off, quick=True) or rows_cases(off))]
        bad += [line for found in scenarios for line in found] + [f"a case reached for the forge with no stand-in: {call}" for call in forge.FENCED]
        bad += [f"{MUTANTS[i][0]}: planted wrong in {MUTANTS[i][1]}, and {MUTANTS[i][4]} did not see it" for i, found in enumerate(mutants) if not found]
    for line in bad:
        print(f"FAIL queue program selfcheck: {line}")
    if bad:
        return 1
    print("ok   queue program selfcheck")
    return 0


def main(argv):
    """The command: `run`, one live tick; `--selfcheck`; anything else is refused with 2."""
    if argv == ["run"]:
        return run(live())
    if "--selfcheck" not in argv:
        return 2
    with forge.sealed():
        return selfcheck()


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
