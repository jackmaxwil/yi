#!/usr/bin/env python3
"""The queue program in shadow beside the live tick, reading the tape of that tick's own forge and git calls, never the forge.

    queue_shadow.py compare <tape> <result>   decide the tick from the tape alone and compare the program's writes with the tick's
    queue_shadow.py post <result> <tape>      fold the result into the day's comment on the differences issue; keep the tape only if it differed
    queue_shadow.py --selfcheck

queue.yml runs both after the tick under QUEUE_SHADOW=on, each bounded and unable to fail the job (#2546)."""
import contextlib, datetime, io, itertools, json, os, pathlib, re, subprocess, sys, tempfile, time
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "scripts"), str(ROOT / "scripts/guardrails"), str(ROOT / "python/yi_sdk/src/yi_sdk/kit")]
import forge, forge_pr, forgejo_pr_comment, gitrun, pr_queue as q, pr_review, queue_program as qp, tape

TITLE = "Queue program shadow differences"
ABOUT = ("The merge queue's program (scripts/queue_program.py) runs in shadow after each live tick, over a tape of that tick's own "
         "forge and git calls, and never asks the forge anything (#2546). One comment a day, edited in place, holds that day's "
         "differences between what the tick wrote and what the program would have. Unset the forge variable QUEUE_SHADOW to stop it.")
ROW_CAP = 50
ORDER = ("matched", "explained", "unread", "differed")
SHA = re.compile(r"\b[0-9a-f]{40}\b")


def live_writes(replay):
    """The tick's writes on the tape, in the recorder's shape: (method, path, payload bytes), ("fgj", ...), and push rows."""
    rows = []
    for row in replay.rows:
        command = row["command"]
        if row["seam"] == "fgj" and command[1:2] == ["api"]:
            method = command[command.index("-X") + 1] if "-X" in command else "GET"
            if method != "GET":
                rows.append((method, command[command.index("-X") + 2], row["input"]))
        elif row["seam"] == "fgj":
            rows.append(("fgj", *command[1:]))
        elif qp.verb(command) == "push":
            rows.append(qp.push_row(command))
    return rows


def keyed(row):
    """A write's key and its payload bytes: (method, path) and the JSON sent, a push by the ref it moves, an fgj verb whole."""
    if row[0] == "push":
        return ("push", row[-1].rpartition(":")[2]), " ".join(row)
    if row[0] == "fgj":
        return row, ""
    return (row[0], row[1]), row[2]


def differences(live, program):
    """(key, live payload, program payload) for each write not on both sides: matched as sets by key, then payload bytes."""
    groups = {}
    for side, rows in enumerate((live, program)):
        for row in rows:
            at, payload = keyed(row)
            groups.setdefault(at, ([], []))[side].append(payload)
    found = []
    for at, (ours, theirs) in groups.items():
        for payload in list(ours):
            if payload in theirs:
                ours.remove(payload)
                theirs.remove(payload)
        found += [(at, a, b) for a, b in itertools.zip_longest(ours, theirs, fillvalue=None)]
    return found


def subject(text, heads):
    """The pull request `text` (a path, a command, a ref) is about, as `#N`, else None."""
    if found := re.search(r"/(?:pulls|issues)/(\d+)|refs/pull/(\d+)/head", text):
        return f"#{found.group(1) or found.group(2)}"
    return next((heads[sha] for sha in SHA.findall(text) if sha in heads), None)


def clip(text, size=90):
    text = SHA.sub(lambda sha: sha.group(0)[:10], " ".join(str(text).split())).replace("|", "\\|")
    return text if len(text) <= size else text[:size - 1] + "…"


def act(at, payload, brief=False):
    if payload is None:
        return "—"
    if at[0] == "push":
        return clip(f"push {at[1]}" + (f" tree {payload.split('tree ', 1)[1][:10]}" if "tree " in payload else ""))
    if at[0] == "fgj":
        return clip(" ".join(at[1:3]))
    body = json.loads(payload) if payload else {}
    what = f"{body.get('context')}" + ("" if brief else f": {body.get('description')}") if "context" in body else \
        body.get("body") or json.dumps(body)
    return clip(f"{at[0]} {at[1].split('/', 3)[-1]} {what}")


def clock(at, *payloads):
    """Whether the write is a `yi/state` status: the program decides on its snapshot's clock, the live report on a later one."""
    return at[0] == "POST" and "/statuses/" in at[1] and all(json.loads(p).get("context") == q.STATE for p in payloads if p is not None)


