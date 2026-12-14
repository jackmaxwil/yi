#!/usr/bin/env python3
"""The fixer's pass as a program over a snapshot: every answer the live pass got from the forge and git, served in the
order it got them, and every act it would take (a forge write, a push, a fix or a filter handed to a worker) recorded
instead of made, so a shadow compares them with the live pass's on its tape.

    fixer_program.py compare <tape> <result>   one `just pr autofix` pass on the tape, decided again and compared
    fixer_program.py --selfcheck

It decides with pr_autofix's own code (`attempt`, `decide`, the stops, the shared-red table, the tier inputs) and copies
none of it. It runs nowhere live: in shadow it never launches a model, a worker, a gate or a checkout of pull request
code, never pushes and never writes to the forge (#2546). autofix.yml runs it under FIXER_SHADOW=on."""
import argparse, collections, contextlib, datetime, functools, io, json, os, pathlib, re, subprocess, sys, tempfile, time, types
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "scripts"), str(ROOT / "scripts/guardrails"), str(ROOT / "python/yi_sdk/src/yi_sdk/kit")]
import bot_meter, forge, forge_pr, gitrun, pr_autofix as a, pr_queue, pr_review as r, queue_program as qp, queue_shadow as qs, shadow, tape

# What a pass decides of one pull request: `attempt`'s return word, by the act it is. A fix's own verdict (pushed,
# failed, missed, declined, a hand-off from the worker, a rerun after a flake) is its worker's answer, not a decision.
DECISIONS = {"fork": "skip", "clean": "skip", "merged": "skip", "hold": "hold", "queued": "hold", "stopped": "stop",
             "recent": "defer", "wait": "defer", "waiting": "defer", "capped": "defer", "day-capped": "defer", "unread": "defer",
             "shared": "defer", "base-red": "defer", "rerun": "defer", "handoff": "defer", "moved": "defer", "error": "defer"}


class Refused(BaseException):
    """A launch from the shadow: a BaseException, so no handler that reads a failure as an answer hides it."""


class Launched(BaseException):
    """A fix handed to its worker: what follows in the attempt is that worker's outcome, read off the tape."""


def write_row(seam, command, given):
    """A forge or git call as the write row it is, or None for a read: an API call by method, path and body, any other
    `fgj` verb whole, a push by the ref it moves (its sha is a merge made where it ran)."""
    command = [str(part) for part in command]
    if seam == "fgj" and command[1:2] == ["api"]:
        method = command[command.index("-X") + 1] if "-X" in command else "GET"
        return None if method == "GET" else (method, command[command.index("-X") + 2], given)
    if seam == "fgj":
        return ("fgj", " ".join(command[1:]))
    if seam == "git" and "push" in command:
        return ("push", command[-1].rpartition(":")[2])
    return None


def launch_row(fields):
    """A worker launch as its row: the PR, what it runs and every input it was handed, never a prompt or a file."""
    got = {k: tape.scrub(str(v)) for k, v in fields.items()}
    return ("launch", f"#{got.get('pr', '')} {got.get('what', '')}", json.dumps({k: got[k] for k in sorted(got) if k not in ("pr", "what")}))


def is_fix(fields):
    return str(fields.get("what", "")).endswith(" fix")


def live_writes(rows):
    """The pass's writes and launches on the tape, in order. What follows a fix's launch until the pass says that PR's
    verdict is the worker's outcome (its comment, its labels, its push) and is left out, as the program leaves it."""
    out, fixing = [], False
    for row in rows:
        if row["seam"] == "said":
            fixing = False
        elif row["seam"] == "ask" and (is_fix(row.get("launch", {})) or " filter on " in str(row.get("launch", {}).get("what", ""))):
            out.append(launch_row(row["launch"]))
            fixing = is_fix(row["launch"])
        elif not fixing and (found := write_row(row["seam"], row["command"], row.get("input"))) and found not in out[-1:]:
            out.append(found)
    return out


def named(command):
    """A call as its unread row names it: an API call by method and path, so a clipped cell still shows which read."""
    parts = [str(part) for part in command]
    return f"{parts[parts.index('-X') + 1]} {parts[parts.index('-X') + 2].split('/', 3)[-1]}" if parts[:2] == ["fgj", "api"] and "-X" in parts else " ".join(parts)


SINCE = re.compile(r"since=(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ)")


class Desk(tape.Replay):
    """The snapshot: the tape's answers to the pass's calls, the n-th call of a kind answered as the live pass's n-th was,
    so a read after the pass's own write sees what the live one saw; the program's writes are recorded, answered as the
    live pass's same write was, or as done where it made none. `clock` is the live pass's: the time of the last answer."""

    def __init__(self, path):
        super().__init__(path)
        self.order, self.served, self.acts, self.muted, self.on, self.lacking = {}, {}, [], False, "pass", {}
        for row in self.rows:
            self.order.setdefault(tape.key(row["seam"], row["command"], row.get("input")), []).append(row)
        self.clock = self.start

    def nth(self, seam, command, given, env=None):
        at = tape.key(seam, tape.scrub([str(part) for part in command], env), tape.scrub(tape.as_text(given)[0], env))
        held, n = self.order.get(at) or self.order.get(self.near(at), []), self.served.get(at, 0)
        self.served[at] = n + 1
        row = held[min(n, len(held) - 1)] if held else None
        if row:
            self.clock = max(self.clock, row["at"])
            self.first[at] = row
        return row

    def answer(self, seam, command, given, options):
        found = write_row(seam, command, tape.scrub(tape.as_text(given)[0], options.get("env")))
        row = self.nth(seam, command, given, options.get("env"))
        if found and not self.muted and found not in self.acts[-1:]:
            self.acts.append(found)
        if found and row is None:
            return subprocess.CompletedProcess(command, 0, json.dumps({"id": 1, "number": 1}) if seam == "fgj" else "", "")
        try:
            return super().answer(seam, command, given, options)
        except tape.Untaped:
            self.lacking.setdefault(self.on, named(command))
            raise

    def near(self, at):
        """The taped read `at` names but for a `since=` a minute or less off: the live pass stamped it with its own second,
        which the program, on the clock of the answer before, can fall a second short of."""
        stamp = SINCE.search(at)
        if not stamp:
            return None
        when = lambda found: datetime.datetime.strptime(found.group(1), "%Y-%m-%dT%H:%M:%SZ").timestamp()
        close = [(abs(when(other) - when(stamp)), key) for key in self.order
                 if (other := SINCE.search(key)) and SINCE.sub("", key) == SINCE.sub("", at)]
        return min(close)[1] if close and min(close)[0] <= 60 else None

    def fact(self, seam, *key):
        row = self.nth(seam, [seam, *map(str, key)], None)
        if row is None:
            self.missed.append(f"{seam} {' '.join(map(str, key))}")
            self.lacking.setdefault(self.on, self.missed[-1])
            raise tape.Untaped(f"the tape holds no {seam} for {' '.join(map(str, key))}")
        return row

    def caught_up(self, said):
        """Each kind of call stands where the live pass's did at its word `said`: the reads made after a fix's launch, its
        cost footer and alarms among them, were the live pass's alone, and a later read is answered as its next was."""
        upto = next(i for i, row in enumerate(self.rows) if row is said)
        for at, n in collections.Counter(tape.key(row["seam"], row["command"], row.get("input")) for row in self.rows[:upto]).items():
            self.served[at] = max(self.served.get(at, 0), n)

    def launch(self, fields):
        if not self.muted:
            self.acts.append(launch_row(fields))
        self.muted = self.muted or is_fix(fields)


