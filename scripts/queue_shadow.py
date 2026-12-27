#!/usr/bin/env python3
"""The queue program in shadow beside the live tick, reading the tape of that tick's own forge and git calls, never the forge.

    queue_shadow.py compare <tape> <result>   decide the tick from the tape alone and compare the program's writes with the tick's
    queue_shadow.py post <result> <tape> [bot]  fold the result into the bot's day comment on the differences issue; keep the tape only if it differed
    queue_shadow.py --selfcheck

queue.yml runs both after the tick under QUEUE_SHADOW=on, each bounded and unable to fail the job (#2546)."""
import contextlib, datetime, io, itertools, json, os, pathlib, re, shutil, subprocess, sys, tempfile, time
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "scripts"), str(ROOT / "scripts/guardrails"), str(ROOT / "python/yi_sdk/src/yi_sdk/kit")]
import forge, forge_pr, forgejo_pr_comment, gitrun, pr_queue as q, pr_review, queue_program as qp, shadow, tape
from shadow import ORDER, SHA, clip, differences, keyed, status_of

TITLE = "Queue program shadow differences"
ABOUT = ("The merge queue's program (scripts/queue_program.py) runs in shadow after each live tick, over a tape of that tick's own "
         "forge and git calls, and never asks the forge anything (#2546). One comment a day, edited in place, holds that day's "
         "differences between what the tick wrote and what the program would have, one comment per bot (the review bot's from "
         "scripts/review_program.py, the fixer's from scripts/fixer_program.py). Unset the forge variables QUEUE_SHADOW, REVIEW_SHADOW "
         "and FIXER_SHADOW to stop them.")
ROW_CAP = 50
# A day comment's first line and its state block, each written and read back through these alone.
HEAD, STATE = "{} program shadow, {} (UTC)", re.compile(r"<!-- queue-shadow (.*) -->")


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


def subject(text, heads):
    """The pull request `text` (a path, a command, a ref) is about, as `#N`, else None."""
    if found := re.search(r"/(?:pulls|issues)/(\d+)|refs/pull/(\d+)/head", text):
        return f"#{found.group(1) or found.group(2)}"
    return next((heads[sha] for sha in SHA.findall(text) if sha in heads), None)


def act(at, payload, brief=False):
    if payload is None:
        return "—"
    if at[0] == "push":
        return clip(f"push {at[1]}" + (f" tree {payload.split('tree ', 1)[1][:10]}" if "tree " in payload else ""))
    if at[0] == "fgj":
        return clip(" ".join(at[1:3]))
    body = json.loads(payload) if payload else {}
    words = ageless(body.get("description") or "") if body.get("context") == q.STATE else body.get("description")
    what = f"{body.get('context')}" + ("" if brief else f": {words}") if "context" in body else body.get("body") or (json.dumps(body) if body else "")
    return clip(f"{at[0]} {at[1].split('/', 3)[-1]} {what}")


def field(ours, theirs, said):
    # Invariant: a state's age is left out here as in its act, so one difference every tick folds into one row.
    return shadow.field(ours, theirs, said, lambda key, side: ageless(side[key]) if key == "description" and side.get("context") == q.STATE else side[key])


def ageless(description):
    """A `yi/state` description without what the clock alone moves: its age in hours and its `parked` flag."""
    return re.sub(r"\(\d+ h, ", "(", description).removesuffix(" parked")


def clock(at, ours, theirs, old):
    """Whether a difference is the clock alone: `yi/state` words equal but for the age, on both sides; or on one side only,
    equal to what the head already carries (`old`), so only the age or the `parked` flag moved, which the clock decides."""
    sides = [status_of(at, payload) for payload in (ours, theirs) if payload is not None]
    if not sides or any(side is None or side.get("context") != q.STATE for side in sides):
        return False
    words = {ageless(side.get("description") or "") for side in sides}
    return len(words) == 1 and (len(sides) == 2 or words == {ageless(old)})


def target(command):
    """What a taped call names: an fgj call's path, a git call's whole command line."""
    return command[command.index("-X") + 2] if "-X" in command else command[-1] if command[0] == "fgj" else " ".join(command)


def changed(replay, every, heads):
    """The pull requests the live tick read twice from the forge and got a different answer, with no write of the tick's
    about that pull request before the second: the same call answered otherwise, or the PR re-read with its head or labels
    moved from the open listing. A git read never counts, and neither does a change the tick's own write could have made."""
    listed, seen, wrote, moved = {pr["number"]: pr for pr in every}, {}, set(), set()
    for row in replay.rows:
        command = row["command"]
        if row["seam"] != "fgj":
            continue
        who = subject(target(command), heads)
        if command[1:2] != ["api"] or "-X" in command and command[command.index("-X") + 1] != "GET":
            wrote.add(who)
            continue
        at, answer = tape.key("fgj", command, row["input"]), [row.get(k) for k in ("stdout", "exit", "raised")]
        if who in wrote:
            continue
        if seen.setdefault(at, answer) != answer:
            moved.add(who)
        number = re.fullmatch(r"repos/[^/]+/[^/]+/pulls/(\d+)", target(command))
        if number and row.get("exit") == 0 and (pr := listed.get(int(number.group(1)))):
            again = json.loads(row["stdout"])
            if [again.get("head", {}).get("sha"), sorted(label["name"] for label in again.get("labels") or [])] != \
                    [pr["head"]["sha"], sorted(label["name"] for label in pr.get("labels") or [])]:
                moved.add(who)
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
    told = [line for line in said.getvalue().splitlines() if line.startswith(("queue:", "the program's tick stopped"))]
    moved, rows, last = changed(replay, every, heads), [], (told or [""])[-1]
    for at, ours, theirs in differences(live_writes(replay), program):
        who = subject(at[1], heads) if at[0] not in ("push", "fgj") else f"#{at[-1]}" if at[0] == "fgj" else None
        who = who or (at[1] if at[0] == "push" else at[1].split("/", 3)[-1])
        # Invariant: a re-read explains only the report's own status words, the one write that reads the facts it re-read.
        verdict = ("unread" if who in lacking or "tick" in lacking else "explained: re-read" if who in moved and status_of(at, ours or theirs)
                   else "explained: clock" if clock(at, ours, theirs, carried(snap, at)) else "differed")
        # Invariant: rows keep the live tick's write order, the program's own writes after, so `first` is where it parted.
        shown, verdict = shadow.cells(at, ours, theirs, verdict, rows, act, last, field)
        rows.append([who, sha_of(who, every), *shown, verdict])
    for who, what in lacking.items():
        if who not in {row[0] for row in rows}:
            rows.append([who, sha_of(who, every), "—", clip(f"unread: {what}"), "unread"])
    return shadow.verdict_of(rows), list(dict.fromkeys(tuple(row) for row in rows))


