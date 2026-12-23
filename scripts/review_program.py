#!/usr/bin/env python3
"""The review bot's tick as a program: one Snapshot read, `reconcile` deciding Acts from it alone, and Acts rendered to
the writes and model launches they make, so a shadow compares them with the live tick's on its tape.

    review_program.py compare <tape> <result> review <N>   one `just pr review N` on the tape, decided again and compared
    review_program.py compare <tape> <result> sweep        one `just pr sweep` the same way
    review_program.py --selfcheck

It runs nowhere live: it sits beside scripts/pr_review.py, whose facts and decisions it calls, and in shadow it never
runs a round, never launches a model and never writes to the forge (#2546). review.yml runs it under REVIEW_SHADOW=on."""
import argparse, contextlib, dataclasses, functools, io, json, os, pathlib, re, shutil, subprocess, sys, tempfile, time
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "scripts"), str(ROOT / "scripts/guardrails"), str(ROOT / "python/yi_sdk/src/yi_sdk/kit")]
import forge, forge_pr, gitrun, ledger, pr_review as r, queue_program as qp, queue_shadow as qs, shadow, tape
from check_pr_metadata import REQUIRED

READS = {
    "open": lambda: forge_pr.open_pulls(forge_pr.FORGE_SECS),
    "pull": lambda number: forge_pr.pull(number, forge_pr.FORGE_SECS),
    "notes": lambda number: r.comments(forge_pr.repo(), number, forge_pr.FORGE_SECS),
    "holds": qp.read_holds,
    "jobs": lambda sha, pr: forge_pr.jobs_of(pr, forge_pr.FORGE_SECS),
    "intake": lambda number, pr: r.intake_of(forge_pr.repo(), pr),
    "range": lambda number, sha, pr, rounds: r.round_range(pr, rounds),
    "alarm": lambda: forge_pr.alarm_of(forge_pr.repo(), r.SPENT_TITLE),
    "message": lambda sha: forge_pr.git("log", "-1", "--format=%B", sha, timeout=forge_pr.GIT_SECS),
}
KINDS = ("skip", "cap", "stands", "round", "promote", "unread", "note")
ROUND_META = re.compile(r"<!-- yi-round(?:-void)?-meta pr=(\d+) sha=([0-9a-f]{7,40})")


class Refused(BaseException):
    """A model launch or a round from the shadow: a BaseException, so no handler that reads a failure as an answer hides it."""


@dataclasses.dataclass(frozen=True)
class Act:
    kind: str
    pr: dict
    what: object = None

    def __post_init__(self):
        if self.kind not in KINDS:
            raise ValueError(f"no act {self.kind!r}")


def snapshot(now=None, answers=None, reads=READS):
    return qp.Snapshot(now=time.time() if now is None else now, queue="", report=False, rows="off", who=frozenset(r.authors()),
                       answers={} if answers is None else answers, reading=True, reads=reads)


def holder(snap, pr):
    number, base = pr["number"], pr["base"]["ref"]
    return lambda reviewed, head: snap.get("holds", number, base, reviewed, head, also=(snap.merged,))


def review_acts(snap, number, swept=None):
    """`pr_review.cmd_review` on PR `number`: skip, a cap notice, a twin still standing, or a round with the lenses it asks,
    after the sweep's note when the sweep chose head `swept` as its review job failed (`pr_review.moved`)."""
    pr, listed = snap.get("pull", number), snap.get("notes", number)
    head, holds = pr["head"]["sha"], holder(snap, pr)
    attempts = r.attempts_of(listed, snap.who, number)
    rounds = [a for a in attempts if a["kind"] == "round"]
    why = r.skip_reason(rounds, head, holds=holds, attempts=attempts)
    over = None if why else r.review_cap(listed)
    if not r.runs_past(why or over, attempts, head, holds, False, False):
        noted = over and not any((c.get("body") or "").startswith(r.CAPPED) for c in listed)
        return [Act("skip", pr, why or over)] + ([Act("cap", pr, over)] if noted else [])
    twin = rounds[-1] if rounds and r.twin_round(rounds[-1]) and rounds[-1]["verdict"] != "override" else None
    if twin:
        try:
            standing = r.twins(r.unsettled(snap.get("intake", number, also=(pr,)), rounds))
        except forge.Unanswered as err:
            return [Act("unread", pr, f"the twin check could not run ({err})")]
        if standing and standing == r.twins(twin["findings"]):
            return [Act("stands", pr, twin["n"])]
    if swept:
        if head != swept or snap.get("alarm") is not None or snap.get("jobs", head, also=(pr,)).get("review") != "failure":
            return [Act("skip", pr, f"the head, its review job or the alarm changed since the sweep chose {swept[:8]}")]
        return [Act("note", pr)] + review_acts(snap, number)
    # Invariant: `read_pr` edits the newest round in place only when it owes a lens and nobody answered it; that much is
    # the snapshot's, and whether its findings came back unchanged is the model's (`compare` reads them off the live round).
    retry = r.unfinished(rounds, attempts, head, holds)
    edit = retry if retry and not r.acted_on(listed, snap.who, retry, snap.get("message", head), number) else None
    plan = {"edit": edit and edit["id"], "was": edit and edit["findings"], "lenses": []}
    if r.has_twin(r.unsettled(snap.get("intake", number, also=(pr,)), rounds)):
        return [Act("round", pr, plan)]
    merge_base, base, diff = snap.get("range", number, head, also=(pr, rounds))
    chosen = r.chosen_lenses(r.load_probes(), diff, base == merge_base, lambda fit: r.lost_only(fit, attempts, head, holds))
    return [Act("round", pr, {**plan, "lenses": [probe["id"] for probe in chosen]})]