@contextlib.contextmanager
def no_launch():
    """No model, worker, gate, checkout of PR code, push or process from here: each seam one passes raises Refused."""
    def refuse(*args, **options):
        raise Refused("the fixer shadow reached a launch")
    seams = [(a, name) for name in ("fix", "attempt_fix", "fixed", "in_worker", "workspace", "conflicts", "make_clone", "push_head", "ready", "unready",
                                    "boxed", "handed_over", "worker_python", "lock_job", "run_filtered")]
    with contextlib.ExitStack() as stack:
        for owner, name in [*seams, (r, "ask"), (r, "sdk_call"), (r, "yi_bin"), (subprocess, "Popen")]:
            stack.enter_context(mock.patch.object(owner, name, refuse))
        yield


def clocked(now):
    """A datetime module whose `now` is `now()`, for the reads that name today: `time.time` alone does not move it."""
    class At(datetime.datetime):
        @classmethod
        def now(cls, tz=None):
            return datetime.datetime.fromtimestamp(now(), tz)
    return types.SimpleNamespace(**{k: getattr(datetime, k) for k in ("timezone", "timedelta", "date")}, datetime=At)


@contextlib.contextmanager
def over(desk):
    """The program's world: every forge and git call answered by the desk, the clock the live pass's, and each launch
    seam the desk's stand-in, inside `no_launch` so a seam left out still refuses."""
    real_attempt, real_push, filtering = a.attempt, a.push_head, [""]

    def fix(*args, **options):
        raise Launched()

    def conflicts(pr, repo=None, push=False):
        paths = desk.fact("conflicts", pr["number"], pr["head"]["sha"])["paths"]
        if push and not paths:
            # The merge's sha is the live clone's; its push is replayed whole, so each refusal sorts as the live one did.
            real_push(a.ROOT, pr["head"]["ref"], a.sh(a.ROOT, "git", "rev-parse", "FETCH_HEAD").stdout.strip(), pr["head"]["sha"])
        return paths

    def attempt(repo, pr, *args, **options):
        desk.on = f"#{pr['number']}"
        try:
            return real_attempt(repo, pr, *args, **options)
        except (Launched, tape.Untaped):
            # A read the tape lacks leaves this PR's own rows unread; the live word keeps the pass's later PRs comparable.
            desk.muted = False
            said = desk.fact("said", pr["number"])
            desk.caught_up(said)
            return said["said"]
        finally:
            desk.on = "pass"

    def ran(work, op, args, ends=None):
        # A filter the live pass could not run taped no answer, and its pass read that as a failure it moved past.
        row = desk.nth("ran", ["ran", filtering[0]], None)
        if row is None:
            raise RuntimeError("the live filter left no answer")
        return row["code"]

    def built():
        # A tape from before the pass taped its build reads as one that built.
        row = desk.nth("built", ["built"], None) or {"ok": True}
        if not row["ok"]:
            raise r.Unbuilt(101, ["cargo", "build", "-q", "-p", "yi-cli"], "", row.get("stderr") or "")
        return "/nonexistent/yi"

    def launch(fields):
        filtering[0] = fields.get("pr", "") if " filter on " in str(fields.get("what", "")) else filtering[0]
        desk.launch(fields)
    stand = {(forge, "fgj"): desk.fgj, (gitrun, "run"): desk.run, (a, "fix"): fix, (a, "conflicts"): conflicts, (r, "yi_bin"): built, (a, "attempt"): attempt,
             (a, "workspace"): lambda root, sha: contextlib.nullcontext(pathlib.Path("/nonexistent")), (a, "lock_job"): lambda root=None: None,
             (a, "in_worker"): ran, (tape, "launch"): launch,
             # Invariant: the shadow holds no token, so a lost row's seal is the one the live pass taped for it.
             (a, "signed"): lambda n, body: desk.fact("seal", n, a.digest([body]))["seal"],
             (a, "main_fails"): lambda clone: desk.fact("main-fails", clone)["fails"],
             (tape, "mark"): lambda *args, **fields: None, (time, "time"): lambda: desk.clock, (time, "monotonic"): lambda: desk.clock,
             (time, "sleep"): lambda secs: setattr(desk, "clock", desk.clock + secs),
             (a, "datetime"): clocked(lambda: desk.clock), (bot_meter, "datetime"): clocked(lambda: desk.clock)}
    readied = desk.nth("readied", ["readied"], None) or {"lanes": []}
    with no_launch(), contextlib.ExitStack() as stack:
        for (owner, name), value in stand.items():
            stack.enter_context(mock.patch.object(owner, name, value))
        stack.enter_context(mock.patch.dict(a.LACKS, {tuple(lanes.split(", ")): "" for lanes in readied["lanes"]}, clear=True))
        yield


def program(desk):
    """`just pr autofix` over the desk: the pass's own code, its acts on the desk."""
    said = io.TextIOWrapper(io.BytesIO(), write_through=True)
    with over(desk), contextlib.redirect_stdout(said):
        try:
            a.cmd_autofix(argparse.Namespace(number=None))
        except (Exception, SystemExit, Refused) as err:
            print(f"the pass ended early: {err}"[:300])
    said.seek(0)
    return said.buffer.getvalue().decode(errors="replace")


def act(at, payload, brief=False):
    if payload is None:
        return "—"
    if at[0] in ("launch", "push", "fgj"):
        return shadow.clip(" ".join(map(str, (*at, payload or ""))))
    body = json.loads(payload) if payload else {}
    return shadow.clip(f"{at[0]} {at[1].split('/', 3)[-1]} {body.get('body') or (json.dumps(body) if body else '')}")


def who(at):
    found = re.search(r"#(\d+)|/(?:issues|pulls)/(\d+)", str(at[1]))
    return f"#{found.group(1) or found.group(2)}" if found else "pass"