def carried(snap, at):
    """The `yi/state` words the head already carried when the tick began, from the snapshot; "" when it holds none."""
    sha = at[1].rsplit("/", 1)[-1]
    with contextlib.suppress(Exception, SystemExit, qp.Unread):
        return q.old_status(snap.get("statuses", sha) or [], q.STATE)
    return ""


def sha_of(who, every):
    return next((pr["head"]["sha"][:10] for pr in every if f"#{pr['number']}" == who), "")


def day():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")


def run_compare(path, out, bot="queue", decide=None):
    """`decide` (the queue's `compare` by default) into the result file, under `bot`'s name; a shadow that could not compare
    says so as an unread tick, never as an exit."""
    os.environ.pop(tape.VAR, None)
    try:
        verdict, rows = (decide or compare)(path)
    except (Exception, SystemExit, qp.Unread) as err:
        verdict, rows = "unread", [("tick", "", "—", clip(f"unread: the shadow could not compare: {err}"), "unread")]
    for row in rows:
        print(f"{bot} shadow: {' | '.join(row)}")
    result = {"bot": bot, "day": day(), "run": os.environ.get("GITHUB_RUN_NUMBER", ""), "verdict": verdict, "rows": [list(row) for row in rows]}
    pathlib.Path(out).write_text(json.dumps(result))
    print(f"{bot} shadow: {verdict}, {len(rows)} row(s)")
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


def cell(value):
    """A table cell that cannot close the state comment, break the table or mention anyone: PR text lands here."""
    text = " ".join(str(value).split()).replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
    return text.replace("|", "\\|").replace("@", "@\u200b")


def render(marker, state, bot="queue"):
    tally = state["tally"]
    lines = [marker, "", f"Ticks compared {tally['compared']}: " + ", ".join(f"{name} {tally[name]}" for name in ("matched", "differed", "unread", "explained")) + ".", ""]
    if state["rows"]:
        lines += ["| PR | head | live act | program act | verdict | ticks | last run |", "|---|---|---|---|---|---|---|"]
        lines += [f"| {' | '.join(map(cell, row))} |" for row in state["rows"]]
    if state["cut"]:
        lines.append(f"[… {len(state['rows'])} of {len(state['rows']) + state['cut']} distinct rows kept, cap {ROW_CAP} (queue_shadow.ROW_CAP); "
                     "the rest are in each run's job log, on its `{bot} shadow:` lines]")
    lines += ["", f"A run whose tick differed kept its tape in that job's runner temp directory, which the runner "
              "clears with the job: this forge's workflows use no artifact action. The run's own log holds its rows.",
              "<!-- queue-shadow " + json.dumps(state).replace("<", "\\u003c").replace(">", "\\u003e").replace("@", "\\u0040") + " -->"]
    return "\n".join(lines) + "\n"


def about(comments, before):
    """The issue's body: what the shadows are, then each bot's finished days (those before `before`) summed in one row,
    read from the bots' own day comments."""
    days = {}
    for body in (c.get("body") or "" for c in comments):
        head, state = re.match(re.escape(HEAD).replace(r"\{\}", r"(\S+)") + "\n", body), STATE.search(body)
        # A state that does not parse is left out, and of two comments for one day the first counts, as `say` folds into it.
        with contextlib.suppress(ValueError, LookupError, TypeError):
            if head and state and head.group(2) < before:
                tally = json.loads(state.group(1))["tally"]
                days.setdefault(head.group(1).lower(), {}).setdefault(head.group(2), {name: int(tally[name]) for name in ("compared", *ORDER)})
    lines = [ABOUT, "", f"Every day finished before {before} (UTC), summed per bot:", "",
             "| bot | first day | days | ticks | " + " | ".join(ORDER) + " | days that differed or went unread |", "|---|---|---|---|---|---|---|---|---|"]
    for bot, held in sorted(days.items()):
        odd = ", ".join(day for day, tally in sorted(held.items()) if tally["differed"] or tally["unread"])
        lines.append(f"| {bot} | {min(held)} | {len(held)} | " + " | ".join(str(sum(t[name] for t in held.values())) for name in ("compared", *ORDER))
                     + f" | {odd or 'none'} |")
    return "\n".join(lines if days else lines[:1]) + "\n"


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
    # Invariant: only the bot's own comment holds the day, so a person's comment that copies the marker cannot steer it.
    comments = [c for c in comments if (c.get("user") or {}).get("login") == pr_review.BOT]
    # Invariant: each bot has its own day comment on the one issue, so the queue's marker reads as it always has.
    bot = result.get("bot", "queue")
    marker = HEAD.format(bot.capitalize(), result["day"])
    old = next((c["body"] for c in comments if (c.get("body") or "").startswith(marker)), "")
    body = render(marker, fold(STATE.search(old), result), bot)
    write = lambda method, url, payload: comments if method == "GET" else \
        forge.wrote(forge_pr.fgj_api, f"the shadow's comment on #{number}", method, url, payload, timeout=q.FORGE_SECS)
    sent = forgejo_pr_comment.upsert(write, "", repo, number, body)
    # One more write a day per bot, not per tick: the body is summed again only when a bot's day comment is new and landed.
    if have and not old and not isinstance(sent, forge.Unconfirmed):
        forge_pr.alarm(repo, None, TITLE, about(comments, result["day"]), have, timeout=q.FORGE_SECS)