def exit_of(acts, call):
    """The call's exit code where the snapshot alone decides it, else None: a round's is its verdict, the model's."""
    if any(one.kind in ("round", "unread") for one in acts if call[0] == "review" or one.pr["number"] == 0):
        return None
    return r.STANDS if any(one.kind == "stands" for one in acts) and call[0] == "review" else 0


def sweep_acts(snap):
    """`pr_review.cmd_sweep`: promote a draft already clean, then read up to SWEEP_HEADS heads a round is due on."""
    pulls, acts, targets = snap.get("open"), [], []
    if not isinstance(pulls, list):
        return [Act("unread", {"number": 0, "head": {"sha": ""}}, f"the forge did not list the pull requests: {pulls}")]
    repo = forge_pr.repo()
    for pr in sorted((pr for pr in pulls if pr["head"]["repo"]["full_name"] == repo), key=lambda p: p["number"]):
        try:
            listed = snap.get("notes", pr["number"])
            attempts = r.attempts_of(listed, snap.who, pr["number"])
            rounds, head, failed = [a for a in attempts if a["kind"] == "round"], pr["head"]["sha"], False
            if pr["title"].startswith(r.DRAFT):
                promoted = r.promotes(rounds, head, holder(snap, pr)) and lanes_passed(snap.get("jobs", head, also=(pr,)))
                acts += [Act("promote", pr)] if promoted else []
                due = not promoted and r.skip_reason(rounds, head, attempts=attempts) is None
            else:
                due = bool(rounds) and r.lost_attempt(rounds[-1]) and r.owes_lens(attempts, head, holder(snap, pr))
                failed = not due and r.unread_head(listed, snap.who, pr["number"], head) \
                    and snap.get("jobs", head, also=(pr,)).get("review") == "failure" and snap.get("alarm") is None
            if (due or failed) and r.review_cap(listed) is None and snap.get("jobs", head, also=(pr,)).get("review") != "pending":
                targets.append((pr, head if failed else None))
        except (Exception, SystemExit, qp.Unread) as err:
            acts.append(Act("unread", pr, f"sweep: #{pr['number']} skipped this pass: {err}"))
    read = 0
    for pr, swept in targets:
        if read >= r.SWEEP_HEADS:
            break
        found = guarded(snap, pr, lambda: review_acts(snap, pr["number"], swept))
        read += not any(one.kind == "stands" for one in found)
        acts += found
    return acts


def lanes_passed(jobs):
    return all(jobs.get(lane) == "success" for lane in forge_pr.head_lanes(jobs))


def guarded(snap, pr, decide):
    try:
        return decide()
    except (Exception, SystemExit, qp.Unread) as err:
        return [Act("unread", pr, str(err))]


def reconcile(snap, call):
    """The acts of one call, `("review", N)` or `("sweep",)`, from the snapshot alone."""
    if call[0] == "sweep":
        return guarded(snap, {"number": 0, "head": {"sha": ""}}, lambda: sweep_acts(snap))
    return guarded(snap, {"number": int(call[1]), "head": {"sha": ""}}, lambda: review_acts(snap, int(call[1])))


def rendered(acts, repo, call=("review", 0)):
    """The acts as the rows the live tick's tape holds: forge writes as bytes, a round as one attempt (a new comment, or
    an edit of the one it finishes) and its lens launches, and the call's exit code where the snapshot decides it."""
    rows = []

    def sent(method, path, payload=None, timeout=None):
        rows.append((method, path, tape.scrub(json.dumps(payload)) if payload is not None else None))
        return {"id": 1, "number": 1, "message": ""}
    with mock.patch.object(forge_pr, "fgj_api", sent), mock.patch.object(forge_pr, "repo", lambda: repo):
        for act in acts:
            number, head = act.pr["number"], act.pr["head"]["sha"]
            if act.kind == "cap":
                forge_pr.comment(number, r.cap_note(act.what), forge_pr.FORGE_SECS)
            elif act.kind == "note":
                forge_pr.comment(number, r.sweep_note(number, head), forge_pr.FORGE_SECS)
            elif act.kind == "promote":
                forge_pr.undraft(number, act.pr["title"], forge_pr.FORGE_SECS)
            elif act.kind == "round":
                plan = act.what
                rows.append(("round", f"#{number}", f"edit of comment {plan['edit']} on {head[:10]}" if plan["edit"] else f"new round on {head[:10]}"))
                rows += [("launch", f"#{number} {lens} lens", f"{head[:10]} {r.ask_path()}") for lens in plan["lenses"]]
    code = exit_of(acts, call)
    return rows + ([("exit", "call", str(code))] if code is not None else [])


def live_writes(replay, posted=None):
    """The tick's writes, lens launches and exit on the tape, in `rendered`'s shape: a round is a new comment, an edit of
    the comment it finishes, or a void. What only a round's answers or the forge's refusals decide is left out (a
    refuter's launch, a lens's model and its relaunch on the fallback model, the undraft after a round, a round posted
    beside an edit the forge refused), as is a write retried with the same bytes. `posted` collects each new round's findings by PR, which `compare` reads."""
    rows, rounds, posted = [], set(), {} if posted is None else posted
    for row in replay.rows:
        command = row["command"]
        if row["seam"] == "exit":
            rows.append(("exit", "call", str(row["code"])))
            continue
        if row["seam"] == "ask":
            got = row["launch"]
            found = ("launch", f"#{got.get('pr')} {got.get('what', '')}", f"{got.get('head', '')[:10]} {got.get('path')}")
            if found[1].endswith(" lens") and found not in rows:
                rows.append(found)
            continue
        if row["seam"] != "fgj" or command[1:2] != ["api"] or "-X" not in command or command[command.index("-X") + 1] == "GET":
            continue
        method, path = command[command.index("-X") + 1], command[command.index("-X") + 2]
        body = json.loads(row["input"] or "{}")
        if meta := ROUND_META.search(str(body.get("body") or "")):
            who, sha = f"#{meta.group(1)}", meta.group(2)[:10]
            edited = re.search(r"/issues/comments/(\d+)$", path) if method == "PATCH" else None
            if method == "POST" and any(one[:2] == ("round", who) and one[2].startswith("edit") for one in rows):
                continue
            rounds.add(meta.group(1))
            if "yi-round-void-meta" in body["body"]:
                found = ("round", who, f"void on {sha}")
            elif edited:
                found = ("round", who, f"edit of comment {edited.group(1)} on {sha}")
            else:
                posted[who] = ledger.findings_of(body["body"])
                found = ("round", who, f"new round on {sha}")
        elif (pull := re.search(r"/pulls/(\d+)$", path)) and pull.group(1) in rounds and "title" in body:
            continue
        else:
            found = (method, path, row["input"])
        if found not in rows[-1:]:
            rows.append(found)
    return rows