def target(command):
    """What a taped call names: an fgj call's path, a git call's whole command line."""
    return command[command.index("-X") + 2] if "-X" in command else command[-1] if command[0] == "fgj" else " ".join(command)


def changed(replay, every, heads):
    """The pull requests whose facts the live tick read twice with different answers, which the program reads once: a
    call answered differently the second time, or a PR re-read whose head or labels moved from the open listing."""
    moved = {subject(target(json.loads(at)[1]), heads) for at in replay.again}
    listed = {pr["number"]: pr for pr in every}
    for row in replay.rows:
        number = re.fullmatch(r"repos/[^/]+/[^/]+/pulls/(\d+)", target(row["command"])) if row["seam"] == "fgj" and row.get("exit") == 0 else None
        if number and (pr := listed.get(int(number.group(1)))):
            again = json.loads(row["stdout"])
            if [again.get("head", {}).get("sha"), sorted(label["name"] for label in again.get("labels") or [])] != \
                    [pr["head"]["sha"], sorted(label["name"] for label in pr.get("labels") or [])]:
                moved.add(f"#{pr['number']}")
    return moved - {None}


def compare(path):
    """The tick on the tape against the program over the same answers: (verdict, rows), each row (PR, head, live act,
    program act, verdict). A fact the tape lacks makes its PR `unread`; nothing is fetched."""
    replay, api = tape.Replay(path), forge.api
    with mock.patch.object(forge, "fgj", replay.fgj), mock.patch.object(gitrun, "run", replay.run):
        snap = qp.read(now=replay.start)
        # Incident: the scratch clone's remote is the job's checkout, so its own name read `yi/yi` on every write path.
        named = mock.patch.object(forge_pr, "repo", lambda name=forge_pr.repo(): name)
    acts, unread = qp.reconcile(snap), []
    every, main = [], None
    with contextlib.suppress(Exception, SystemExit, qp.Unread):
        every = snap.get("open")
    with contextlib.suppress(Exception, SystemExit, qp.Unread):
        main = snap.get("main")
    heads = {pr["head"]["sha"]: f"#{pr['number']}" for pr in every}
    served = {f"refs/pull/{pr['number']}/head": pr["head"]["sha"] for pr in every} | ({"main": main} if main else {})
    reads = lambda method, path, payload=None, timeout=None: api(method, path, payload, timeout=timeout or q.FORGE_SECS, run=replay.fgj)
    stopped = any(one.kind == "stop" for one in acts)
    with qp.recording(reads, heads=served) as writes, named, contextlib.redirect_stdout(io.StringIO()) as said:
        try:
            qp.perform(acts, unread)
        except (Exception, SystemExit) as err:
            stopped = print(f"the program's tick stopped: {err}") or True
    print("".join(f"queue shadow: {line}\n" for line in said.getvalue().splitlines()), end="")
    program = [(row[0], row[1], tape.scrub(json.dumps(row[2])) if row[2] is not None else None) if row[0] not in ("push", "fgj") else row
               for row in writes]
    lacking = {subject(target(json.loads(at)[1]), heads) or "tick": " ".join(json.loads(at)[1]) for at in reversed(replay.missed)}
    lacking |= {f"#{number}" if number else "tick": f"{kind}: {why}" for kind, number, why in unread}
    if replay.capped or stopped and lacking:
        # Invariant: a tick the program stopped on a missing fact wrote nothing after it, so no write of it is a disagreement.
        lacking["tick"] = replay.capped["said"] if replay.capped else "the program's tick stopped on a fact the tape lacks"
    moved, rows = changed(replay, every, heads), []
    for at, ours, theirs in differences(live_writes(replay), program):
        who = subject(at[1], heads) if at[0] not in ("push", "fgj") else f"#{at[-1]}" if at[0] == "fgj" else None
        who = who or (at[1] if at[0] == "push" else at[1].split("/", 3)[-1])
        verdict = ("unread" if who in lacking or "tick" in lacking else "explained: re-read" if who in moved
                   else "explained: clock" if clock(at, ours, theirs) else "differed")
        brief = verdict.startswith("explained")
        rows.append([who, sha_of(who, every), act(at, ours, brief), act(at, theirs, brief), verdict])
    for who, what in lacking.items():
        if who not in {row[0] for row in rows}:
            rows.append([who, sha_of(who, every), "—", clip(f"unread: {what}"), "unread"])
    verdict = max((row[4].split(":")[0] for row in rows), key=ORDER.index, default="matched")
    return verdict, sorted({tuple(row) for row in rows})