def post(result_path, tape_path, bot="queue"):
    """The shadow's forge writes: this tick's result folded into `bot`'s day comment, and on a new day the issue's body. It never raises, and it
    removes the tape unless the tick differed."""
    try:
        result = json.loads(pathlib.Path(result_path).read_text())
    except (OSError, ValueError) as err:
        result = {"bot": bot, "day": day(), "run": os.environ.get("GITHUB_RUN_NUMBER", ""), "verdict": "unread",
                  "rows": [["tick", "", "—", f"unread: the compare step left no result ({type(err).__name__}): cut at its timeout?", "unread"]]}
    try:
        say(result)
    except (Exception, SystemExit) as err:
        print(f"{bot} shadow: the day's comment was not written: {err}"[:300])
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
        method, path = (command[command.index("-X") + 1], command[command.index("-X") + 2]) if "-X" in command else ("GET", command[-1])
        got = answer(method, path, json.loads(options["input"]) if options.get("input") else None, options.get("timeout"))
        # A raw answer (a diff) is served as its text, as the forge serves it.
        out = "" if got is None else got if isinstance(got, str) else json.dumps(got)
        return subprocess.CompletedProcess(command, 1 if got is None else 0, out, "HTTP 404" if got is None else "")
    with mock.patch.object(subprocess, "run", run):
        yield


REACHED = []


def refused(method, path, payload=None, timeout=None):
    REACHED.append((method, path))
    raise AssertionError(f"the shadow reached the forge: {method} {path}")


ENV = {"MERGE_QUEUE": "on", "QUEUE_ROWS": "on", "STATE_REPORT": "on"}
# The forge job's own marker, without which the tape records nothing.
JOB = {"GITHUB_ACTIONS": "true"}


@contextlib.contextmanager
def ticking(stamp, tape_path=None, writer=None):
    """A fresh two-PR git scenario on one fixed clock and commit date, so two of them hold the same shas and words; the
    tape at `tape_path`, appended through `writer` when given. Yields the stand-in forge and the forge writes it took."""
    dates = qp.dates(stamp)
    sent = []
    with mock.patch.dict(os.environ, dates), qp.scenario({1: {}, 2: {}}) as (answer, _), mock.patch.object(time, "time", lambda: stamp + 120), \
            mock.patch.object(tape, "append", writer or tape.append), mock.patch.object(tape.atexit, "register", lambda call: None):
        def kept(method, path, payload=None, timeout=None):
            if method != "GET":
                sent.append((method, path, payload))
            return answer(method, path, payload, timeout)
        with mock.patch.dict(os.environ, {tape.VAR: str(tape_path), **JOB} if tape_path else {}):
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
    with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp, mock.patch.dict(os.environ, {tape.VAR: f"{tmp}/t.jsonl", "GITEA_TOKEN": secrets[4], **JOB}):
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


def scrub_cases():
    """A 200,000-character answer of one unbroken word is taped inside 20 s: the unbounded URL pattern took 5 s on 50,000
    and grows with the square, so about 80 s here, while a loaded forge runner took 3 s on 1 MB of the bounded ones, which
    a 2 s limit read as a failure; every credential spelling is hidden and nothing near one is; an answer past FIELD_CAP is
    cut, said, and untaped on replay; and outside a forge job nothing is taped at all."""
    bad = []
    with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp:
        line = f"{tmp}/t.jsonl"
        answer = lambda out: (lambda: subprocess.CompletedProcess(("git", "x"), 0, out, ""))
        with mock.patch.dict(os.environ, {tape.VAR: line, **JOB}):
            started = time.monotonic()
            tape.taped("git", ("git", "show"), None, answer("x" * 200_000))
            if time.monotonic() - started > 20:
                bad.append(f"a 200,000-character word took {time.monotonic() - started:.1f} s to tape")
        secrets = {"MY_API_KEY": "KEYSECRET11", "GH_PAT": "PATSECRET22", "PAT_FORGE": "PATSECRET33"}
        said = ("https://h/x?access_token=QSECRET1&a=1", "https://h/x?token=QSECRET2", "https://h/x?a=1&token=QSECRET3",
                "X-Api-Key: HSECRET4", "Private-Token: HSECRET5", "[sha: ESECRET6]", '{"header": "X-Api-Key: HSECRET7"}', *secrets.values())
        kept = {"PATH": os.environ.get("PATH", ""), "json": '{"original_author_id": 0, "author": "jack"}', "prose": "the key point"}
        with mock.patch.dict(os.environ, {**secrets, "PATH": kept["PATH"]}):
            text = tape.scrub(" ".join(said) + " " + " ".join(kept.values()))
        if leaked := [secret for secret in ("QSECRET1", "QSECRET2", "QSECRET3", "HSECRET4", "HSECRET5", "ESECRET6", "HSECRET7", *secrets.values()) if secret in text]:
            bad.append(f"the scrub kept {leaked}: {text[:400]}")
        if lost := [name for name, value in kept.items() if value not in text]:
            bad.append(f"the scrub hid {lost}, which hold no credential: {text[-300:]}")
        # The closed listing's PR body that broke the open listing on 2026-12-14, and its neighbours in each pattern.
        bodies = ['and then gave the keys: "Tab, enter, and right arrow are accepted"', 'Authorization: "x"', 'https://"a@b',
                  'a?token=\\"q', '[sha: "e"]']
        try:
            json.loads(tape.scrub(json.dumps([{"body": body} for body in bodies])))
        except ValueError as err:
            bad.append(f"a scrubbed JSON answer no longer parses: {err}")
        cut = f"{tmp}/cut.jsonl"
        with mock.patch.dict(os.environ, {tape.VAR: cut, **JOB}), mock.patch.object(tape, "FIELD_CAP", 9):
            tape.taped("git", ("git", "log"), None, answer("y" * 10))
            tape.taped("git", ("git", "status"), None, answer("y" * 9))
        row = json.loads(pathlib.Path(cut).read_text().splitlines()[0])
        replay = tape.Replay(cut)
        try:
            replay.run(("git", "log"), timeout=30)
            bad.append("an answer past FIELD_CAP replayed")
        except tape.Untaped:
            pass
        if row["stdout"] is not None or "past tape.FIELD_CAP 9" not in row.get("stdout_cut", "") or replay.run(("git", "status"), timeout=30, text=True).stdout != "y" * 9:
            bad.append(f"an answer at FIELD_CAP and one past it were taped as {pathlib.Path(cut).read_text()[:400]}")
        outside = f"{tmp}/outside.jsonl"
        with mock.patch.dict(os.environ, {tape.VAR: outside, "GITHUB_ACTIONS": ""}):
            tape.taped("git", ("git", "show"), None, answer("z"))
        if os.path.exists(outside):
            bad.append("QUEUE_TAPE outside a forge job taped a call")
    return bad