@contextlib.contextmanager
def no_launch():
    """No model launch, no round and no process from here: each seam a launch passes raises Refused."""
    def refuse(*args, **options):
        raise Refused("the review shadow reached a model launch")
    with mock.patch.object(r, "ask", refuse), mock.patch.object(r, "sdk_call", refuse), mock.patch.object(r, "yi_bin", refuse), \
            mock.patch.object(r, "read_pr", refuse), mock.patch.object(r, "read_round", refuse), mock.patch.object(subprocess, "Popen", refuse):
        yield


def act(at, payload, brief=False):
    if payload is None:
        return "—"
    if at[0] in ("round", "launch", "exit"):
        return shadow.clip(f"{at[0]} {at[1]} {payload}")
    body = json.loads(payload) if payload else {}
    return shadow.clip(f"{at[0]} {at[1].split('/', 3)[-1]} {body.get('body') or (json.dumps(body) if body else '')}")


def noted(snap, who):
    """The comment ids the snapshot read on PR `who`."""
    held, listed = snap.answers.get(("notes", int(who[1:])), ("raised", None))
    return {c.get("id") for c in listed} if held == "ok" else set()


def compare(path, call):
    """One call on the tape against the program over the same answers: (verdict, rows), each row (PR, head, live act,
    program act, verdict). A fact the tape lacks makes its PR `unread`; nothing is fetched and nothing is launched."""
    replay = tape.Replay(path)
    with mock.patch.object(forge, "fgj", replay.fgj), mock.patch.object(gitrun, "run", replay.run), no_launch(), \
            contextlib.redirect_stdout(io.StringIO()) as said:
        snap = snapshot(now=replay.start)
        acts, repo = reconcile(snap, call), ""
        with contextlib.suppress(Exception, SystemExit, qp.Unread):
            repo = forge_pr.repo()
        program = rendered(acts, repo, call)
    print("".join(f"review shadow: {line}\n" for line in said.getvalue().splitlines()), end="")
    heads = {f"#{one.pr['number']}": one.pr["head"]["sha"][:10] for one in acts}
    lacking = {f"#{one.pr['number']}": one.what for one in acts if one.kind == "unread"}
    told = [f"{one.kind} #{one.pr['number']}: {one.what}" for one in acts if one.kind in ("skip", "stands", "unread")]
    rows, posted = [], {}
    live = [row for row in live_writes(replay, posted) if row[0] != "exit" or any(mine[0] == "exit" for mine in program)]
    plans = {f"#{one.pr['number']}": one.what for one in acts if one.kind == "round"}
    for at, ours, theirs in shadow.differences(live, program):
        who = at[1].split()[0] if at[0] in ("round", "launch") else qs.subject(at[1], {}) or at[1].split("/", 3)[-1]
        verdict = "unread" if who in lacking or "#0" in lacking else "differed"
        if at[0] == "round" and ours and theirs:
            # A void is a model that never answered; a new round where the program would edit is the model's findings changing.
            if ours.startswith("void"):
                verdict = "explained: void"
            elif ours.startswith("new") and theirs.startswith("edit") and not r.same_findings(posted.get(who, []), {"findings": plans[who]["was"]}):
                verdict = "explained: answers"
            # A round another writer posted after this call read the comments is one the live upsert found and edited.
            elif ours.startswith("edit") and theirs.startswith("new") and int(ours.split()[3]) not in noted(snap, who):
                verdict = "explained: raced"
        shown, verdict = shadow.cells(at, ours, theirs, verdict, rows, act, (told or [""])[-1])
        if verdict == "unread" and theirs is None:
            shown[1] = shadow.clip(f"unread: {lacking.get(who) or lacking.get('#0')}")
        rows.append([who, heads.get(who, ""), *shown, verdict])
    for who, what in lacking.items():
        if who not in {row[0] for row in rows}:
            rows.append([who, heads.get(who, ""), "—", shadow.clip(f"unread: {what}"), "unread"])
    return shadow.verdict_of(rows), list(dict.fromkeys(tuple(row) for row in rows))


# A `yi` that answers every lens clean and every refuter refuted, and launches nothing: the selfcheck's only model.
STAND_IN_YI = """import json, os, pathlib, sys
sys.stdin.read()
if os.environ.get("QUEUE_TAPE"):
    pathlib.Path(sys.argv[0]).with_name("saw-the-tape").write_text(os.environ["QUEUE_TAPE"])
schema = sys.argv[sys.argv.index("--schema") + 1]
print(json.dumps({"findings": []} if '"findings"' in schema else {"refuted": True, "reason": "stand-in"}))
"""