def compare(path):
    """One pass on the tape against the program over the same answers: (verdict, rows), each row (PR, head, live act,
    program act, verdict). A call the tape lacks makes the rows of the PR it was read for `unread`, every row when it was the
    pass's own; nothing is fetched and nothing is launched."""
    desk = Desk(path)
    told = [line for line in program(desk).splitlines() if line.strip()]
    rows = []
    for at, ours, theirs in shadow.differences(live_writes(desk.rows), desk.acts):
        unread = who(at) in desk.lacking or "pass" in desk.lacking
        shown, verdict = shadow.cells(at, ours, theirs, "unread" if unread else "differed", rows, act, (told or [""])[-1])
        rows.append([who(at), "", *shown, verdict])
    rows += [[name, "", "—", shadow.clip(f"unread: the tape holds no answer to {what}"), "unread"]
             for name, what in desk.lacking.items() if name not in {row[0] for row in rows}]
    return shadow.verdict_of(rows), list(dict.fromkeys(tuple(row) for row in rows + would_stop(path, desk.acts)))


def would_stop(path, acts):
    """Under FIXER_STOPS=shadow, what `on` would do otherwise on this pass: the program again over the same tape with the
    switch on, each act that differs a row read `explained: stops on`, so the day's table counts the evidence for turning
    it on and the pass's own verdict stays its own. A read only `on` makes reads as unread on that row."""
    if os.environ.get("FIXER_STOPS") != "shadow":
        return []
    desk = Desk(path)
    with mock.patch.dict(os.environ, {"FIXER_STOPS": "on"}):
        program(desk)
    gap = f" (unread: {desk.missed[0]})" if desk.missed else ""
    return [[who(at), "", act(at, ours), act(at, theirs) + gap, "explained: stops on"] for at, ours, theirs in shadow.differences(acts, desk.acts)]


def decided(text):
    """Each PR's decision word from a pass's printed lines, with the act it is."""
    return [(int(m.group(1)), m.group(2), DECISIONS.get(m.group(2), "fix")) for m in re.finditer(r"^#(\d+): ([a-z-]+)$", text, re.M)]