def cap_cases():
    """At its cap a tape keeps a row that fits exactly; one byte under, it stops there and its last row says so."""
    bad = []
    with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp, mock.patch.object(time, "time", lambda: 1.0):
        probe = f"{tmp}/probe.jsonl"
        with mock.patch.dict(os.environ, {tape.VAR: probe, **JOB}):
            gitrun.run(("git", "--version"), timeout=30)
        size = len(pathlib.Path(probe).read_bytes())
        for cap, kept in ((2 * size, 2), (2 * size - 1, 1)):
            path = f"{tmp}/{cap}.jsonl"
            with mock.patch.dict(os.environ, {tape.VAR: path, **JOB}), mock.patch.object(tape, "CAP", cap), mock.patch.object(tape, "dropped", 0):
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
    with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp, mock.patch.dict(os.environ, {tape.VAR: f"{tmp}/t.jsonl", **JOB}):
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
    # Incident: the live tick's label DELETE has no body, which read as no write, so a landing's row said `— | —`.
    gone = differences(writes, writes[:3] + writes[4:])
    if [act(at, ours) for at, ours, _ in gone] != ["DELETE issues/7/labels/1"] or [act(at, theirs) for at, _, theirs in gone] != ["—"]:
        bad.append(f"a DELETE on one side read {[(act(at, a), act(at, b)) for at, a, b in gone]}")
    note = lambda n, body: ("POST", f"repos/o/r/issues/{n}/comments", json.dumps({"body": body}))
    if [at[1] for at, _, _ in differences([note(7, "a"), note(8, "b"), note(7, "c")], [note(7, "a"), note(8, "B"), note(7, "C")])] \
            != ["repos/o/r/issues/8/comments", "repos/o/r/issues/7/comments"]:
        bad.append("a later write to a path already written came before an earlier write elsewhere, so `first` named the wrong row")
    say = lambda context, words: ("POST", f"repos/o/r/statuses/{sha}", json.dumps({"context": context, "description": words}))
    paired = differences([say(q.STATE, "x"), say(q.WOULD, "y")], [say(q.WOULD, "y2"), say(q.STATE, "x2")])
    if [field(ours, theirs, "")[0] for _, ours, theirs in paired] != ['description: "x"', 'description: "y"']:
        bad.append(f"two statuses on one head written in opposite orders paired across contexts: {paired}")
    message = "push -q --force origin tree t1\nMerge pull request 'x' (#7)\n\nQueue base tree {}.:refs/heads/queue/candidate"
    for ours, theirs, want in ((message.format("b1"), message.format("b2"), ["line 4: Queue base tree b1.:refs/heads/queue/candidate",
                                                                             "line 4: Queue base tree b2.:refs/heads/queue/candidate"]),
                               ('{"state": "closed", "x": 1}', '{"state": "open", "x": 1}', ['state: "closed"', 'state: "open"']),
                               ('{"body": "hi"}', None, ["", "absent; the program last said: queue: dropping it"])):
        if (got := field(ours, theirs, "queue: dropping it")) != want:
            bad.append(f"{ours!r} against {theirs!r} named {got}, not {want}")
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
        if method != "GET" and (fail == "writes" or fail == "comments" and "comments" in rest):
            return {"message": "database is locked"}
        if rest == "issues":
            issues.append({**payload, "number": 40, "state": "open", "user": {"login": pr_review.BOT}})
            return issues[-1]
        if rest == "issues/40":
            issues[0]["body"] = payload["body"]
            return issues[0]
        if rest == "issues/40/comments":
            if method == "POST":
                comments.append({"id": 100 + len(comments), "body": payload["body"], "user": {"login": pr_review.BOT}})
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
    # A person's comment that copies the day's marker and a state block of its own: it must hold nothing.
    planted = {"id": 99, "user": {"login": "mallory"}, "body": "Queue program shadow, 2026-12-02 (UTC)\n<!-- queue-shadow "
               + json.dumps({"tally": {"compared": 40, "matched": 40, "explained": 0, "unread": 0, "differed": 0}, "rows": [], "cut": 0}) + " -->"}
    # Another bot's comment for a day still running: its ticks are summed only once that day has finished.
    running = {"id": 98, "user": {"login": pr_review.BOT}, "body": planted["body"].replace("Queue", "Review").replace("12-02", "12-03")}
    answer("POST", "repos/apex/yi/issues", {"title": TITLE}, None)
    comments[:] = [planted, running]
    with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp, forge_at(answer), mock.patch.object(forge_pr, "repo", lambda: "apex/yi"), \
            contextlib.redirect_stdout(io.StringIO()):
        result, tape_path = pathlib.Path(tmp, "r.json"), pathlib.Path(tmp, "t.jsonl")
        for when, verdict, rows in (("2026-12-02", "differed", [row]), ("2026-12-02", "differed", [row]), ("2026-12-03", "matched", [])):
            tape_path.write_text("")
            result.write_text(json.dumps({"day": when, "run": "9", "verdict": verdict, "rows": rows}))
            post(result, tape_path)
            if tape_path.exists() != (verdict == "differed"):
                bad.append(f"a {verdict} tick left the tape {'in place' if tape_path.exists() else 'gone'}")
        if comments[0] != planted:
            bad.append(f"a person's comment was edited: {comments[0]}")
        comments[:] = [c for c in comments if c not in (planted, running)]
        first = comments[0]["body"] if comments else ""
        if len(comments) != 2 or "| #7 | aaaaaaaaaa | — | POST statuses/aaaaaaaaaa yi/would: x | differed | 2 | 9 |" not in first \
                or "Ticks compared 2: matched 0, differed 2, unread 0, explained 0." not in first or "matched 1," not in comments[1]["body"]:
            bad.append(f"two ticks and a new day wrote {comments}"[:900])
        if [path for method, path in calls if method != "GET" and not re.fullmatch(r"repos/apex/yi/issues(/40(/comments)?|/comments/\d+)?", path)]:
            bad.append(f"the shadow wrote outside its issue: {calls}")
        # The planted comment's forty ticks are a person's, and the second tick of a day sums nothing again.
        summed, sums = "| queue | 2026-12-02 | 1 | 2 | 0 | 0 | 0 | 2 | 2026-12-02 |", calls.count(("PATCH", "repos/apex/yi/issues/40"))
        body = answer("GET", "repos/apex/yi/issues?state=open")[0].get("body", "")
        if summed not in body or body.count("\n| ") != 2 or sums != 2:
            bad.append(f"two days of ticks summed the issue's body {sums} time(s) as {body!r}")
        for rows, cut in ((ROW_CAP, False), (ROW_CAP + 3, True)):
            result.write_text(json.dumps({"day": f"2027-01-0{rows % 9}", "run": "9", "verdict": "differed",
                                          "rows": [[f"#{n}", "", "—", "x", "differed"] for n in range(rows)]}))
            post(result, tape_path)
            body = comments[-1]["body"]
            if (f"[… {ROW_CAP} of {ROW_CAP + 3} distinct rows kept, cap {ROW_CAP}" in body) != cut or body.count("\n| #") != ROW_CAP:
                bad.append(f"{rows} rows rendered {body.count(chr(10) + '| #')} with the cut line {'missing' if cut else 'present'}")
    hostile = "x <!-- y --> z | w\n@jack"
    row = ["#7", "aaaaaaaaaa", f"POST issues/7/comments {hostile}", "—", "differed"]
    state = fold(None, {"verdict": "differed", "run": "9", "rows": [row]})
    body = render("Queue program shadow, 2026-12-02 (UTC)", state)
    back = re.search(r"<!-- queue-shadow (.*) -->", body)
    if body.count("<!--") != 1 or body.count("-->") != 1 or "@jack" in body or body.count("\n| #7 |") != 1 or not back or json.loads(back.group(1)) != state:
        bad.append(f"PR text in a cell escaped its cell: {body!r}"[:700])
    words = "queued, waiting on queue since 11-01 00:00Z ({} h, clock 1 h)"
    at = ("POST", "repos/o/r/statuses/" + "a" * 40)
    if len({act(at, json.dumps({"context": q.STATE, "description": words.format(hours)})) for hours in (765, 766)}) != 1:
        bad.append("a yi/state row named its age, so a difference repeating every tick never folds into one row")
    state = lambda text: json.dumps({"context": q.STATE, "description": text})
    if any("765 h" in side for side in field(state(words.format(765)), state("blocked " + words.format(765)), "")):
        bad.append("a yi/state row's differing field named its age")
    for fail in ("writes", "everything", "comments"):
        answer, comments, calls = issue_forge(fail)
        if fail == "comments":
            answer("POST", "repos/apex/yi/issues", {"title": TITLE}, None)
        with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp, forge_at(answer), mock.patch.object(forge_pr, "repo", lambda: "apex/yi"), \
                contextlib.redirect_stdout(io.StringIO()) as said:
            pathlib.Path(tmp, "r.json").write_text(json.dumps({"day": "2026-12-02", "run": "9", "verdict": "differed", "rows": [row]}))
            try:
                post(pathlib.Path(tmp, "r.json"), pathlib.Path(tmp, "t.jsonl"))
            except BaseException as err:
                bad.append(f"a forge refusing {fail} raised {err!r}")
            if "database is locked" not in said.getvalue() and "did not list" not in said.getvalue():
                bad.append(f"a forge refusing {fail} went unsaid: {said.getvalue()!r}")
            if ("PATCH", "repos/apex/yi/issues/40") in calls:
                bad.append("a day comment the forge refused still summed the issue's body, as every later tick would")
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
        head = json.loads(rows[first_state])["command"][6].rsplit("/", 1)[-1]
        description = json.loads(json.loads(rows[first_state])["input"])["description"]
        aged = re.sub(r"\((\d+) h, ", lambda hours: f"({int(hours.group(1)) + 1} h, ", description)
        blocked = description.replace("queued, waiting on queue", "blocked, waiting on author")
        reworded = lambda lines: [edited(line, q.STATE, blocked) if status(line, q.STATE) else line for line in lines]

        def reread(lines, early):
            """Each PR's comments read a second time with another answer: right after the first read, or after everything."""
            out = []
            for line in lines:
                out.append(line)
                if early and any(number(line, n) for n in (1, 2)) and line not in out[:-1]:
                    out.append(json.dumps({**json.loads(line), "stdout": "[]"}))
            return out + ([] if early else [json.dumps({**json.loads(next(l for l in lines if number(l, n))), "stdout": "[]"}) for n in (1, 2)])
        ancestry = next(line for line in rows if '"--is-ancestor"' in line and head in line)
        command = json.loads(rows[first_state])["command"]
        comment_row = json.dumps({**json.loads(rows[first_state]), "command": [*command[:6], command[6].split("/statuses/")[0] + "/issues/1/comments", *command[7:]],
                                  "input": json.dumps({"body": "hello"}), "stdout": "{}"})
        moved_main = json.dumps({**json.loads(ancestry), "exit": 1 - json.loads(ancestry)["exit"]})
        variants = (("as recorded", rows, "matched", None),
                    ("no candidate push", [line for line in rows if '"push"' not in line], "differed", "refs/heads/queue/candidate"),
                    ("a yi/state an hour older", [edited(line, q.STATE, aged) if i == first_state else line for i, line in enumerate(rows)],
                     "explained", "explained: clock"),
                    ("a yi/state blocked on its author", [edited(line, q.STATE, blocked) if i == first_state else line for i, line in enumerate(rows)],
                     "differed", "differed: first"),
                    ("each PR re-read before its writes", reworded(reread(rows, True)), "explained", "explained: re-read"),
                    ("each PR re-read before its writes, then a comment on #1", reworded(reread(rows, True)) + [comment_row], "differed",
                     "absent; the program last said: queue: candidate"),
                    ("each PR re-read after the tick wrote its status", reworded(reread(rows, False)), "differed", "differed: first"),
                    ("a head's ancestry re-read by git", reworded(rows[:rows.index(ancestry) + 1] + [moved_main] + rows[rows.index(ancestry) + 1:]),
                     "differed", "differed: first"),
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
            if verdict != want or named and not any(cell.startswith(named) for row in found for cell in row) \
                    or any(row[4].startswith("differed") for row in found) and want != "differed":
                bad.append(f"{name}: read {verdict} with {found}, not {want} naming {named}"[:900])
        # Two writes the program never made, #2's before #1's: rows keep that order, and only #2's is the first.
        on = lambda n: comment_row.replace("/issues/1/comments", f"/issues/{n}/comments")
        pathlib.Path(tmp, "two.jsonl").write_text("\n".join([*rows[:first_state], on(2), *rows[first_state:], on(1)]) + "\n")
        with qp.world(ENV, forge.api, [[]], holds=False), forge_at(refused), mock.patch.object(forge_pr, "repo", REPO):
            _, found = compare(pathlib.Path(tmp, "two.jsonl"))
        if [(row[0], row[4]) for row in found if row[4].startswith("differed")] != [("#2", "differed: first"), ("#1", "differed")]:
            bad.append(f"two differences, #2's written first, read {found}"[:900])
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
        want = "| refs/heads/queue/candidate |  | absent | push refs/heads/queue/candidate tree "
        if not comments or want not in comments[0]["body"] or "Ticks compared 1: matched 0, differed 1, unread 0, explained 0." not in comments[0]["body"]:
            bad.append(f"the day's comment after a planted difference read {comments}"[:900])
    return bad


def steps(workflow, names):
    """The `run:` script of each named step of `workflow`, as the runner hands it to bash."""
    lines, found = workflow.read_text().splitlines(), {}
    for name in names:
        at = lines.index(f"      - name: {name}")
        start = next(i for i in range(at, len(lines)) if lines[i] == "        run: |") + 1
        end = next((i for i in range(start, len(lines)) if lines[i].strip() and not lines[i].startswith(" " * 10)), len(lines))
        found[name] = "\n".join(line[10:] for line in lines[start:end]) + "\n"
    return found


# Incident: a selfcheck ran autofix.yml's "install fgj" step on a Mac, which downloaded a Linux fgj over /usr/local/bin/fgj
# (2026-12-03). A case runs a step only through `step_runner`, which refuses one that fetches, installs or names a fixed path.
FETCHES = re.compile(r"\b(?:curl|wget|apt(?:-get)?|brew|npm|pip3?\s+install|sha256sum|sudo|rustup\s+(?:install|toolchain))\b|\bgit\s+clone\b|\binstall\s+-")
ROOTED = re.compile(r"(?:^|[\s>=(:'])(/(?!dev/null\b)[\w.~-][^\s'\")]*)")
OFFLINE = "#!/bin/sh\necho \"refused: $(basename \"$0\") $* reached for the network inside a workflow selfcheck\" >&2\nexit 97\n"


class Unsafe(Exception):
    """A step a workflow selfcheck may not run: not on its case's list, or one that could change this machine."""


def step_runner(workflow, allowed, tmp, path=()):
    """A runner of the steps `allowed` of `workflow`, each by bash as the runner runs it, confined to `tmp`, the directory the
    case made: a step that fetches, installs or names a path outside it is refused before it runs, its HOME, RUNNER_TEMP,
    TMPDIR and caches point inside it, and `curl`, `wget` and `git clone` fail loudly first on its PATH. `path` is the
    case's own stand-ins, each inside `tmp`. Returns run(name, env=None, cwd=None) giving the step's CompletedProcess."""
    tmp = pathlib.Path(tmp)
    inside = lambda value: pathlib.Path(value).resolve().is_relative_to(tmp.resolve())
    scripts = steps(workflow, allowed)
    for name, text in scripts.items():
        body = "\n".join(line for line in text.splitlines() if not line.lstrip().startswith("#"))
        rooted = [hit for hit in ROOTED.findall(body) if not inside(hit)]
        if FETCHES.search(body) or rooted:
            raise Unsafe(f"step {name!r} of {workflow.name} fetches, installs or writes outside the case's directory: "
                         f"{(FETCHES.search(body) or [None])[0] or rooted[0]}")
    if bad := [str(part) for part in path if not inside(part)]:
        raise Unsafe(f"a stand-in directory outside the case's directory: {bad}")
    jail, git = tmp / ".jail", shutil.which("git")
    jail.mkdir(exist_ok=True)
    refuse = OFFLINE.split("\n", 1)[1]
    for name, body in (("curl", OFFLINE), ("wget", OFFLINE),
                       ("git", f'#!/bin/sh\ncase "$1" in clone) {refuse};; fetch|pull|push|ls-remote) case "$*" in *://*) {refuse};; esac;; esac\n'
                               f'exec {git} "$@"\n')):
        (jail / name).write_text(body)
        (jail / name).chmod(0o755)
    base = {"PATH": os.pathsep.join([str(jail), *map(str, path), os.environ.get("PATH", "")]), "HOME": str(tmp / ".home"), "RUNNER_TEMP": str(tmp),
            "TMPDIR": str(tmp), "XDG_CACHE_HOME": str(tmp / ".cache"), "XDG_CONFIG_HOME": str(tmp / ".config"), "CARGO_HOME": str(tmp / ".cargo")}

    def run(name, env=None, cwd=None, fill=None):
        """`fill` maps a `${{ … }}` expression in the step to the value the case gives it, as the runner would."""
        if name not in scripts:
            raise Unsafe(f"step {name!r} is not one this case may run: {sorted(scripts)}")
        given = {**base, **(env or {})}
        bad = [key for key, value in given.items() if key != "PATH" and value.startswith("/") and not inside(value)]
        if bad or cwd is not None and not inside(cwd):
            raise Unsafe(f"step {name!r} given a path outside the case's directory: {bad}")
        script = scripts[name]
        for expression, value in (fill or {}).items():
            script = script.replace(expression, value)
        return subprocess.run(("bash", "-e", "-c", script), cwd=cwd or tmp, env=given, capture_output=True, text=True, timeout=60)
    return run


def runner_cases():
    """The step runner refuses, before anything runs, a step that writes to a fixed path and one that downloads, and a
    download a step hides from the scan fails on the network stand-in: the canary standing in for /usr/local/bin/fgj, in
    the case's own directory but outside the runner's, is never changed."""
    bad = []
    with tempfile.TemporaryDirectory(prefix="yi-step-runner-") as outer:
        canary = pathlib.Path(outer, "usr/local/bin/fgj")
        canary.parent.mkdir(parents=True)
        canary.write_text("the machine's own fgj\n")
        workflow = pathlib.Path(outer, "steps.yml")
        workflow.write_text("jobs:\n  x:\n    steps:\n" + "".join(f"      - name: {name}\n        run: |\n          {line}\n" for name, line in (
            ("pin", f"echo replaced > {canary}"),
            ("fetch", 'curl -fsSL -o "$RUNNER_TEMP/fgj" https://example.invalid/fgj'),
            ("hidden fetch", 'c=cu; "${c}rl" -fsSL -o "$RUNNER_TEMP/fgj" https://example.invalid/fgj'),
            ("hidden clone", 'g=git; "$g" clone https://example.invalid/r.git "$RUNNER_TEMP/r"'))))
        run_dir = pathlib.Path(outer, "run")
        run_dir.mkdir()
        for name in ("pin", "fetch"):
            try:
                step_runner(workflow, (name,), run_dir)
                bad.append(f"the runner took the {name} step")
            except Unsafe:
                pass
        run = step_runner(workflow, ("hidden fetch", "hidden clone"), run_dir)
        for name in ("hidden fetch", "hidden clone"):
            done = run(name)
            if done.returncode != 97 or "refused" not in done.stderr:
                bad.append(f"the {name} step exited {done.returncode} past the network stand-in: {done.stderr[-200:]!r}")
        try:
            run("pin")
            bad.append("the runner ran a step its case did not list")
        except Unsafe:
            pass
        if canary.read_text() != "the machine's own fgj\n":
            bad.append("a step changed the canary standing in for /usr/local/bin/fgj")
    return bad


def persists(workflow):
    """Whether `workflow`'s checkout leaves its token in the job's git config, as the checkout action does unless told not to."""
    steps_ = pathlib.Path(workflow).read_text().split("\n      - ")
    return not any("actions-checkout" in step and "persist-credentials: false" in step for step in steps_)


def workflow_cases():
    """queue.yml's own tick and shadow steps, run by bash as the runner runs them, in a checkout the tick moves to its
    candidate: past the tick's budget both shadow steps skip, saying so, and the tape goes; inside it each runs its script
    once, from the job's own head and with the checkout's credential gone. The budget, the two limits and their kill grace
    fit the job's minutes with room left for setup."""
    bad, workflow = [], ROOT / ".forgejo/workflows/queue.yml"
    run = steps(workflow, ("tick", "shadow", "shadow report"))
    text = workflow.read_text()
    budget = int(re.search(r'"\$spent" -gt (\d+)', run["shadow"]).group(1))
    limits = [int(kill) + int(secs) for kill, secs in re.findall(r"timeout -k (\d+) (\d+) python3", run["shadow"] + run["shadow report"])]
    job = int(re.search(r"^    timeout-minutes: (\d+)$", text, re.M).group(1)) * 60
    if len(limits) != 2 or budget + sum(limits) > job - 180:
        bad.append(f"a tick budget of {budget} s and shadow limits {limits} leave under 180 s of the job's {job} s for setup")
    with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp:
        bin_dir, repo = pathlib.Path(tmp, "bin"), pathlib.Path(tmp, "job")
        bin_dir.mkdir()
        git = lambda *a: gitrun.out(("git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@t", *a), timeout=30).strip()
        gitrun.out(("git", "init", "-q", "-b", "main", str(repo)), timeout=30)
        heads = [(git("commit", "-q", "--allow-empty", "-m", name), git("rev-parse", "HEAD"))[1] for name in ("main", "a candidate")]
        # The stand-in tick moves the checkout to its candidate, as a build does; each script says where it ran.
        (bin_dir / "python3").write_text(f'#!/bin/sh\ncase "$1" in scripts/pr_queue.py) git checkout -q --detach {heads[1]};; esac\n'
                                         f'echo "$* $(git rev-parse HEAD) $(git config --get-regexp extraheader | grep -c .)" >> {tmp}/ran\n')
        (bin_dir / "python3").chmod(0o755)
        step = step_runner(workflow, ("tick", "shadow", "shadow report"), tmp, path=[bin_dir])
        for ago, ran in ((budget + 60, False), (0, True)):
            git("checkout", "-q", "--detach", heads[0])
            # Invariant: the job's git config holds what its checkout leaves there, and every step after it reads that.
            if persists(workflow):
                git("config", "http.https://forge.example/.extraheader", "AUTHORIZATION: basic SECRET")
            pathlib.Path(tmp, "ran").write_text("")
            bash = lambda name: step(name, {"QUEUE_SHADOW": "on"}, cwd=repo).stdout
            bash("tick")
            pathlib.Path(tmp, "queue-tick-start").write_text(f"{int(time.time()) - ago}\n")
            pathlib.Path(tmp, "queue-tape.jsonl").write_text("{}\n")
            said = bash("shadow") + bash("shadow report")
            calls = pathlib.Path(tmp, "ran").read_text().splitlines()[1:]
            want = [f"scripts/queue_shadow.py {verb} {tmp}/queue-{a}.json{'l' if a == 'tape' else ''} {tmp}/queue-{b}.json{'l' if b == 'tape' else ''} {heads[0]} 0"
                    for verb, a, b in (("compare", "tape", "shadow"), ("post", "shadow", "tape"))]
            if ran != (calls == want) or (not ran and ("skipped" not in said or calls or pathlib.Path(tmp, "queue-tape.jsonl").exists())):
                bad.append(f"a tick that ended {ago} s after it started ran {calls}, not {want}, and said {said!r}")
        # A temp directory nothing can be written under, root included: the shadow's bookkeeping fails and the tick still runs.
        pathlib.Path(tmp, "ran").write_text("")
        done = step("tick", {"QUEUE_SHADOW": "on", "RUNNER_TEMP": f"{tmp}/absent/temp"}, cwd=repo)
        if done.returncode or not pathlib.Path(tmp, "ran").read_text().startswith("scripts/pr_queue.py"):
            bad.append(f"an unwritable temp directory stopped the tick before it ran: {done.stderr[-300:]!r}")
    return bad


def clock_cases():
    """The clock explains a `yi/state` difference only in its age or `parked` flag: the same words on both sides, or one
    side alone with the words the head already carried. Other words, or one side against nothing, differ."""
    at, words = ("POST", "repos/o/r/statuses/" + "a" * 40), "queued, waiting on queue since 11-01 00:00Z ({} h, clock 1 h)"
    say = lambda text, context=q.STATE: json.dumps({"context": context, "description": text})
    cases = ((say(words.format(765)), say(words.format(766)), "", True),
             (say(words.format(765) + " parked"), None, words.format(700), True),
             (say(words.format(765)), say(words.format(765).replace("queued, waiting on queue", "blocked, waiting on author")), "", False),
             (say(words.format(765)), None, "", False),
             (None, say(words.format(765)), words.replace("queued", "draft").format(1), False),
             (say(words.format(765), q.WOULD), say(words.format(766), q.WOULD), "", False))
    return [f"{ours} against {theirs} over {old!r} read clock {not want}" for ours, theirs, old, want in cases if clock(at, ours, theirs, old) != want]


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
        # A landing's record is a commit each side builds for itself: one tree and message, two times, two shas.
        def built(when, message="a record", tree="HEAD^{tree}"):
            return subprocess.run(("git", "-C", str(q.ROOT), "-c", "user.name=t", "-c", "user.email=t@t", "commit-tree", "-m", message, tree),
                                  env={**os.environ, "GIT_AUTHOR_DATE": when, "GIT_COMMITTER_DATE": when}, capture_output=True, text=True, check=True).stdout.strip()
        one, two, other = built("2026-12-03T06:40:00Z"), built("2026-12-03T06:40:09Z"), built("2026-12-03T06:40:00Z", "another record")
        row = lambda sha, ref: qp.push_row(("git", "-C", str(q.ROOT), "push", "-q", "origin", f"{sha}:{ref}"))
        if one == two or row(one, "refs/heads/main") != row(two, "refs/heads/main"):
            bad.append(f"one record built twice, seconds apart, read as two pushes to main: {row(one, 'refs/heads/main')} and {row(two, 'refs/heads/main')}")
        if row(one, "refs/heads/main") == row(other, "refs/heads/main") or row(one, "refs/pull/7/head") == row(two, "refs/pull/7/head"):
            bad.append("a push to main with another message, or two shas pushed to a ref no side builds, read as one push")
        # Incident: a candidate built on each side's own record named two bases of one tree, and two build ticks read `differed`.
        empty = gitrun.out(("git", "-C", str(q.ROOT), "hash-object", "-t", "tree", "-w", "--stdin"), input="", timeout=30).strip()
        on = lambda base, when: row(built(when, f"Merge pull request 'x' (#7) from b into main\n\nQueue base {base}."), f"refs/heads/{q.CANDIDATE}")
        if on(one, "2026-12-03T06:40:01Z") != on(two, "2026-12-03T06:40:10Z"):
            bad.append(f"one candidate on two records of one tree read as two pushes: {on(one, '2026-12-03T06:40:01Z')}")
        if on(one, "2026-12-03T06:40:01Z") == on(built("2026-12-03T06:40:00Z", tree=empty), "2026-12-03T06:40:01Z"):
            bad.append("a candidate on a base of another tree read as the same push")
        # Each step of the recorder's own that fails is Unread, so the tick is counted unread, never compared as built.
        for how, heads, command in (("a head the checkout lacks", {"refs/pull/9/head": "0" * 40}, ("fetch", "-q", "origin", "refs/pull/9/head")),
                                    ("a push of no commit", {}, ("push", "-q", "origin", "nothing-here:refs/heads/main"))):
            with qp.recording(heads=heads):
                try:
                    q.git(*command)
                    bad.append(f"{how} went on as if it had happened")
                except qp.Unread:
                    pass
        with qp.recording() as writes:
            q.git("rev-parse", "HEAD")
            subprocess.run(("git", "-C", str(origin), "branch", "late", "main"), check=True)
            q.git("fetch", "-q", "origin")
            late = q.git("rev-parse", "--verify", "-q", "origin/late", check=False).returncode
            try:
                gitrun.run(("git", "-C", str(q.ROOT), f"--git-dir={qp.LIVE}/.git", "status"), timeout=30)
                bad.append("the recorder ran git with --git-dir= pointing at the live checkout")
            except RuntimeError:
                pass
        if late:
            bad.append("with no heads to serve, a fetch of origin did nothing")
    return bad


def driver_cases():
    """In shadow a landing's merges are rebuilt under main's merge driver, as the live tick rebuilds them: a baseline
    both main and the PR moved merges clean on both sides, so a green candidate is not dropped as not its merges."""
    with tempfile.TemporaryDirectory(prefix="yi-queue-shadow-") as tmp:
        repo, lock = pathlib.Path(tmp, "r"), "scripts/guardrails/baselines/b.json"
        sh = lambda *a: gitrun.out(("git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@t", *a), timeout=30).strip()
        write = lambda a, b: (repo / lock).write_text(json.dumps({"a": a, "b": b}) + "\n")
        gitrun.out(("git", "init", "-q", "-b", "main", str(repo)), timeout=30)
        (repo / lock).parent.mkdir(parents=True)
        (repo / ".gitattributes").write_text(f"{lock} merge=baseline\n")
        (repo / "scripts/merge_baseline.py").write_bytes(pathlib.Path(q.__file__).with_name("merge_baseline.py").read_bytes())
        write(1, 1), sh("add", "."), sh("commit", "-qm", "base"), sh("checkout", "-qb", "pr"), write(1, 2), sh("commit", "-qam", "pr")
        head = sh("rev-parse", "HEAD")
        sh("checkout", "-q", "main"), write(2, 1), sh("commit", "-qam", "main"), sh("checkout", "-q", "--detach", "main")
        sh("update-ref", "refs/remotes/origin/main", "main")
        with mock.patch.object(q, "ROOT", repo):
            q.use_driver(repo)
            left, tip = q.merge_member(repo, 7, head, "t", "pr"), sh("rev-parse", "HEAD")
            with qp.recording():
                shadow = q.same_tree("origin/main", tip, [(7, head, "t", "pr")])
        return [] if not left and shadow else [f"the live merge left {left}; the shadow's rebuild matched it: {shadow}"]


def selfcheck():
    os.environ.pop(tape.VAR, None)
    bad = []
    with forge.fenced():
        for case in (tape_cases, credential_cases, scrub_cases, cap_cases, replay_cases, rows_cases, comment_cases, clock_cases, push_cases, driver_cases,
                     runner_cases, workflow_cases, shadow_cases):
            with contextlib.redirect_stdout(io.StringIO()):
                try:
                    found = case()
                except Exception as err:
                    found = [f"raised {err!r}"]
            bad += [f"{case.__name__}: {line}" for line in found]
    bad += [f"a case reached for the forge with no stand-in: {call}" for call in forge.FENCED]
    for line in bad:
        print(f"FAIL queue shadow selfcheck: {line}")
    if bad:
        return 1
    print("ok   queue shadow selfcheck")
    return 0


if __name__ == "__main__":
    args = sys.argv[1:]
    if args == ["--selfcheck"]:
        with forge.sealed():
            sys.exit(selfcheck())
    if len(args) == 3 and args[0] in ("compare", "post") or len(args) == 4 and args[0] == "post":
        sys.exit((run_compare if args[0] == "compare" else post)(*args[1:]))
    sys.exit(2)