@contextlib.contextmanager
def bench(specs, stub=True):
    """A real origin and checkout behind a stand-in forge: `specs` maps a PR number to `draft` and `notes`, a function of
    its head's sha giving the comments it carries. Yields (answer, heads, tmp), the forge's writes landing on its comments."""
    import pr_autofix  # noqa: F401 forge_pr's parser imports it, and its import reads the checkout the bench stands in for
    with tempfile.TemporaryDirectory(prefix="yi-review-program-") as tmp:
        tmp = pathlib.Path(tmp)
        origin, root = tmp / "origin.git", tmp / "w"
        sh = lambda *a: subprocess.run(("git", "-C", str(root), "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", *a),
                                       capture_output=True, text=True, check=True).stdout.strip()
        subprocess.run(("git", "init", "-q", "--bare", "-b", "main", str(origin)), check=True)
        subprocess.run(("git", "clone", "-q", str(origin), str(root)), capture_output=True, check=True)
        (root / "README.md").write_text("seed\n")
        sh("add", "."), sh("commit", "-qm", "seed"), sh("push", "-q", "origin", "HEAD:refs/heads/main")
        base, repo, heads, pulls, notes = sh("rev-parse", "HEAD"), forge_pr.repo_of(str(origin)), {}, {}, {}
        for n, spec in specs.items():
            sh("checkout", "-q", "--detach", base)
            (root / f"scripts/p{n}.py").parent.mkdir(exist_ok=True)
            (root / f"scripts/p{n}.py").write_text(f"VALUE = {n}\n")
            sh("add", "."), sh("commit", "-qm", f"pr {n}"), sh("push", "-q", "origin", f"HEAD:refs/pull/{n}/head")
            heads[n] = sh("rev-parse", "HEAD")
            # A body that passes intake, so a round on it can read clean and the draft leave draft after it.
            body = "".join(f"## {title}\n\nNone: a selfcheck's bench.\n\n" for title in REQUIRED)
            # Incident: this quoted line in a body, once taped, broke the listing's JSON and left every round unread.
            body += 'and then gave the keys: "Tab, enter, and right arrow are accepted"\n'
            body = spec.get("body", "") + body
            pulls[n] = {"number": n, "title": f"{r.DRAFT if spec.get('draft') else ''}PR {n}", "body": body, "state": "open", "base": {"ref": "main"},
                        "head": {"sha": heads[n], "ref": f"t{n}", "repo": {"full_name": repo}}}
            notes[n] = spec.get("notes", lambda sha: [])(heads[n])
        green = [{"context": f"pr / {job} (pull_request)", "status": "success"} for job in (*forge_pr.GATE_LANES, "review", "title")]
        failed = {heads[n] for n, spec in specs.items() if spec.get("review") == "failure"}

        def answer(method, path, payload=None, timeout=None):
            rest, first = path.split("/", 3)[3], (lambda rows: rows if "page=1" in path or "page=" not in path else [])
            if method == "POST" and (hit := re.fullmatch(r"issues/(\d+)/comments", rest)):
                notes[int(hit.group(1))].append({"id": 900 + sum(map(len, notes.values())), "user": {"login": r.BOT}, "body": payload["body"],
                                                 "created_at": "2026-12-03T00:00:00Z"})
                return notes[int(hit.group(1))][-1]
            if method == "PATCH":
                return {"id": 1, "number": int(re.search(r"(\d+)$", rest).group(1))}
            if rest.startswith("pulls?state=open"):
                return first(list(pulls.values()))
            if rest.startswith(("pulls?state=closed", "issues/comments?since", "issues?state=open")):
                return first([])
            if hit := re.fullmatch(r"pulls/(\d+)\.diff", rest):
                return sh("diff", base, heads[int(hit.group(1))])
            if hit := re.fullmatch(r"pulls/(\d+)", rest):
                return pulls[int(hit.group(1))]
            if hit := re.fullmatch(r"issues/comments/(\d+)", rest):
                return next((c for every in notes.values() for c in every if c["id"] == int(hit.group(1))), None)
            if hit := re.match(r"issues/(\d+)/comments", rest):
                return first(notes[int(hit.group(1))])
            if rest == "issues/4":
                return {"number": 4, "state": "open"}
            if rest.startswith("commits/"):
                got = [dict(row, status="failure") if "review" in row["context"] and rest.split("/")[1] in failed else row for row in green]
                return {"statuses": got} if rest.endswith("/status") else got
            return None
        env = {tape.VAR: str(tmp / "tape.jsonl"), "GITHUB_ACTIONS": "true", "YI_BIN": str(tmp / "yi"), "YI_REVIEW_MODEL": "faux/faux-1",
               "YI_ROUND_AUTHORS": f"{r.BOT},jack", "HOME": str(tmp / "home"), "REVIEW_CAP": "on"}
        (tmp / "yi").write_text(f"#!{sys.executable}\n{STAND_IN_YI}")
        (tmp / "yi").chmod(0o755)
        with mock.patch.dict(os.environ, env), mock.patch.object(r, "ROOT", root), mock.patch.object(forge_pr, "ROOT", root), \
                mock.patch.object(r, "POST_PAUSE", 0), qs.forge_at(answer) if stub else contextlib.nullcontext():
            yield answer, heads, tmp


def live_call(call, tmp, name):
    """One live `just pr review N` or `just pr sweep` on the bench, its tape kept as `name`."""
    os.environ[tape.VAR] = str(tmp / name)
    code = 1
    with contextlib.redirect_stdout(io.StringIO()), contextlib.suppress(Exception, SystemExit):
        code = forge_pr.main(["pr", *map(str, call)])
    # As forge_pr's own `__main__` does around the same call.
    tape.ended(code)
    return tmp / name


def shadow_of(path, call):
    """`compare` as the shadow step runs it: no forge, no process, no model."""
    with qs.forge_at(qs.refused), no_launch():
        return compare(path, call)


def round_note(n, number, lost=()):
    """Round `n` on PR `number`, read clean by the bot at the head the bench passes in, `lost` its unanswered lenses."""
    return lambda sha: [{"id": 100 * number + n, "user": {"login": r.BOT}, "created_at": "2026-12-01T00:00:00Z",
                         "body": r.render(n, number, sha, sha, [], 0, None, r.MODE, 0, [f"{lens} lens" for lens in lost])}]