def sha_of(who, every):
    return next((pr["head"]["sha"][:10] for pr in every if f"#{pr['number']}" == who), "")


def day():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")


def run_compare(path, out):
    """`compare` into the result file; a shadow that could not compare says so as an unread tick, never as an exit."""
    os.environ.pop(tape.VAR, None)
    try:
        verdict, rows = compare(path)
    except (Exception, SystemExit, qp.Unread) as err:
        verdict, rows = "unread", [("tick", "", "—", clip(f"unread: the shadow could not compare: {err}"), "unread")]
    for row in rows:
        print(f"queue shadow: {' | '.join(row)}")
    result = {"day": day(), "run": os.environ.get("GITHUB_RUN_NUMBER", ""), "verdict": verdict, "rows": [list(row) for row in rows]}
    pathlib.Path(out).write_text(json.dumps(result))
    print(f"queue shadow: {verdict}, {len(rows)} row(s)")
    return 0


def fold(old, result):
    """The day's state (tally and rows, a repeat counted on its row) with one more tick's result."""
    state = json.loads(old.group(1)) if old else {"tally": dict.fromkeys(("compared", *ORDER), 0), "rows": [], "cut": 0}
    state["tally"]["compared"] += 1
    state["tally"][result["verdict"]] += 1
    for row in result["rows"]:
        if held := next((have for have in state["rows"] if have[:5] == row), None):
            held[5], held[6] = held[5] + 1, result["run"]
        elif len(state["rows"]) < ROW_CAP:
            state["rows"].append([*row, 1, result["run"]])
        else:
            state["cut"] += 1
    return state


def render(marker, state):
    tally = state["tally"]
    lines = [marker, "", f"Ticks compared {tally['compared']}: " + ", ".join(f"{name} {tally[name]}" for name in ("matched", "differed", "unread", "explained")) + ".", ""]
    if state["rows"]:
        lines += ["| PR | head | live act | program act | verdict | ticks | last run |", "|---|---|---|---|---|---|---|"]
        lines += [f"| {' | '.join(map(str, row))} |" for row in state["rows"]]
    if state["cut"]:
        lines.append(f"[… {len(state['rows'])} of {len(state['rows']) + state['cut']} distinct rows kept, cap {ROW_CAP} (queue_shadow.ROW_CAP); "
                     "the rest are in each run's job log, on its `queue shadow:` lines]")
    lines += ["", "A run whose tick differed kept its tape as `queue-tape.jsonl` in that job's runner temp directory, which the runner "
              "clears with the job: this forge's workflows use no artifact action. The run's own log holds its rows.",
              f"<!-- queue-shadow {json.dumps(state)} -->"]
    return "\n".join(lines) + "\n"


def say(result):
    repo = forge_pr.repo()
    have = forge_pr.alarm_of(repo, TITLE)
    if have is False:
        raise SystemExit("the forge did not list the open issues")
    number = have["number"] if have else forge_pr.alarm(repo, None, TITLE, ABOUT)
    if not number:
        return
    comments = forge.listed(forge_pr.fgj_api("GET", f"repos/{repo}/issues/{number}/comments", timeout=q.FORGE_SECS),
                            f"the forge did not list #{number}'s comments")
    marker = f"Queue program shadow, {result['day']} (UTC)"
    old = next((c["body"] for c in comments if (c.get("body") or "").startswith(marker)), "")
    body = render(marker, fold(re.search(r"<!-- queue-shadow (.*) -->", old), result))
    write = lambda method, url, payload: comments if method == "GET" else \
        forge.wrote(forge_pr.fgj_api, f"the shadow's comment on #{number}", method, url, payload, timeout=q.FORGE_SECS)
    forgejo_pr_comment.upsert(write, "", repo, number, body)


def post(result_path, tape_path):
    """The one forge write the shadow makes: this tick's result folded into the day's comment. It never raises, and it
    removes the tape unless the tick differed."""
    try:
        result = json.loads(pathlib.Path(result_path).read_text())
    except (OSError, ValueError) as err:
        result = {"day": day(), "run": os.environ.get("GITHUB_RUN_NUMBER", ""), "verdict": "unread",
                  "rows": [["tick", "", "—", f"unread: the compare step left no result ({type(err).__name__}): cut at its timeout?", "unread"]]}
    try:
        say(result)
    except (Exception, SystemExit) as err:
        print(f"queue shadow: the day's comment was not written: {err}"[:300])
    if result["verdict"] != "differed":
        with contextlib.suppress(OSError):
            os.remove(tape_path)
    return 0