# Incident: the queue program's rows cases each read the real clock in each half and went red when an hour of a PR's age
# fell between them; here both halves read FIXED_NOW (2026-12-03T00:00Z), and the program reads the live pass's clock off its tape.
FIXED_NOW = 1796256000.0
# The machine's own clock, for what a shell beside the selfcheck compares with `date`: the selfcheck's is FIXED_NOW.
WALL = time.time
HOUR = 3600
ISO = lambda at: datetime.datetime.fromtimestamp(at, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def ledger_note(n, verdict, ago, sha, kind="conflict"):
    """The fixer's own ledger comment on PR `n`, `ago` seconds before the fixed clock, as `render` writes it."""
    return {"id": 7000 + n, "user": {"login": r.BOT}, "created_at": ISO(FIXED_NOW - ago),
            "body": a.render(n, {"kind": kind, "from": sha[:12]}, verdict, "the bench's earlier attempt", "")}


def blocked_note(n, sha):
    finding = {"lens": "correctness", "severity": "high", "claim": "the bench's finding", "path": "scripts/p.py", "line": 1, "fix": "x"}
    return {"id": 8000 + n, "user": {"login": r.BOT}, "created_at": ISO(FIXED_NOW - 3 * HOUR), "body": r.render(1, n, sha, sha, [finding], 0, None, r.MODE)}


# Each bench PR: (labels, conflicted, quiet hours, extra spec). One of each decision the pass takes before a model.
SPECS = {1: ((), True, 3, {}), 2: ((), True, 0.5, {}), 3: (("autofix:hold",), True, 3, {}), 4: (("autofix",), False, 3, {}),
         5: ((), False, 3, {"draft": True, "notes": lambda sha: [blocked_note(5, sha)]}),
         6: (("autofix:failed",), True, 3, {"notes": lambda sha: [ledger_note(6, "failed", 13 * HOUR, sha)]}),
         7: ((), True, 3, {"files": ["scripts/pr_autofix.py"]}), 8: ((), True, 3, {"fork": True}),
         9: (("autofix:failed",), True, 3, {"notes": lambda sha: [ledger_note(9, "failed", HOUR, sha)]}), 10: (("autofix:failed",), True, 3, {}),
         14: ((), True, 3, {"updated": 60}), 15: ((), True, 3, {})}


@contextlib.contextmanager
def bench(specs=None, records=(), alarms=()):
    """A real origin and checkout behind a stand-in forge at `fgj`'s process boundary, one PR per spec, each head's
    commit dated its quiet hours before the fixed clock. A conflicted PR edits the line main moved. Yields (tmp, sent)."""
    specs = SPECS if specs is None else specs
    with tempfile.TemporaryDirectory(prefix="yi-fixer-program-") as tmp:
        tmp = pathlib.Path(tmp)
        origin, root = tmp / "origin.git", tmp / "w"
        dated = lambda at: {**os.environ, **qp.dates(int(at))}
        sh = lambda *args, at=FIXED_NOW - 48 * HOUR: subprocess.run(("git", "-C", str(root), "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", *args),
                                                                    capture_output=True, text=True, check=True, env=dated(at)).stdout.strip()
        subprocess.run(("git", "init", "-q", "--bare", "-b", "main", str(origin)), check=True)
        subprocess.run(("git", "clone", "-q", str(origin), str(root)), capture_output=True, check=True)
        (root / "a.txt").write_text("seed\n")
        # Main fails one guardrail of its own, which a head held by main's red waits on.
        (root / "scripts/guardrails").mkdir(parents=True)
        (root / "scripts/guardrails/check_guardrails.sh").write_text('run "$PY" scripts/guardrails/check_fn_size.py\n')
        (root / "scripts/guardrails/check_fn_size.py").write_text('print("FAIL fn_size\\n  a.rs:1 fn x: 2 lines > 1")\nraise SystemExit(1)\n')
        sh("add", "."), sh("commit", "-qm", "seed")
        fork = sh("rev-parse", "HEAD")
        (root / "a.txt").write_text("main\n")
        sh("commit", "-qam", "main moves"), sh("push", "-q", "origin", "HEAD:refs/heads/main")
        repo, pulls, notes, files, red = forge_pr.repo_of(str(origin)), {}, {}, {}, {}
        for n, (labels, conflicted, quiet, extra) in specs.items():
            sh("checkout", "-q", "--detach", fork)
            (root / ("a.txt" if conflicted else f"p{n}.txt")).write_text(f"pr {n}\n")
            sh("add", "."), sh("commit", "-qm", f"pr {n}", at=FIXED_NOW - quiet * HOUR)
            sh("push", "-q", "origin", f"HEAD:refs/heads/t{n}", f"HEAD:refs/pull/{n}/head")
            head = sh("rev-parse", "HEAD")
            pulls[n] = {"number": n, "title": f"{forge_pr.DRAFT if extra.get('draft') else ''}PR {n}", "body": "", "state": "open",
                        "labels": [{"name": label} for label in labels], "base": {"ref": "main"},
                        "updated_at": ISO(FIXED_NOW - extra.get("updated", quiet * HOUR)),
                        "head": {"sha": head, "ref": f"t{n}", "repo": {"full_name": "someone/else" if extra.get("fork") else repo}}}
            notes[n], files[n] = extra.get("notes", lambda sha: [])(head), extra.get("files", [f"p{n}.txt"])
            red[head] = [{"context": f"pr / gate ({lane}) (pull_request)", "status": "failure", "description": "Failing after 1m"} for lane in extra.get("red", ())]
        sh("checkout", "-q", "main")
        ids, sent = {name: 100 + i for i, name in enumerate(a.LABELS)}, []

        def answer(method, path, payload=None, timeout=None):
            rest = path.split("/", 3)[3] if path.count("/") >= 3 else path
            first = lambda rows: rows if "page=1" in path or "page=" not in path else []
            if method != "GET":
                sent.append((method, rest, payload))
                if method == "POST" and (hit := re.fullmatch(r"issues/(\d+)/comments", rest)) and int(hit.group(1)) in notes:
                    notes[int(hit.group(1))].append({"id": 900 + len(sent), "user": {"login": r.BOT}, "created_at": ISO(time.time()), "body": payload["body"]})
                return {"id": 900 + len(sent), "number": 900 + len(sent)}
            if rest.startswith("labels"):
                return first([{"name": name, "id": i} for name, i in ids.items()])
            if rest.startswith("pulls?state=open"):
                return first(list(pulls.values()))
            if hit := re.fullmatch(r"issues/(\d+)/comments\?.*", rest):
                return first(notes[int(hit.group(1))])
            if hit := re.fullmatch(r"pulls/(\d+)/files\?.*", rest):
                return first([{"filename": name} for name in files[int(hit.group(1))]])
            if hit := re.fullmatch(r"pulls/(\d+)", rest):
                return pulls[int(hit.group(1))]
            if hit := re.fullmatch(r"commits/(\w+)/status", rest):
                return {"statuses": red.get(hit.group(1), [])}
            if rest.startswith("actions/tasks?"):
                return {"workflow_runs": [dict(row, head_sha=next(iter(red)) if row["head_sha"] == "HEAD" else row["head_sha"]) for row in records]
                        if "page=1" in path else []}
            if "labels=area:forge-ci" in rest:
                return first(list(alarms))
            if rest.startswith(("issues?", "issues/comments?")) or re.fullmatch(r"issues/\d+/timeline\?.*", rest):
                return first([])
            if rest.endswith("actions/variables/MERGE_QUEUE"):
                return {"data": "off"}
            return None
        env = {tape.VAR: str(tmp / "tape.jsonl"), "GITHUB_ACTIONS": "true", "YI_ROUND_AUTHORS": f"{r.BOT},jack", "HOME": str(tmp / "home"),
               "FIXER_TIER_SPLIT": "off", "MERGE_QUEUE": "off", "QUEUE_ROWS": "off"}
        with mock.patch.dict(os.environ, env), contextlib.ExitStack() as stack:
            for owner in (a, forge_pr, r, pr_queue):
                stack.enter_context(mock.patch.object(owner, "ROOT", root))
            # A default bound when the module loaded names the real checkout, not the bench's.
            for fn, defaults in ((a.conflicts, (root, False)), (a.stale_lane, (root,)), (a.push_url_env, (root,)), (r.merges_since, (root,)),
                                 (a.fix, (None, root, *a.fix.__defaults__[2:]))):
                stack.enter_context(mock.patch.object(fn, "__defaults__", defaults))
            stack.enter_context(qs.forge_at(answer))
            yield tmp, sent


def stops_notes(number, rewrite):
    """#2396's recorded fixer rows of 2026-11-26..28, as PR `number`'s: on the bench's head when `rewrite`, else on the head they named."""
    rows = json.loads((a.STOPS / "comments.json").read_text())["2396"]
    swap = lambda sha: lambda body: re.sub(r"from=\w+", f"from={sha[:12]}", body) if rewrite else body
    return lambda sha: [dict(row, id=9000 + i, body=swap(sha)(row["body"].replace("pr=2396 ", f"pr={number} "))) for i, row in enumerate(rows)]


def outage_records():
    """The forge's job records of the 2026-11-24 nightly rollback, moved to the fixed clock, #2329's head the bench's."""
    at = r.when("2026-11-24T12:55:00Z")
    found, heads = a.recorded("kill-11-24", "2026-11-24T12:55:00Z")
    head = next(sha for sha in heads if sha.startswith("bfe679dd"))
    moved = lambda stamp: ISO(r.when(stamp) - at + FIXED_NOW)
    return [dict(row, created_at=moved(row["created_at"]), updated_at=moved(row["updated_at"]), head_sha="HEAD" if row["head_sha"] == head else row["head_sha"])
            for row in found]


RECORDED = {"stops": ({11: (("autofix:failed",), False, 3, {"red": ["desktop"], "notes": stops_notes(11, True)}),
                       12: (("autofix:failed",), False, 3, {"red": ["desktop"], "notes": stops_notes(12, False)})}, (),
                      {"off": {11: "stopped", 12: "stopped"}, "shadow": {11: "stopped", 12: "stopped"}, "on": {11: "stopped", 12: "fix"}}),
            "outage": ({13: ((), False, 3, {"red": ["guardrails", "lint", "test"]})}, "outage", {stops: {13: "shared"} for stops in ("off", "shadow", "on")})}


def recorded_cases():
    """pr_autofix's own recorded cases on the bench: #2396's fixer rows under each FIXER_STOPS (on the head they hold,
    and on a new head, which `on` alone fixes), and the rollback's job records, a red the fixer calls shared. The live
    pass and the program agree write by write, and the pass took the decision the record holds."""
    bad = []
    for name, (specs, records, want) in RECORDED.items():
        for stops in ("off", "shadow", "on"):
            with bench(specs, outage_records() if records else ()) as (tmp, sent):
                path, said = live_pass(tmp, f"{name}-{stops}.jsonl", stops)
                launched = {int(json.loads(line)["launch"]["pr"]) for line in path.read_text().splitlines() if is_fix(json.loads(line).get("launch", {}))}
                got = {n: "fix" if n in launched else word for n, word, _ in decided(said)}
                if got != want[stops]:
                    bad.append(f"{name} under FIXER_STOPS={stops}: the live pass decided {got}, not {want[stops]}")
                if name == "stops" and (stops == "shadow") != ("FIXER_STOPS shadow: no row holds" in said):
                    bad.append(f"{name} under FIXER_STOPS={stops}: the shadow line was {'missing' if stops == 'shadow' else 'said'}")
                verdict, rows = shadow_of(path, stops)
                if verdict != "matched":
                    bad.append(f"{name} under FIXER_STOPS={stops}: the program read {verdict}: {rows}"[:900])
                would = sorted({row[0] for row in rows if row[4] == "explained: stops on"})
                if would != (["#12"] if name == "stops" and stops == "shadow" else []):
                    bad.append(f"{name} under FIXER_STOPS={stops}: `on` would change {would}, not #12's label and fix alone")
    return bad


def worker_stand_in(work, op, args, ends=None, told=None):
    """The bench's worker: no process, no model; its outcome is the worker's and is not compared. #15's first misses, so
    the pass tries it again a tier up, reading the row its miss wrote."""
    if args["pr"]["number"] == 15 and not MISSED:
        MISSED.append(15)
        raise a.Missed("the bench's worker missed")
    raise a.Handoff("the bench's worker")


MISSED = []


def live_pass(tmp, name, stops="off", builds=True):
    """One live `just pr autofix` on the bench, taped as `name`: a stand-in worker, no lane readied, and a stand-in for the
    yi build that succeeds or, not `builds`, fails as cargo does; never a real build or catalog refresh."""
    os.environ[tape.VAR] = str(tmp / name)
    MISSED.clear()

    def yi():
        if not builds:
            raise r.Unbuilt(101, ["cargo", "build", "-q", "-p", "yi-cli"], "", "error[E0425]: cannot find value `gone` in this scope")
        return "/nonexistent/yi"
    with mock.patch.dict(os.environ, {"FIXER_STOPS": stops}), mock.patch.object(a, "in_worker", worker_stand_in), mock.patch.object(r, "yi_bin", yi), \
            mock.patch.object(a, "ready", lambda lanes: None), mock.patch.object(a, "lock_job", lambda root=a.ROOT: None), \
            contextlib.redirect_stdout(io.TextIOWrapper(io.BytesIO(), write_through=True)) as said, contextlib.suppress(Exception, SystemExit):
        a.cmd_autofix(argparse.Namespace(number=None))
    said.seek(0)
    return tmp / name, said.buffer.getvalue().decode(errors="replace")


def shadow_of(path, stops="off"):
    """`compare` as the shadow step runs it: no forge, no process, no model."""
    # Invariant: the shadow step is a process of its own, so nothing the live half cached answers it here.
    a.main_fails.cache_clear()
    with mock.patch.dict(os.environ, {"FIXER_STOPS": stops}), qs.forge_at(qs.refused):
        return compare(path)


WANT = {"off": {1: "fix", 2: "wait", 3: "hold", 4: "clean", 5: "fix", 6: "fix", 7: "handoff", 8: None, 9: "stopped", 10: "stopped", 14: "recent", 15: "fix"},
        "on": {9: "stopped", 10: "fix"}}


def bench_cases():
    """The live pass on the bench under each FIXER_STOPS value, taped, and the program over that tape: they match, and
    the pass took each decision the bench was built for. A launch, a label or a comment dropped from the tape differs."""
    bad = []
    for stops in ("off", "shadow", "on"):
        with bench() as (tmp, sent):
            path, said = live_pass(tmp, f"{stops}.jsonl", stops)
            tries = [json.loads(line)["launch"]["tried"] for line in path.read_text().splitlines() if json.loads(line).get("launch", {}).get("pr") == "15"]
            if tries != ["0", "1"]:
                bad.append(f"FIXER_STOPS={stops}: #15's fixes were handed tries {tries}, not a miss and its retry a tier up in one pass")
            words = {n: word for n, word, _ in decided(said)}
            fixed = {int(json.loads(line)["launch"]["pr"]) for line in path.read_text().splitlines() if is_fix(json.loads(line).get("launch", {}))}
            got = {n: "fix" if n in fixed else words.get(n) for n in SPECS}
            want = {**WANT["off"], **(WANT["on"] if stops == "on" else {})}
            if got != want:
                bad.append(f"FIXER_STOPS={stops}: the live pass decided {got}, not {want}, so the bench proves less than it says")
            verdict, rows = shadow_of(path, stops)
            if verdict != "matched":
                bad.append(f"FIXER_STOPS={stops}: the program over the live pass's tape read {verdict}: {rows}"[:900])
            if stops == "off":
                bad += planted_cases(tmp, path.read_text().splitlines())
    # A main whose yi does not build stops the pass at its alarm; the program over that tape stops there too.
    with bench() as (tmp, sent):
        path, said = live_pass(tmp, "unbuilt.jsonl", builds=False)
        verdict, rows = shadow_of(path)
        if verdict != "matched" or any(is_fix(json.loads(line).get("launch", {})) for line in path.read_text().splitlines()):
            bad.append(f"a pass whose yi did not build read {verdict} under the program, or launched a fix: {rows}"[:900])
    # A head main's own red held waits while main still fails that gate; the program reads main's failures off the tape.
    red_row = lambda sha: [{"id": 7016, "user": {"login": r.BOT}, "created_at": ISO(FIXED_NOW - 3 * HOUR),
                            "body": a.render(16, {"kind": "gate", "from": sha[:12], "gates": "fn_size"}, "base-red", "main fails fn_size")}]
    with bench({16: ((), False, 3, {"red": ["guardrails"], "notes": red_row})}) as (tmp, sent):
        path, said = live_pass(tmp, "main-red.jsonl")
        verdict, rows = shadow_of(path)
        if decided(said) != [(16, "waiting", "defer")] or verdict != "matched":
            bad.append(f"a head waiting on main's own red was decided {decided(said)}, and the program read {verdict}: {rows}"[:900])
    # A live clock that moves between calls stamps the late starts' `since=` a second past the program's clock.
    moving = [FIXED_NOW]

    def tick():
        moving[0] += 0.7
        return moving[0]
    with bench({2: SPECS[2], 4: SPECS[4]}) as (tmp, sent):
        with mock.patch.object(time, "time", tick):
            path, said = live_pass(tmp, "ticking.jsonl")
        verdict, rows = shadow_of(path)
        if verdict != "matched":
            bad.append(f"a pass whose clock moved between its calls read {verdict}: {rows}"[:900])
        # The late starts' read dropped: the unread row names that read, not the command's first words.
        planted = tmp / "unstarted.jsonl"
        planted.write_text("".join(line + "\n" for line in path.read_text().splitlines() if "comments?since=" not in line))
        verdict, rows = shadow_of(planted)
        if not any(row[3].startswith("unread: the tape holds no answer to GET issues/comments?since=") for row in rows):
            bad.append(f"a pass without its late starts' read named {rows}"[:600])
    # A lost row the live pass sealed is posted and a forged one kept; the program, holding no token, reads both alike.
    token = {"FGJ_TOKEN": "the bench's push token"}
    with mock.patch.dict(os.environ, token):
        lost = "Lost rows.\n" + "".join(f"\n### #{n} {seal}\n{body}\n### end\n" for n, body, seal in
                                        ((4, "a sealed row", a.signed(4, "a sealed row")), (3, "a forged row", "0" * 16)))
    with bench({3: SPECS[3], 4: SPECS[4]}, alarms=[{"number": 77, "title": a.LOST_TITLE, "user": {"login": r.BOT}, "body": lost}]) as (tmp, sent):
        with mock.patch.dict(os.environ, token):
            path, said = live_pass(tmp, "lost.jsonl")
        verdict, rows = shadow_of(path)
        posted = [rest for method, rest, _ in sent if method == "POST" and rest.endswith("/comments")]
        if verdict != "matched" or "issues/4/comments" not in posted or "issues/3/comments" in posted:
            bad.append(f"lost rows the live pass posted to {posted} read {verdict} under the program: {rows}"[:900])
    return bad


def planted_cases(tmp, lines):
    """A fix launch, a label taken off or the bots' hand-off dropped from the off pass's tape reads differed, live absent."""
    bad = []
    for name, keep in (("a fix launch", lambda row: not is_fix(row.get("launch", {}))),
                       ("a label taken off", lambda row: "-X DELETE" not in " ".join(row["command"])),
                       ("the bots' hand-off comment", lambda row: "stop=bots" not in (row.get("input") or ""))):
        planted = tmp / "planted.jsonl"
        planted.write_text("".join(line + "\n" for line in lines if keep(json.loads(line))))
        if planted.read_text() == "".join(line + "\n" for line in lines):
            bad.append(f"{name}: the tape held none, so dropping it proves nothing")
            continue
        verdict, rows = shadow_of(planted)
        if verdict != "differed" or not any(row[2] == "absent" and row[4].startswith("differed") for row in rows):
            bad.append(f"{name} dropped from the tape read {verdict}: {rows}"[:600])
    # #1's conflict read and #6's fix launch both dropped: #1's rows read unread and #6's still differ.
    planted.write_text("".join(line + "\n" for line in lines if json.loads(line)["command"][:2] != ["conflicts", "1"]
                               and json.loads(line).get("launch", {}).get("pr") != "6"))
    verdict, rows = shadow_of(planted)
    if {row[0] for row in rows if row[4].startswith("differed")} != {"#6"} or not any(row[0] == "#1" and row[4] == "unread" for row in rows):
        bad.append(f"a read missing for #1 beside a launch dropped for #6 read {verdict}: {rows}"[:900])
    return bad


def stepped_cases():
    """The clocks stepped an hour before each half change nothing: the program reads the live pass's clock off its tape,
    so #2's half hour of quiet waits in both, though an hour later on the program's own clock it would be past two."""
    step, wall, mono = [0.0], time.time, time.monotonic
    real_live, real_shadow = live_pass, shadow_of
    here = sys.modules[__name__]

    def late(half):
        def run(*args, **options):
            step[0] += HOUR
            return half(*args, **options)
        return run
    bad = []
    with mock.patch.object(here, "live_pass", late(real_live)), mock.patch.object(here, "shadow_of", late(real_shadow)), \
            mock.patch.object(time, "time", lambda: wall() + step[0]), mock.patch.object(time, "monotonic", lambda: mono() + step[0]):
        with bench({2: SPECS[2]}) as (tmp, sent):
            path, _ = here.live_pass(tmp, "stepped.jsonl")
            verdict, rows = here.shadow_of(path)
            if verdict != "matched":
                bad.append(f"with the clock stepped between the halves: the program read {verdict}: {rows}"[:600])
    return bad


def guard_cases():
    """The shadow cannot launch: inside `no_launch` every seam a worker, a model, a checkout or a push passes raises, a
    process included, and the stand-in worker and `yi` say so if reached."""
    bad = []
    with tempfile.TemporaryDirectory(prefix="yi-fixer-guard-") as tmp:
        marker = pathlib.Path(tmp, "launched")
        yi = pathlib.Path(tmp, "yi")
        yi.write_text(f"#!/bin/sh\ntouch {marker}\nexit 1\n")
        yi.chmod(0o755)
        pr = {"number": 1, "head": {"sha": "a" * 40, "ref": "t"}, "base": {"ref": "main"}, "title": "t"}
        calls = (("fix", lambda: a.fix(pr)), ("in_worker", lambda: a.in_worker(pathlib.Path(tmp), "fix", {"pr": pr})),
                 ("workspace", lambda: a.workspace(a.ROOT, "HEAD").__enter__()), ("conflicts", lambda: a.conflicts(pr)),
                 ("make_clone", lambda: a.make_clone(a.ROOT, pathlib.Path(tmp, "c"), "HEAD")), ("push_head", lambda: a.push_head(a.ROOT, "t", "HEAD")),
                 ("ready", lambda: a.ready(["test"])), ("a lane", lambda: a.run_filtered(tmp, "all()")), ("ask", lambda: r.ask("p", r.LENS_SCHEMA, tmp)),
                 ("yi_bin", lambda: r.yi_bin()), ("a process", lambda: subprocess.run(("touch", str(marker)))))
        with mock.patch.dict(os.environ, {"YI_BIN": str(yi)}), qs.forge_at(qs.refused), no_launch():
            for name, call in calls:
                try:
                    call()
                    bad.append(f"{name} ran inside the shadow")
                except Refused:
                    pass
                except BaseException as err:
                    bad.append(f"{name} reached past the guard: {err!r}"[:300])
        if marker.exists():
            bad.append("a launch ran inside the shadow")
    return bad


def workflow_cases():
    """autofix.yml's own steps, run by bash as the runner runs them, with stand-in `fgj`, `just` and `python3` that say
    where they ran: under FIXER_SHADOW=on the pass is taped and the shadow runs main's scripts at the job's head with no
    credential in git's config or its environment; off, nothing is taped and it says so; an unwritable temp directory
    costs the pass nothing; with under 150 s of the job's limit left the shadow skips and says why."""
    bad, workflow = [], ROOT / ".forgejo/workflows/autofix.yml"
    # Invariant: never "install fgj", whose stand-in-shaped `fgj` fails its checksum and fetches the real one over this machine's.
    names = ("fix conflicted PRs as yi-bot", "fixer shadow", "fixer shadow report")
    env_of = lambda name: {k: "x" for k in re.findall(r"^ {10}([A-Z_]+): ", workflow.read_text().split(f"      - name: {name}\n", 1)[1].split("        run: |", 1)[0], re.M)}
    with tempfile.TemporaryDirectory(prefix="yi-fixer-workflow-") as tmp:
        tmp, bin_dir = pathlib.Path(tmp), pathlib.Path(tmp, "bin")
        repo = tmp / "job"
        bin_dir.mkdir()
        git = lambda *args: gitrun.out(("git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@t", *args), timeout=30).strip()
        gitrun.out(("git", "init", "-q", "-b", "main", str(repo)), timeout=30)
        (repo / ".forgejo/workflows").mkdir(parents=True)
        (repo / ".forgejo/workflows/autofix.yml").write_text(workflow.read_text())
        heads = [(git("add", "."), git("commit", "-q", "--allow-empty", "-m", name), git("rev-parse", "HEAD"))[2] for name in ("main", "moved")]
        said = 'echo "$0 $* tape=${QUEUE_TAPE:-} $(git rev-parse HEAD) $(git config --get-regexp extraheader | grep -c .) $(env | grep -cE \'^[A-Z_]*(TOKEN|SECRET|KEY)=\')"'
        for name, body in (("fgj", "echo '{\"login\": \"yi-bot\"}'"), ("just", f"{said} >> {tmp}/ran\ngit checkout -q --detach {heads[1]}"),
                           ("python3", f'case "$1" in scripts/*) {said} >> {tmp}/ran;; *) exec {sys.executable} "$@";; esac')):
            (bin_dir / name).write_text(f"#!/bin/sh\n{body}\n")
            (bin_dir / name).chmod(0o755)
        base = {"RUNNER_TEMP": str(tmp), "HOME": str(tmp), "GITHUB_WORKSPACE": str(repo)}
        step = qs.step_runner(workflow, names, tmp, path=[bin_dir])
        bash = lambda name, env: step(name, env, repo)
        steps = lambda env, live: "".join(bash(name, {**base, **env_of(name), **env, **(live if name == "fix conflicted PRs as yi-bot" else {})}).stdout for name in names)
        tape_path = f"{tmp}/fixer-tape.jsonl"
        for shadow_on in (True, False):
            git("checkout", "-q", "--detach", heads[0])
            if qs.persists(workflow):
                git("config", "http.https://forge.example/.extraheader", "AUTHORIZATION: basic SECRET")
            pathlib.Path(tmp, "ran").write_text("")
            for leftover in tmp.glob("fixer-*"):
                leftover.unlink()
            pathlib.Path(tmp, "fixer-job-start").write_text(str(int(WALL())))
            # The stand-in `just` writes the tape the pass would, so the shadow steps have one to read.
            (bin_dir / "just").write_text(f"#!/bin/sh\n{said} >> {tmp}/ran\n[ -n \"$QUEUE_TAPE\" ] && echo '{{}}' > \"$QUEUE_TAPE\"\ngit checkout -q --detach {heads[1]}\n")
            out = steps({}, {"FIXER_SHADOW": "on" if shadow_on else ""})
            got = [line.split(" ", 1)[1] for line in pathlib.Path(tmp, "ran").read_text().splitlines()]
            want = [f"pr autofix tape={tape_path if shadow_on else ''}"]
            if shadow_on:
                want += [f"scripts/fixer_program.py compare {tape_path} {tmp}/fixer-shadow.json tape= {heads[0]} 0 0",
                         f"scripts/queue_shadow.py post {tmp}/fixer-shadow.json {tape_path} fixer tape= {heads[0]} 0 1"]
            got = [" ".join(line.split()[:-3]) if line.startswith("pr ") else line for line in got]
            if got != want or (not shadow_on and "fixer shadow: off" not in out):
                bad.append(f"FIXER_SHADOW {'on' if shadow_on else 'off'}: ran {got}, not {want}; said {out!r}"[:1500])
        # The job began 89 minutes ago: past its limit less 150 s, the shadow says so and runs nothing.
        pathlib.Path(tmp, "ran").write_text("")
        pathlib.Path(tmp, "fixer-job-start").write_text(str(int(WALL()) - 89 * 60))
        pathlib.Path(tape_path).write_text("{}\n")
        late = bash("fixer shadow", {**base, **env_of("fixer shadow")}).stdout
        if "of the job's limit left" not in late or pathlib.Path(tmp, "ran").read_text():
            bad.append(f"a shadow step with a minute of the job's limit left ran anyway: {late!r}")
        # A temp directory nothing can be written under, root included: the pass still runs and the shadow says it had no tape.
        pathlib.Path(tmp, "ran").write_text("")
        pathlib.Path(tmp, "file").write_text("")
        broken = {**base, "RUNNER_TEMP": f"{tmp}/file/temp"}
        done = [bash(name, {**broken, **env_of(name), "FIXER_SHADOW": "on"}) for name in names]
        passes = [line for line in pathlib.Path(tmp, "ran").read_text().splitlines() if " pr autofix " in line]
        if any(step.returncode for step in done) or len(passes) != 1 or "no pass was taped" not in done[1].stdout:
            bad.append(f"an unwritable temp directory: the steps exited {[step.returncode for step in done]} after {len(passes)} pass(es), "
                       f"and the shadow said {done[1].stdout!r}: {done[0].stderr[-300:]!r}")
    return bad


def clock_cases():
    """Each shadow step's own limit holds its call's timeout, both calls fit the 150 s the shadow step waits for, and a
    cancelled job runs neither."""
    bad, workflow = [], ROOT / ".forgejo/workflows/autofix.yml"
    text = workflow.read_text()
    for name in ("fixer shadow", "fixer shadow report"):
        block = text.split(f"      - name: {name}\n", 1)[1].split("      - name:", 1)[0]
        inner = sum(int(kill) + int(secs) for kill, secs in re.findall(r"timeout -k (\d+) (\d+) python3", block))
        minutes = int(re.search(r"timeout-minutes: (\d+)", block).group(1))
        guard = re.search(r"if: (.*)", block).group(1)
        if not inner or inner > minutes * 60 or "!cancelled()" not in guard or "always()" in guard:
            bad.append(f"{name}: its call takes up to {inner} s in a {minutes}-minute step, run when {guard!r}")
    calls = sum(int(kill) + int(secs) for kill, secs in re.findall(r"timeout -k (\d+) (\d+) python3 scripts/(?:fixer_program|queue_shadow)", text))
    if calls > 150 - 30:
        bad.append(f"the shadow's calls take up to {calls} s, past the 150 s it waits for less 30 s of step overhead")
    return bad


def fix_stand_in(*args, **options):
    raise Launched()


def seam_cases():
    """What the live pass did inside seams the shadow never runs is read from its tape: the lanes its fixes readied, a filter
    that left no answer, the reads it made inside a fix; and a launch the shadow reaches is a row, never a crash."""
    bad = []
    with tempfile.TemporaryDirectory(prefix="yi-fixer-seams-") as tmp:
        path = pathlib.Path(tmp, "tape.jsonl")
        path.write_text(json.dumps({"at": 1.0, "seam": "readied", "command": ["readied"], "input": None, "lanes": ["test"]}) + "\n")
        desk = Desk(path)
        with over(desk):
            if dict(a.LACKS) != {("test",): ""}:
                bad.append(f"the program met the lanes the live pass readied as {dict(a.LACKS)}")
            try:
                a.in_worker(pathlib.Path(tmp), "filter", {})
                bad.append("a filter the live pass left no answer to answered in the program")
            except RuntimeError:
                pass
        read = lambda at, out: {"at": at, "seam": "fgj", "command": ["fgj", "api", "notes"], "input": None, "exit": 0, "stdout": out, "stderr": ""}
        path.write_text("".join(json.dumps(row) + "\n" for row in (read(1.0, "before"), read(2.0, "after the launch"),
                                                                  {"at": 3.0, "seam": "said", "command": ["said", "1"], "input": None, "said": "pushed"},
                                                                  read(4.0, "after the word"))))
        desk = Desk(path)
        with mock.patch.object(a, "attempt", fix_stand_in), over(desk):
            desk.nth("fgj", ["fgj", "api", "notes"], None)
            a.attempt(None, {"number": 1})
            if (desk.nth("fgj", ["fgj", "api", "notes"], None) or {}).get("stdout") != "after the word":
                bad.append("a read after a fix's word was answered as one the live pass made inside the fix")
        old, new, ref = "a" * 40, "b" * 40, "topic"
        git = lambda at, *cmd, out="", code=0: {"at": at, "seam": "git", "command": ["git", *cmd], "input": tape.as_text(None)[0], "bytes": False,
                                                "stdout": out, "stderr": "" if not code else "fatal: unable to access the forge: Could not resolve host: forge.example", "exit": code}
        me = f"{r.BOT}\t{a.BOT_EMAIL}\t{r.BOT}\t{a.BOT_EMAIL}"
        path.write_text("".join(json.dumps(row) + "\n" for row in (
            {"at": 1.0, "seam": "conflicts", "command": ["conflicts", "1", old], "input": None, "paths": []},
            git(2.0, "rev-parse", "FETCH_HEAD", out=new + "\n"), git(3.0, "remote", "get-url", "origin", out="https://forge.example/apex/yi.git\n"),
            git(4.0, "rev-list", "--first-parent", "--format=%an%x09%ae%x09%cn%x09%ce", f"{old}..{new}", out=f"commit {new}\n{me}\n"),
            git(5.0, "merge-base", "--is-ancestor", old, new), git(6.0, "ls-remote", "origin", f"refs/heads/{ref}", out=f"{old}\trefs/heads/{ref}\n"),
            git(7.0, "push", "-q", "origin", f"{new}:refs/heads/{ref}", code=128), git(8.0, "push", "-q", "origin", f"{new}:refs/heads/{ref}"))))
        desk = Desk(path)
        with over(desk):
            try:
                a.conflicts({"number": 1, "head": {"sha": old, "ref": ref}, "base": {"ref": "main"}}, push=True)
                if desk.acts != [("push", f"refs/heads/{ref}")]:
                    bad.append(f"a clean merge pushed after one blip was recorded as {desk.acts}")
            except Exception as err:
                bad.append(f"a clean merge's push the live pass retried past a blip raised in the program: {err!r}"[:300])
        with mock.patch.object(a, "cmd_autofix", lambda args: (_ for _ in ()).throw(Refused("the fixer shadow reached a launch"))):
            try:
                if "the pass ended early" not in program(Desk(path)):
                    bad.append("a launch the shadow reached said nothing")
            except Refused:
                bad.append("a launch the shadow reached crashed the compare, which then wrote no result")
    return bad


def fence_cases(shim):
    """The whole selfcheck is fenced: a live pass with no stand-in forge is refused, and the `fgj` on PATH is the fence's."""
    bad = []
    with bench({8: SPECS[8]}) as (tmp, sent):
        pass
    with contextlib.redirect_stdout(io.StringIO()), contextlib.suppress(Exception, SystemExit):
        forge_pr.open_pulls()
    if not forge.FENCED:
        bad.append("a pass's read with no stand-in forge was not refused by the fence")
    forge.FENCED.clear()
    if shutil_which("fgj") != str(shim):
        bad.append(f"the fgj a process finds is {shutil_which('fgj')}, not the fence's")
    return bad


def shutil_which(name):
    import shutil
    return shutil.which(name)


def selfcheck():
    os.environ.pop(tape.VAR, None)
    bad = []
    today = clocked(lambda: time.time())
    with forge.fenced() as shim, mock.patch.object(time, "time", lambda: FIXED_NOW), mock.patch.object(a, "PASS_SECS", float("inf")), \
            mock.patch.object(a, "datetime", today), mock.patch.object(bot_meter, "datetime", today):
        for case in (functools.partial(fence_cases, shim), guard_cases, seam_cases, bench_cases, recorded_cases, workflow_cases, clock_cases, stepped_cases):
            with contextlib.redirect_stdout(io.StringIO()):
                try:
                    found = case()
                except Exception as err:
                    found = [f"raised {err!r}"]
            bad += [f"{getattr(case, 'func', case).__name__}: {line}" for line in found]
    bad += [f"a case reached for the forge with no stand-in: {call}" for call in forge.FENCED]
    for line in bad:
        print(f"FAIL fixer program selfcheck: {line}")
    if bad:
        return 1
    print("ok   fixer program selfcheck")
    return 0


if __name__ == "__main__":
    args = sys.argv[1:]
    if args == ["--selfcheck"]:
        with forge.sealed():
            sys.exit(selfcheck())
    if len(args) == 3 and args[0] == "compare":
        sys.exit(qs.run_compare(args[1], args[2], "fixer", lambda path: compare(path)))
    sys.exit(2)