def overridden_twin(number, claim):
    """Round 1 on PR `number` stopped at the twin `claim` names, and the owner's `/override` after it."""
    twin = {"lens": "duplicate", "severity": "high", "claim": claim, "path": "", "line": 0, "quote": "", "fix": ""}
    said = lambda n, login, body: {"id": 100 * number + n, "user": {"login": login}, "created_at": f"2026-12-01T00:00:0{n}Z", "body": body}
    return lambda sha: [said(1, r.BOT, r.render(1, number, sha, sha, [twin], 0, None, r.MODE)), said(2, "jack", "/override both land")]


def bench_cases():
    """Each live decision on a real checkout and a stand-in forge, taped, and the program over that tape: they match.
    A lens launch or a round dropped from the tape is a difference named by its row."""
    bad = []
    spend = json.loads((r.RECORDED / "spend_1694.json").read_text())["1694"]
    specs = {1: {}, 2: {"notes": round_note(1, 2)}, 3: {"notes": round_note(1, 3, lost=("correctness",))},
             4: {"notes": lambda sha: [dict(c, body=c["body"].replace("pr=1694 ", "pr=4 ")) for c in spend]},
             5: {"draft": True, "notes": round_note(1, 5)}, 6: {"draft": True}, 7: {"review": "failure"},
             8: {"body": "Closes #4\n", "notes": overridden_twin(8, "#9 (open) also closes #4: PR 9")}, 9: {"body": "Closes #4\n"}}
    with bench(specs) as (answer, heads, tmp):
        tapes = {call: live_call(call, tmp, f"{'-'.join(map(str, call))}.jsonl") for call in (("review", 1), ("review", 2), ("review", 3), ("review", 4), ("review", 8))}
        tapes["sweep",] = live_call(("sweep",), tmp, "sweep.jsonl")
        bad += bench_compared(tapes)
    return bad


def bench_compared(tapes):
    bad = []
    for call, path in tapes.items():
        verdict, rows = shadow_of(path, call)
        if verdict != "matched":
            bad.append(f"{call}: the program over the live tick's tape read {verdict}: {rows}"[:900])
    lines = tapes["review", 1].read_text().splitlines()
    launches = [json.loads(line) for line in lines if json.loads(line)["seam"] == "ask"]
    if not [one for one in launches if one["launch"]["what"].endswith(" lens")]:
        bad.append("the live round on #1 put no lens launch on its tape, so the launch seam was never read")
    if any(set(one["launch"]) - {"pr", "head", "what", "model", "thinking", "path", "write"} for one in launches) or "VALUE" in "".join(map(json.dumps, launches)):
        bad.append(f"a launch row carried more than what was launched: {launches[:2]}"[:600])
    sweep = [row for row in live_writes(tape.Replay(tapes["sweep",]))]
    undrafted = [row for row in tape.Replay(tapes["sweep",]).rows if row["seam"] == "fgj" and '"title": "PR 6"' in (row.get("input") or "")]
    if not any(row[0] == "PATCH" and row[1].endswith("/pulls/5") for row in sweep) or not any(row[:2] == ("round", "#6") for row in sweep) \
            or not undrafted:
        bad.append(f"the live sweep did not promote #5, read #6 and take #6 out of draft after its round, so the sweep case proves nothing: {sweep}"[:600])
    if not any(row[0] == "POST" and "yi-sweep-read-meta pr=7 " in (row[2] or "") for row in sweep) or not any(row[:2] == ("round", "#7") for row in sweep):
        bad.append(f"the live sweep did not note and read #7, whose review job failed, so the failed-head case proves nothing: {sweep}"[:600])
    retry = [row for row in live_writes(tape.Replay(tapes["review", 3])) if row[0] == "launch"]
    if [row[1] for row in retry] != ["#3 correctness lens"]:
        bad.append(f"the live retry of a lost lens launched {retry}, not the one lens")
    if not any(row[0] == "launch" for row in live_writes(tape.Replay(tapes["review", 8]))):
        bad.append("the live round on #8, whose twin was overridden, launched no lens, so the override case proves nothing")
    if (tapes["review", 1].parent / "saw-the-tape").exists():
        bad.append("a model's environment held the tape's path, so its own commands could write rows onto it")
    if not any(row[0] == "POST" and r.CAPPED in row[2] for row in live_writes(tape.Replay(tapes["review", 4]))):
        bad.append("the live tick over #1694's recorded spend posted no cap notice, so the cap case proves nothing")
    for name, keep in (("a lens launch", lambda row: row["seam"] != "ask"), ("the round", lambda row: "yi-round 1" not in (row.get("input") or ""))):
        planted = tmp_copy(lines, keep)
        verdict, rows = shadow_of(planted, ("review", 1))
        if verdict != "differed" or not any(row[4] == "differed: first" and row[2] == "absent" for row in rows):
            bad.append(f"{name} dropped from the tape read {verdict}: {rows}"[:600])
        planted.unlink()
    # A lens relaunched on the fallback model after the first refused is the provider's answer, not a second decision.
    relaunched = []
    for line in lines:
        row = json.loads(line)
        if row["seam"] == "ask" and row["launch"]["what"].endswith(" lens"):
            first = {**row, "launch": {**row["launch"], "model": "antigravity/primary", "thinking": "xhigh"}}
            relaunched += [json.dumps(first), json.dumps({**row, "launch": {**row["launch"], "model": "openrouter/fallback", "thinking": ""}})]
        else:
            relaunched.append(line)
    planted = tmp_copy(relaunched, lambda row: True)
    verdict, rows = shadow_of(planted, ("review", 1))
    if relaunched == lines or verdict != "matched":
        bad.append(f"lenses launched on another model and relaunched on the fallback read {verdict}: {rows}"[:600])
    planted.unlink()
    # A read the tape lacks names itself in the program's cell, so the day's table says which.
    planted = tmp_copy(lines, lambda row: not (row["seam"] == "fgj" and row["command"][-1].endswith("/pulls/1")))
    verdict, rows = shadow_of(planted, ("review", 1))
    if verdict != "unread" or not any(row[3].startswith("unread: the tape holds no answer") for row in rows):
        bad.append(f"a round over a tape without its pull request read {verdict}: {rows}"[:600])
    planted.unlink()
    # The live retry edited round 1 in place; posted as a new round with the same findings, it reads differed, not matched.
    edit = tapes["review", 3].read_text().splitlines()
    as_new = [re.sub(r'"PATCH", "([^"]*)/issues/comments/\d+"', r'"POST", "\1/issues/3/comments"', line) for line in edit]
    # Round 1 posted as an edit of a comment the call never read: the owner's own round, posted while it ran.
    raced = [re.sub(r'"POST", "([^"]*)/issues/1/comments"', r'"PATCH", "\1/issues/comments/99999"', line) for line in lines]
    path = tmp_copy(raced, lambda row: True)
    verdict, rows = shadow_of(path, ("review", 1))
    if raced == lines or verdict != "explained" or not any(row[4] == "explained: raced" for row in rows):
        bad.append(f"a round that edited a comment posted mid-call read {verdict}: {rows}"[:600])
    path.unlink()
    # A skipped call's exit read as 1, the check red where the program has it green.
    red = [line.replace('"code": 0', '"code": 1') if '"seam": "exit"' in line else line for line in tapes["review", 2].read_text().splitlines()]
    for name, planted, call, want in (("a new round where the program edits", as_new, ("review", 3), "round #3 new round"),
                                      ("a red exit where the program has it green", red, ("review", 2), "exit call 1")):
        path = tmp_copy(planted, lambda row: True)
        verdict, rows = shadow_of(path, call)
        if planted == tapes[call].read_text().splitlines() or verdict != "differed" or not any(row[2].startswith(want) for row in rows):
            bad.append(f"{name} read {verdict}: {rows}"[:600])
        path.unlink()
    return bad