@contextlib.contextmanager
def forge_at(answer):
    """`fgj` answered by the stand-in forge `answer` at the process boundary, under the tape's seam; other commands run."""
    real = subprocess.run

    def run(command, *args, **options):
        if command[0] != "fgj":
            return real(command, *args, **options)
        if command[1:2] != ["api"]:
            return subprocess.CompletedProcess(command, 0, "", "")
        method, path = command[command.index("-X") + 1], command[command.index("-X") + 2]
        got = answer(method, path, json.loads(options["input"]) if options.get("input") else None, options.get("timeout"))
        return subprocess.CompletedProcess(command, 1 if got is None else 0, "" if got is None else json.dumps(got), "HTTP 404" if got is None else "")
    with mock.patch.object(subprocess, "run", run):
        yield


REACHED = []


def refused(method, path, payload=None, timeout=None):
    REACHED.append((method, path))
    raise AssertionError(f"the shadow reached the forge: {method} {path}")


ENV = {"MERGE_QUEUE": "on", "QUEUE_ROWS": "on", "STATE_REPORT": "on"}


@contextlib.contextmanager
def ticking(stamp, tape_path=None, writer=None):
    """A fresh two-PR git scenario on one fixed clock and commit date, so two of them hold the same shas and words; the
    tape at `tape_path`, appended through `writer` when given. Yields the stand-in forge and the forge writes it took."""
    dates = {"GIT_AUTHOR_DATE": f"@{stamp} +0000", "GIT_COMMITTER_DATE": f"@{stamp} +0000"}
    sent = []
    with mock.patch.dict(os.environ, dates), qp.scenario({1: {}, 2: {}}) as (answer, _), mock.patch.object(time, "time", lambda: stamp + 120), \
            mock.patch.object(tape, "append", writer or tape.append), mock.patch.object(tape.atexit, "register", lambda call: None):
        def kept(method, path, payload=None, timeout=None):
            if method != "GET":
                sent.append((method, path, payload))
            return answer(method, path, payload, timeout)
        with mock.patch.dict(os.environ, {tape.VAR: str(tape_path)} if tape_path else {}):
            yield kept, sent


REPO = forge_pr.repo


def live(kept, ticks=1, named=False):
    """`ticks` live ticks; `named`, the repository's name read from the checkout's remote, as the job reads it."""
    for _ in range(ticks):
        with qp.world(ENV, forge.api, [[]], holds=False), forge_at(kept), mock.patch.object(forge_pr, "repo", REPO if named else forge_pr.repo), \
                contextlib.suppress(Exception, SystemExit):
            q.main([])
    return gitrun.out(("git", "-C", str(q.ROOT.parent / "origin.git"), "for-each-ref", "--format=%(refname) %(objectname)"), timeout=30)


def tape_cases():
    """The live tick writes the same bytes and leaves the same refs with the tape off, on, on a directory and on a full
    disk; a failed append is counted, not raised; the tape holds both seams."""
    bad, stamp = [], int(time.time()) - 60
    with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp:
        on, hole, full = pathlib.Path(tmp, "on.jsonl"), pathlib.Path(tmp, "hole"), pathlib.Path(tmp, "full.jsonl")
        hole.mkdir()

        def no_space(path, line, cap):
            raise OSError(28, "No space left on device")
        sides = {}
        for name, path, writer in (("off", None, None), ("on", on, None), ("a directory", hole, None), ("a full disk", full, no_space)):
            with mock.patch.object(tape, "dropped", 0), ticking(stamp, path, writer) as (kept, sent):
                refs = live(kept, 2)
                sides[name] = (sent, refs, tape.dropped)
        if not sides["off"][0] or any(side[:2] != sides["off"][:2] for side in sides.values()):
            bad.append(f"the tape changed what the live tick did: {[(name, len(side[0]), side[1]) for name, side in sides.items()]}"[:900])
        if not (sides["a directory"][2] and sides["a full disk"][2]) or sides["on"][2] or full.exists():
            bad.append(f"failed appends were not counted, or counted where none failed: {[(name, side[2]) for name, side in sides.items()]}")
        seams = {json.loads(line)["seam"] for line in on.read_text().splitlines()} if on.exists() else set()
        if seams != {"fgj", "git"}:
            bad.append(f"the tape held the seams {seams}")
    return bad