def tmp_copy(lines, keep):
    path = pathlib.Path(tempfile.mkstemp(prefix="yi-review-tape-", suffix=".jsonl")[1])
    path.write_text("".join(line + "\n" for line in lines if keep(json.loads(line))))
    return path


def recorded_cases():
    """`pr_review`'s own recorded rounds through its own harness (`run_review`) and through the program: the round it ran
    or not, and the lenses it asked, agree."""
    bad, cases = [], []
    recorded = {**json.loads((r.RECORDED / "lost_lens.json").read_text()), **json.loads((r.RECORDED / "spend_1694.json").read_text())}
    for number, notes in recorded.items():
        notes = [dict(c, body=(c.get("body") or "").replace(f"pr={number} ", "pr=7 ")) for c in notes]
        rounds = r.rounds_of(notes, {r.BOT, "jack"}, 7)
        # Each on the newest round's head, where the rules decide, and on a head no round read.
        cases += [(f"#{number} on its last round's head", notes, rounds[-1]["sha"]), (f"#{number} on a new head", notes, "b" * 40)]
    diff = "+++ b/a.py\n@@ -0,0 +1 @@\n+x = 1\n"
    for name, notes, head in cases:
        with mock.patch.dict(os.environ, {"REVIEW_CAP": "on"}), contextlib.redirect_stdout(io.StringIO()):
            _, writes, lenses, _ = r.run_review(notes, head)
        pr = {"number": 7, "title": "t", "body": "", "head": {"sha": head}, "base": {"ref": "main"}}
        reads = {**READS, "holds": lambda number, base, sha, head, merged: r.on_head(sha, head), "intake": lambda number, pr: [],
                 "range": lambda number, sha, pr, rounds: ("m" * 40, "m" * 40, diff)}
        with mock.patch.dict(os.environ, {"YI_ROUND_AUTHORS": f"{r.BOT},jack", "REVIEW_CAP": "on"}), contextlib.redirect_stdout(io.StringIO()):
            acts = reconcile(snapshot(answers={("pull", 7): ("ok", pr), ("notes", 7): ("ok", notes)}, reads=reads), ("review", 7))
        ran, capped = any("yi-round" in body for _, _, body in writes), any(r.CAPPED in body for _, _, body in writes)
        program = [act.what["lenses"] for act in acts if act.kind == "round"]
        if ran != bool(program) or program and sorted(program[0]) != sorted(lenses) or capped != any(act.kind == "cap" for act in acts):
            bad.append(f"{name}: the live harness ran a round {ran} asking {lenses}, capped {capped}; the program {[(a.kind, a.what) for a in acts]}")
    return bad


def guard_cases():
    """The shadow cannot launch: inside `no_launch` every seam a model call or a round passes raises, a process included.
    Its stand-ins say so if reached: the forge refuses every call and the `yi` drops a marker."""
    bad = []
    with tempfile.TemporaryDirectory(prefix="yi-review-guard-") as tmp:
        marker, yi = pathlib.Path(tmp, "launched"), pathlib.Path(tmp, "yi")
        yi.write_text(f"#!/bin/sh\ntouch {marker}\nexit 1\n")
        yi.chmod(0o755)
        with mock.patch.dict(os.environ, {"YI_BIN": str(yi)}), qs.forge_at(qs.refused), no_launch():
            for name, call in (("ask", lambda: r.ask("p", r.LENS_SCHEMA, tmp)), ("read_pr", lambda: r.read_pr("o/r", 1, set())),
                               ("a process", lambda: subprocess.run(("true",))), ("yi_bin", r.yi_bin)):
                try:
                    call()
                    bad.append(f"{name} ran inside the shadow")
                except Refused:
                    pass
                except BaseException as err:
                    bad.append(f"{name} reached past the guard: {err!r}"[:300])
        if marker.exists():
            bad.append("a model launch ran inside the shadow")
    return bad