def credential_cases():
    """No credential reaches the tape: a token in a remote URL, an extraheader, an Authorization header in a request, a
    secret in a call's environment and one in the process's own, each read back by the call it rode on."""
    bad, secrets = [], ("URLSECRET1x", "EXTRASECRET2", "HEADERSECRET3", "CALLSECRET44", "PROCSECRET55")
    with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp, mock.patch.dict(os.environ, {tape.VAR: f"{tmp}/t.jsonl", "GITEA_TOKEN": secrets[4]}):
        repo = f"{tmp}/r"
        git = lambda *a, **k: gitrun.run(("git", "-C", repo, *a), timeout=30, text=True, **k)
        gitrun.run(("git", "init", "-q", repo), timeout=30)
        git("remote", "add", "origin", f"https://x-access-token:{secrets[0]}@git.example/o/r.git")
        said = [git("remote", "get-url", "origin").stdout,
                git("-c", f"http.https://git.example/.extraheader=AUTHORIZATION: basic {secrets[1]}", "config", "--get-regexp", "extraheader").stdout,
                git("-c", "alias.say=!echo $DEPLOY_TOKEN $GITEA_TOKEN", "say", env={**os.environ, "DEPLOY_TOKEN": secrets[3]}).stdout]
        with forge_at(lambda method, path, payload=None, timeout=None: payload):
            said.append(forge.api("POST", "repos/o/r/echo", {"header": f"Authorization: token {secrets[2]}"}, timeout=30)["header"])
        text = pathlib.Path(f"{tmp}/t.jsonl").read_text()
        if not all(secret in "".join(said) for secret in secrets):
            bad.append(f"a credential case did not carry its secret, so it proved nothing: {said}")
        if leaked := [secret for secret in secrets if secret in text]:
            bad.append(f"the tape kept {leaked}")
        if len(text.splitlines()) != 6 or text.count(tape.HIDDEN) < 5:
            bad.append(f"the tape held {len(text.splitlines())} rows and {text.count(tape.HIDDEN)} scrubs: {text[:600]}")
    return bad


def cap_cases():
    """At its cap a tape keeps a row that fits exactly; one byte under, it stops there and its last row says so."""
    bad = []
    with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp, mock.patch.object(time, "time", lambda: 1.0):
        probe = f"{tmp}/probe.jsonl"
        with mock.patch.dict(os.environ, {tape.VAR: probe}):
            gitrun.run(("git", "--version"), timeout=30)
        size = len(pathlib.Path(probe).read_bytes())
        for cap, kept in ((2 * size, 2), (2 * size - 1, 1)):
            path = f"{tmp}/{cap}.jsonl"
            with mock.patch.dict(os.environ, {tape.VAR: path}), mock.patch.object(tape, "CAP", cap), mock.patch.object(tape, "dropped", 0):
                for _ in range(3):
                    gitrun.run(("git", "--version"), timeout=30)
                rows = [json.loads(line) for line in pathlib.Path(path).read_text().splitlines()]
                if len(rows) != kept + 1 or any("capped" in row for row in rows[:-1]) or rows[-1].get("capped") != cap or tape.dropped != 3 - kept:
                    bad.append(f"a cap of {cap} over rows of {size} bytes kept {rows}, dropping {tape.dropped}"[:600])
    return bad


def replay_cases():
    """A replay answers each call with its first answer, marks a call answered differently later, and an untaped call
    raises Untaped without running anything: no git, no fgj."""
    bad = []
    with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp, mock.patch.dict(os.environ, {tape.VAR: f"{tmp}/t.jsonl"}):
        repo = f"{tmp}/r"
        git = lambda *a: gitrun.run(("git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@t", *a), timeout=30, text=True)
        gitrun.run(("git", "init", "-q", repo), timeout=30)
        heads = [git("commit", "-q", "--allow-empty", "-m", "x") and git("rev-parse", "HEAD").stdout for _ in range(2)]
        pathlib.Path(repo, "f").write_bytes(b"r\xe9sum\xe9\n")
        git("add", "f"), git("commit", "-qm", "latin-1")
        raw = gitrun.run(("git", "-C", repo, "cat-file", "-p", "HEAD:f"), timeout=30).stdout
        os.environ.pop(tape.VAR)
        replay = tape.Replay(f"{tmp}/t.jsonl")

        def reached(*a, **k):
            raise AssertionError("the replay ran a process")
        with mock.patch.object(subprocess, "Popen", reached), mock.patch.object(subprocess, "run", reached):
            first = replay.run(("git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@t", "rev-parse", "HEAD"), timeout=30, text=True).stdout
            # Invariant: a call that read bytes gets bytes back, an empty stderr beside them included (a round's diff).
            if replay.run(("git", "-C", repo, "cat-file", "-p", "HEAD:f"), timeout=30).stdout != raw or raw != b"r\xe9sum\xe9\n":
                bad.append(f"a call that read {raw!r} as bytes was answered otherwise")
            for call in (lambda: replay.run(("git", "-C", repo, "status"), timeout=30),
                         lambda: forge.api("GET", "repos/o/r/pulls/1", timeout=30, run=replay.fgj)):
                try:
                    call()
                    bad.append("an untaped call was answered")
                except tape.Untaped:
                    pass
        if first != heads[0] or len(replay.again) != 1 or len(replay.missed) != 2:
            bad.append(f"the replay answered {first!r} for {heads}, again {replay.again}, missed {replay.missed}")
    return bad