def ask_cases():
    """One model call says a word it does not know in BOT_ASK once, however many seams read the path."""
    with tempfile.TemporaryDirectory(prefix="yi-review-ask-") as tmp:
        yi = pathlib.Path(tmp, "yi")
        yi.write_text(f"#!{sys.executable}\n{STAND_IN_YI}")
        yi.chmod(0o755)
        with mock.patch.dict(os.environ, {"YI_BIN": str(yi), "BOT_ASK": "bogus", "HOME": tmp}), contextlib.redirect_stdout(io.StringIO()) as said:
            r.ask("p", r.LENS_SCHEMA, tmp)
    told = said.getvalue().count("BOT_ASK reads")
    return [] if told == 1 else [f"an unknown BOT_ASK was said {told} times for one call"]


def step_env(workflow, name):
    """The names a step's own `env:` block sets, each standing in as `x`: what the runner gives that step beyond the job's."""
    lines = workflow.read_text().splitlines()
    at = lines.index(f"      - name: {name}")
    end = next(i for i in range(at, len(lines)) if lines[i] == "        run: |")
    return {m.group(1): "x" for line in lines[at:end] if (m := re.fullmatch(r" {10}([A-Z_]+): .*", line))}


def workflow_cases():
    """review.yml's own steps, run by bash as the runner runs them, with a stand-in `just` that moves the checkout and a
    stand-in python that says where it ran: under REVIEW_SHADOW=on each call gets its own tape, and the shadow runs main's
    scripts at the job's head, with no credential in git's config or its environment; off, nothing is taped and it says so."""
    bad, workflow = [], ROOT / ".forgejo/workflows/review.yml"
    names = ("review the head as yi-bot", "review shadow", "review shadow report")
    with tempfile.TemporaryDirectory(prefix="yi-review-workflow-") as tmp:
        tmp, bin_dir = pathlib.Path(tmp), pathlib.Path(tmp, "bin")
        repo = tmp / "job"
        bin_dir.mkdir()
        git = lambda *a: gitrun.out(("git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@t", *a), timeout=30).strip()
        gitrun.out(("git", "init", "-q", "-b", "main", str(repo)), timeout=30)
        heads = [(git("commit", "-q", "--allow-empty", "-m", name), git("rev-parse", "HEAD"))[1] for name in ("main", "moved")]
        said = 'echo "$0 $* tape=${QUEUE_TAPE:-} $(git rev-parse HEAD) $(git config --get-regexp extraheader | grep -c .) $(env | grep -cE \'^[A-Z_]*(TOKEN|SECRET|KEY)=\')"'
        for name, body in (("fgj", "echo '{\"login\": \"yi-bot\"}'"), ("just", f"{said} >> {tmp}/ran\ngit checkout -q --detach {heads[1]}"),
                           ("python3", f'case "$1" in scripts/*) {said} >> {tmp}/ran;; *) exec {sys.executable} "$@";; esac')):
            (bin_dir / name).write_text(f"#!/bin/sh\n{body}\n")
            (bin_dir / name).chmod(0o755)
        step = qs.step_runner(workflow, names, tmp, path=[bin_dir])
        base = {"RUNNER_TEMP": str(tmp), "HOME": str(tmp)}
        for event, shadow_on in (("pull_request_target", True), ("schedule", True), ("pull_request_target", False)):
            git("checkout", "-q", "--detach", heads[0])
            if qs.persists(workflow):
                git("config", "http.https://forge.example/.extraheader", "AUTHORIZATION: basic SECRET")
            pathlib.Path(tmp, "ran").write_text("")
            for leftover in tmp.glob("review-*"):
                leftover.unlink()
            fill = {"${{ github.event_name }}": event, "${{ github.event.pull_request.number }}": "7"}
            out = step("review the head as yi-bot", {**base, **step_env(workflow, "review the head as yi-bot"), "REVIEW_SHADOW": "on" if shadow_on else ""}, repo, fill).stdout
            out += step("review shadow", {**base, **step_env(workflow, "review shadow")}, repo).stdout
            out += step("review shadow report", {**base, **step_env(workflow, "review shadow report")}, repo).stdout
            ran = [line.split(" ", 1)[1] for line in pathlib.Path(tmp, "ran").read_text().splitlines()]
            calls = [("sweep", "sweep")] if event == "schedule" else [("1", "review 7"), ("2", "review 7")]
            tapes = [f"{tmp}/review-tape-{name}.jsonl" for name, _ in calls]
            want = [f"pr {call.split()[0]}{' ' + call.split()[1] if ' ' in call else ''} tape={t if shadow_on else ''}" for (_, call), t in zip(calls, tapes)]
            if shadow_on:
                want += [f"scripts/review_program.py compare {t} {tmp}/review-shadow-{name}.json {call} tape= {heads[0]} 0 0" for (name, call), t in zip(calls, tapes)]
                want += [f"scripts/queue_shadow.py post {tmp}/review-shadow-{name}.json {t} review tape= {heads[0]} 0 1" for (name, _), t in zip(calls, tapes)]
            got = [" ".join(line.split()[:-3]) if line.startswith("pr ") else line for line in ran]
            if got != want or (not shadow_on and "review shadow: off" not in out):
                bad.append(f"{event}, REVIEW_SHADOW {'on' if shadow_on else 'off'}: ran {got}, not {want}; said {out!r}"[:1500])
        # A temp directory nothing can be written under, root included: the round still runs and the shadow says it had no tape.
        pathlib.Path(tmp, "ran").write_text("")
        pathlib.Path(tmp, "file").write_text("")
        broken = {**base, "RUNNER_TEMP": f"{tmp}/file/temp"}
        fill = {"${{ github.event_name }}": "pull_request_target", "${{ github.event.pull_request.number }}": "7"}
        done = step("review the head as yi-bot", {**broken, **step_env(workflow, "review the head as yi-bot"), "REVIEW_SHADOW": "on"}, repo, fill)
        shadowed = step("review shadow", {**broken, **step_env(workflow, "review shadow")}, repo).stdout
        reviews = [line for line in pathlib.Path(tmp, "ran").read_text().splitlines() if " pr review 7 " in line]
        if done.returncode or len(reviews) != 2 or "no call was taped" not in shadowed:
            bad.append(f"an unwritable temp directory: the review step exited {done.returncode} after {len(reviews)} review call(s), "
                       f"and the shadow said {shadowed!r}: {done.stderr[-300:]!r}")
    return bad