def rows_cases():
    """Each act kind's write planted on one side alone is one difference keyed by the write, named for its PR; a changed
    payload pairs the two; both sides alike are none."""
    bad, sha = [], "a" * 40
    heads = {sha: "#7"}
    writes = [("POST", f"repos/o/r/statuses/{sha}", json.dumps({"context": q.WOULD, "description": "x"})),
              ("POST", "repos/o/r/issues/7/comments", json.dumps({"body": "hi"})), ("POST", "repos/o/r/issues/7/labels", json.dumps({"labels": [1]})),
              ("DELETE", "repos/o/r/issues/7/labels/1", None), ("PATCH", "repos/o/r/pulls/7", json.dumps({"base": "main"})),
              ("fgj", "pr", "update", "-R", "o/r", "7"), ("push", "-q", "--force", "origin", "tree t1\nm:refs/heads/queue/candidate")]
    if differences(writes, writes):
        bad.append(f"two like sides differed: {differences(writes, writes)}")
    for i, row in enumerate(writes):
        found = differences(writes[:i] + writes[i + 1:], writes)
        named = subject(row[1], heads) if row[0] not in ("push", "fgj") else row[-1]
        if found != [(keyed(row)[0], None, keyed(row)[1])] or named not in ("#7", "7", row[-1]):
            bad.append(f"{row[:2]} on the program's side alone read {found}, named {named}")
    two = [("POST", "repos/o/r/issues/7/comments", json.dumps({"body": body})) for body in ("one", "two")]
    if differences(two, two[::-1]):
        bad.append(f"two comments on one PR in the other order differed: {differences(two, two[::-1])}")
    changed_row = ("POST", "repos/o/r/issues/7/comments", json.dumps({"body": "ho"}))
    if differences(writes, writes[:1] + [changed_row] + writes[2:]) != [(keyed(changed_row)[0], keyed(writes[1])[1], keyed(changed_row)[1])]:
        bad.append("a changed payload did not pair the two sides")
    return bad


def issue_forge(fail=""):
    """A stand-in forge holding the differences issue and its comments; `fail` refuses every write, or everything."""
    issues, comments, calls = [], [], []

    def answer(method, path, payload=None, timeout=None):
        calls.append((method, path))
        rest = path.split("/", 3)[3]
        if fail == "everything":
            return {"message": "database is locked"}
        if method == "GET" and "page=" in rest and not rest.endswith("page=1"):
            return []
        if rest.startswith("issues?state=open"):
            return issues
        if rest.startswith("labels?"):
            return [{"name": "area:forge-ci", "id": 5}]
        if fail and method != "GET":
            return {"message": "database is locked"}
        if rest == "issues":
            issues.append({**payload, "number": 40, "state": "open", "user": {"login": pr_review.BOT}})
            return issues[-1]
        if rest == "issues/40/comments":
            if method == "POST":
                comments.append({"id": 100 + len(comments), "body": payload["body"]})
            return comments if method == "GET" else comments[-1]
        if rest.startswith("issues/comments/") and method == "PATCH":
            held = next(c for c in comments if c["id"] == int(rest.rsplit("/", 1)[1]))
            held["body"] = payload["body"]
            return held
        raise AssertionError(f"the shadow wrote {method} {path}")
    return answer, comments, calls


def comment_cases():
    """Two ticks a day edit one comment, a repeat counted on its row; a new day starts a new one; the row cap names its
    cut at the cap and not under it; a refused write does not raise; the tape goes unless its tick differed."""
    bad, row = [], ["#7", "aaaaaaaaaa", "—", "POST statuses/aaaaaaaaaa yi/would: x", "differed"]
    answer, comments, calls = issue_forge()
    with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp, forge_at(answer), mock.patch.object(forge_pr, "repo", lambda: "apex/yi"), \
            contextlib.redirect_stdout(io.StringIO()):
        result, tape_path = pathlib.Path(tmp, "r.json"), pathlib.Path(tmp, "t.jsonl")
        for when, verdict, rows in (("2026-12-02", "differed", [row]), ("2026-12-02", "differed", [row]), ("2026-12-03", "matched", [])):
            tape_path.write_text("")
            result.write_text(json.dumps({"day": when, "run": "9", "verdict": verdict, "rows": rows}))
            post(result, tape_path)
            if tape_path.exists() != (verdict == "differed"):
                bad.append(f"a {verdict} tick left the tape {'in place' if tape_path.exists() else 'gone'}")
        first = comments[0]["body"] if comments else ""
        if len(comments) != 2 or "| #7 | aaaaaaaaaa | — | POST statuses/aaaaaaaaaa yi/would: x | differed | 2 | 9 |" not in first \
                or "Ticks compared 2: matched 0, differed 2, unread 0, explained 0." not in first or "matched 1," not in comments[1]["body"]:
            bad.append(f"two ticks and a new day wrote {comments}"[:900])
        if [path for method, path in calls if method != "GET" and not re.fullmatch(r"repos/apex/yi/issues(/40/comments|/comments/\d+)?", path)]:
            bad.append(f"the shadow wrote outside its issue: {calls}")
        for rows, cut in ((ROW_CAP, False), (ROW_CAP + 3, True)):
            result.write_text(json.dumps({"day": f"2027-01-0{rows % 9}", "run": "9", "verdict": "differed",
                                          "rows": [[f"#{n}", "", "—", "x", "differed"] for n in range(rows)]}))
            post(result, tape_path)
            body = comments[-1]["body"]
            if (f"[… {ROW_CAP} of {ROW_CAP + 3} distinct rows kept, cap {ROW_CAP}" in body) != cut or body.count("\n| #") != ROW_CAP:
                bad.append(f"{rows} rows rendered {body.count(chr(10) + '| #')} with the cut line {'missing' if cut else 'present'}")
    for fail in ("writes", "everything"):
        answer, comments, _ = issue_forge(fail)
        with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp, forge_at(answer), mock.patch.object(forge_pr, "repo", lambda: "apex/yi"), \
                contextlib.redirect_stdout(io.StringIO()) as said:
            pathlib.Path(tmp, "r.json").write_text(json.dumps({"day": "2026-12-02", "run": "9", "verdict": "differed", "rows": [row]}))
            try:
                post(pathlib.Path(tmp, "r.json"), pathlib.Path(tmp, "t.jsonl"))
            except BaseException as err:
                bad.append(f"a forge refusing {fail} raised {err!r}")
            if "database is locked" not in said.getvalue() and "did not list" not in said.getvalue():
                bad.append(f"a forge refusing {fail} went unsaid: {said.getvalue()!r}")
    return bad