def step_keys(workflow, name):
    lines = workflow.read_text().splitlines()
    at = lines.index(f"      - name: {name}")
    end = next(i for i in range(at, len(lines)) if lines[i] == "        run: |")
    return {m.group(1): m.group(2) for line in lines[at:end] if (m := re.fullmatch(r" {8}([a-z-]+): (.*)", line))}


def clock_cases():
    """The shadow steps fit inside the POST_SECS a round leaves before the job's limit, with two minutes to spare, each
    step's own limit holds both calls' timeouts, and a cancelled job runs neither."""
    bad, workflow = [], ROOT / ".forgejo/workflows/review.yml"
    run = qs.steps(workflow, ("review shadow", "review shadow report"))
    minutes = {name: int(step_keys(workflow, name)["timeout-minutes"]) for name in run}
    if sum(minutes.values()) * 60 > r.POST_SECS - 120:
        bad.append(f"the shadow steps take up to {minutes} minutes, past the {r.POST_SECS} s a round leaves before the job's limit, less 120 s")
    for name, text in run.items():
        inner = sum(int(kill) + int(secs) for kill, secs in re.findall(r"timeout -k (\d+) (\d+) python3", text)) * 2
        guard = step_keys(workflow, name)["if"]
        if not inner or inner > minutes[name] * 60 or "!cancelled()" not in guard or "always()" in guard:
            bad.append(f"{name}: two calls take up to {inner} s in a {minutes[name]}-minute step, run when {guard!r}")
    return bad


def fence_cases(shim):
    """No case reaches the forge, whichever stand-in it forgets: the bench's live call with its stand-in forge left out is
    refused before any process, and a process that slips past finds the refusing `fgj` first on PATH."""
    bad, before = [], len(forge.FENCED)
    with bench({1: {}}, stub=False) as (_, _, tmp):
        live_call(("review", 1), tmp, "unserved.jsonl")
    if len(forge.FENCED) == before:
        bad.append("the bench's live call with no stand-in forge was not refused by the fence")
    del forge.FENCED[before:]
    # Invariant: the shim is run only once it is the `fgj` a process finds, so a fence missing its PATH layer runs nothing.
    if shutil.which("fgj") != str(shim):
        bad.append(f"the fgj a process finds is {shutil.which('fgj')}, not the fence's")
    else:
        said = subprocess.run(("sh", "-c", "fgj api user"), capture_output=True, text=True)
        (shim.parent / "reached").write_text("")
        if said.returncode != 1 or "fenced" not in said.stderr:
            bad.append(f"the fence's fgj answered {said.returncode}: {said.stderr!r}")
    return bad


def stepped_cases():
    """A machine slow enough that the clocks step two hours before each half of a bench call changes nothing: the live
    sweep's stop on the job's clock, which the program does not model, is never due under the selfcheck."""
    step, wall, mono = [0.0], time.time, time.monotonic
    here = sys.modules[__name__]

    def late(half):
        def run(*args, **options):
            step[0] += 7200
            return half(*args, **options)
        return run
    with mock.patch.object(here, "live_call", late(live_call)), mock.patch.object(here, "shadow_of", late(shadow_of)), \
            mock.patch.object(time, "time", lambda: wall() + step[0]), mock.patch.object(time, "monotonic", lambda: mono() + step[0]):
        found = bench_cases()
    return [f"with the clock stepped between the halves: {line}" for line in found]


# Incident: the queue program's rows cases each read the real clock in each half and went red when an hour of a PR's age
# fell between them; here both halves read REVIEW_NOW (2026-12-03T00:00Z) and the job's clock never runs out.
REVIEW_NOW = 1796256000.0


def selfcheck():
    os.environ.pop(tape.VAR, None)
    bad = []
    with forge.fenced() as shim, mock.patch.object(time, "time", lambda: REVIEW_NOW), mock.patch.object(r, "JOB_ENDS", float("inf")):
        for case in (functools.partial(fence_cases, shim), guard_cases, ask_cases, recorded_cases, workflow_cases, clock_cases, bench_cases,
                     stepped_cases):
            with contextlib.redirect_stdout(io.StringIO()):
                try:
                    found = case()
                except Exception as err:
                    found = [f"raised {err!r}"]
            bad += [f"{getattr(case, 'func', case).__name__}: {line}" for line in found]
    bad += [f"a case reached for the forge with no stand-in: {call}" for call in forge.FENCED]
    for line in bad:
        print(f"FAIL review program selfcheck: {line}")
    if bad:
        return 1
    print("ok   review program selfcheck")
    return 0


if __name__ == "__main__":
    args = sys.argv[1:]
    if args == ["--selfcheck"]:
        with forge.sealed():
            sys.exit(selfcheck())
    if len(args) >= 4 and args[0] == "compare" and (args[3:] == ["sweep"] or len(args) == 5 and args[3] == "review" and args[4].isdigit()):
        sys.exit(qs.run_compare(args[1], args[2], "review", lambda path: compare(path, tuple(args[3:]))))
    sys.exit(2)