def shadow_cases():
    """A recorded tick's tape through the whole shadow: the same tick matches; a planted difference in it is a `differed`
    row for its write; a `yi/state` difference alone is the clock, explained; a PR read twice with a different answer is a
    re-read, explained; a read the tape lacks makes its PR `unread`, counted and never fetched; and the day's comment
    reads it. The program never reaches the forge, and its build takes the PRs' heads from the job's checkout."""
    bad, stamp = [], int(time.time()) - 60
    with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp, ticking(stamp, f"{tmp}/tape.jsonl") as (kept, _):
        live(kept, named=True)
        os.environ.pop(tape.VAR)
        # The job's checkout: origin is the forge, so a scratch clone of it holds no refs/pull/N/head.
        gitrun.out(("git", "-C", str(q.ROOT), "remote", "set-url", "origin", "https://git.example.invalid/apex/yi.git"), timeout=30)
        rows = pathlib.Path(tmp, "tape.jsonl").read_text().splitlines()
        status = lambda line, context: "/statuses/" in line and json.loads(json.loads(line)["input"] or "{}").get("context") == context
        number = lambda line, n: f"/issues/{n}/comments" in line and '"GET"' in line

        def edited(line, context, words):
            row = json.loads(line)
            row["input"] = json.dumps({**json.loads(row["input"]), "description": words})
            return json.dumps(row)
        first_state = next(i for i, line in enumerate(rows) if status(line, q.STATE))
        again = [json.dumps({**json.loads(next(line for line in rows if number(line, n))), "stdout": "[]"}) for n in (1, 2)]
        variants = (("as recorded", rows, "matched", None),
                    ("no candidate push", [line for line in rows if '"push"' not in line], "differed", "refs/heads/queue/candidate"),
                    ("a yi/state worded otherwise", [edited(line, q.STATE, "x") if i == first_state else line for i, line in enumerate(rows)],
                     "explained", "explained: clock"),
                    ("each PR re-read and its yi/state worded otherwise", [edited(line, q.STATE, "x") if status(line, q.STATE) else line for line in rows]
                     + again, "explained", "explained: re-read"),
                    ("#2's comments untaped", [line for line in rows if not number(line, 2)], "unread", "#2"))
        got = {}
        for at, (name, lines, want, named) in enumerate(variants):
            pathlib.Path(tmp, f"{at}.jsonl").write_text("\n".join(lines) + "\n")
            with qp.world(ENV, forge.api, [[]], holds=False), forge_at(refused), mock.patch.object(forge_pr, "repo", REPO):
                try:
                    got[name] = compare(pathlib.Path(tmp, f"{at}.jsonl"))
                except BaseException as err:
                    got[name] = (f"raised {err!r}", [])
            verdict, found = got[name]
            if verdict != want or named and not any(named in row for row in found) or "differed" in {row[4] for row in found} and want != "differed":
                bad.append(f"{name}: read {verdict} with {found}, not {want} naming {named}"[:900])
        if REACHED:
            bad.append(f"the shadow reached the forge: {REACHED}")
        if not any(json.loads(line)["seam"] == "git" and "refs/pull/1/head" in json.loads(line)["command"] for line in rows):
            bad.append("the live tick fetched no head, so the heads the shadow's build serves were never needed")
        answer, comments, _ = issue_forge()
        result = pathlib.Path(tmp, "r.json")
        with forge_at(answer), mock.patch.object(forge_pr, "repo", lambda: "apex/yi"), contextlib.redirect_stdout(io.StringIO()):
            with qp.world(ENV, forge.api, [[]], holds=False), forge_at(refused), mock.patch.object(forge_pr, "repo", REPO):
                run_compare(pathlib.Path(tmp, "1.jsonl"), result)
            post(result, pathlib.Path(tmp, "1.jsonl"))
        want = "| refs/heads/queue/candidate |  | — | push refs/heads/queue/candidate tree "
        if not comments or want not in comments[0]["body"] or "Ticks compared 1: matched 0, differed 1, unread 0, explained 0." not in comments[0]["body"]:
            bad.append(f"the day's comment after a planted difference read {comments}"[:900])
    return bad


def push_cases():
    """In shadow a recorded push moves the scratch clone's tracking ref as the forge's answer would, so the candidate built
    after main's record builds on that record, and nothing reaches the real origin."""
    bad = []
    with qp.scenario({}):
        origin = q.ROOT.parent / "origin.git"
        before = gitrun.out(("git", "-C", str(origin), "rev-parse", "main"), timeout=30).strip()
        with qp.recording(heads={"main": before}) as writes:
            q.git("fetch", "-q", "origin", "main")
            q.git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "a record")
            made = q.git("rev-parse", "HEAD").stdout.strip()
            q.git("push", "-q", "origin", "HEAD:main")
            moved = q.git("rev-parse", "origin/main").stdout.strip()
        after = gitrun.out(("git", "-C", str(origin), "rev-parse", "main"), timeout=30).strip()
        if moved != made or after != before or writes != [("push", "-q", "origin", "HEAD:main")]:
            bad.append(f"a recorded push left origin/main at {moved[:10]}, not {made[:10]}; the real origin at {after[:10]}, was {before[:10]}; rows {writes}")
    return bad


def selfcheck():
    os.environ.pop(tape.VAR, None)
    bad = []
    for case in (tape_cases, credential_cases, cap_cases, replay_cases, rows_cases, comment_cases, push_cases, shadow_cases):
        with contextlib.redirect_stdout(io.StringIO()):
            try:
                found = case()
            except Exception as err:
                found = [f"raised {err!r}"]
        bad += [f"{case.__name__}: {line}" for line in found]
    for line in bad:
        print(f"FAIL queue shadow selfcheck: {line}")
    if bad:
        return 1
    print("ok   queue shadow selfcheck")
    return 0


if __name__ == "__main__":
    args = sys.argv[1:]
    if args == ["--selfcheck"]:
        sys.exit(selfcheck())
    if len(args) == 3 and args[0] in ("compare", "post"):
        sys.exit((run_compare if args[0] == "compare" else post)(*args[1:]))
    sys.exit(2)
