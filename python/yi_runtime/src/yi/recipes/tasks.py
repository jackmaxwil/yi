"""Whole pieces of work as one call. Each returns rows to read; none merges into your files.

    bisect         the commit that broke a check, by halving the history. No model.
    refute         the hunks of a change no test notices, by undoing one at a time. No model.
    unblock        a red gate turned green: repair from the rows, repeat until a round fixes nothing.
    fix            one defect: the failing test first, then the change, in a fork you may merge.
    answer_review  a reviewer's findings: each judged real or settled, the real ones fixed.
    investigate    a question about the code, answered from quoted lines; changes nothing.
    sweep          the same change at every site: one first, then the rest with it as the example.
    remove         a deletion: detach every user, delete, then prove nothing names it.
    feature        a change across files: planned once, written a copy an edit, gated, reviewed.
    do             the one call: what you pass picks which of the above runs.

Every write lands in a fork or a tree you named, so this session's files are never touched. A
folder that is no git repository gets one first, in one commit of the folder as found. A cut is a
row in what comes back, never a silence.
"""
from __future__ import annotations

import asyncio
import json
import re
import shlex
from typing import Any

import rlm

from ..slice import Slice
from .atoms import EACH_EDIT, EDIT, NEWS, addresses, draft, edit, gates, gather, judge, listing, locate, note, own, settled, write
from .review_pod import BRIEFS

# ponytail: a path rule, so a test written inside a source file is found by the line rule below
# only; a project with another layout passes `paths`.
TEST_PATH = re.compile(r"(^|/)(tests?|__tests__|spec)/|(^|/)(test_[^/]*|conftest)\.py$|[._-](test|spec)\.[^/.]+$|_test\.[^/.]+$")
TEST_LINE = re.compile(r"^\+\s*(#\[(\w+::)*test|def test_|(it|test|describe)\()", re.M)
HUNK = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@", re.M)
FENCE = "RECIPES_HUNK_ENDS"


async def _git(*args: str) -> str:
    report = await rlm.bash("git " + shlex.join(args))
    if report.get("exit_code") != 0:
        raise RuntimeError(f"git {' '.join(args)} failed: {str(report.get('output', '')).strip()}")
    return str(report.get("output", "")).strip()


async def _probe(source: rlm.Tree, check: str, at: str | None = None, before: Any = None) -> Any:
    """``check`` in a fork of ``source`` that is discarded whatever happens."""
    fork = await source.fork(at=at)
    try:
        if before is not None and (refused := await before(fork)):
            return rlm.Reply({"state": "abstain", "why": refused}, "check", "c.state")
        return await settled(fork, check)
    finally:
        await fork.discard()


async def bisect(check: str, good: str) -> Any:
    """The commit that broke ``check``, given ``good``, a commit where it passed.

        b = await yi.recipes.bisect("cargo test -p yi-types wire", good="1a2b3c4")
        b.commit, b.subject, b.changed      # None when the commits are not what broke it

    Halves the first-parent history between ``good`` and the head, one fork and one check a
    step, and checks both ends first. A check that abstains ends the search with ``why``.
    """
    here = rlm.tree()
    await _git("merge-base", "--is-ancestor", good, "HEAD")
    total = int(await _git("rev-list", "--count", "--first-parent", f"{good}..HEAD"))
    ran = 0

    async def state_at(back: int) -> Any:
        nonlocal ran
        ran += 1
        return await _probe(here, check, at=await _git("rev-parse", f"HEAD~{back}"))

    def answer(commit: str | None, why: str, **more: Any) -> Any:
        return rlm.Reply({"commit": commit, "subject": None, "changed": [], "why": why, "checks": ran, **more}, "bisect()", "b.commit")

    for back, wanted, said in ((0, "red", "the check passes at the head commit, so no commit broke it: look at the uncommitted files"),
                               (total, "green", f"the check does not pass at {good}, so it is not a good commit")):
        found = await state_at(back)
        if found.state == "abstain":
            return answer(None, f"the check could not be judged: {found.get('why')}")
        if found.state != wanted:
            return answer(None, said)
    passed, failed = 0, total
    while failed - passed > 1:
        middle = (passed + failed) // 2
        found = await state_at(total - middle)
        if found.state == "abstain":
            return answer(None, f"the check could not be judged at HEAD~{total - middle}: {found.get('why')}")
        passed, failed = (middle, failed) if found.state == "green" else (passed, middle)
    commit = await _git("rev-parse", f"HEAD~{total - failed}")
    shown = (await _git("show", "--stat", "--format=%s", commit)).splitlines()
    return answer(commit, f"the first of {total} commits where the check fails", subject=shown[0], changed=[row.strip() for row in shown[1:] if "|" in row])


def hunks(patch: str) -> tuple[str, list[str]]:
    """One file's patch as its header and its hunks, each hunk ending in a newline."""
    starts = [found.start() for found in HUNK.finditer(patch)]
    if not starts:
        return patch, []
    bodies = [patch[start:end] for start, end in zip(starts, [*starts[1:], len(patch)])]
    return patch[: starts[0]], [body if body.endswith("\n") else body + "\n" for body in bodies]


def undo(header: str, hunk: str) -> str | None:
    """The shell command that takes one hunk back out, or None when the hunk cannot ride a heredoc."""
    if FENCE in hunk:
        return None
    return f"git apply -R --whitespace=nowarn - <<'{FENCE}'\n{header}{hunk}{FENCE}"


async def refute(tree: rlm.Tree, check: str, paths: list[str] | None = None) -> Any:
    """The hunks of ``tree``'s change that ``check`` does not notice when they are undone.

        r = await yi.recipes.refute(fork, "cargo test -p yi-tools grep")
        r.unnoticed      # [{path, line, hunk}]: code no test would miss
        r.untried        # [{path, why}]: what could not be tried, each with its reason

    One hunk is taken back out in a fork, ``check`` runs, the fork is discarded. Test files and
    hunks that add a test are skipped; ``paths`` keeps only files under those prefixes. A red
    check counts as noticed whatever made it red, a compile error included.
    """
    unnoticed, untried, tried = [], [], 0

    def reply(why: str | None = None) -> Any:
        said = why or f"{len(unnoticed)} of {tried} hunks went unnoticed" + (f"; {len(untried)} not tried" if untried else "")
        return rlm.Reply({"unnoticed": unnoticed, "untried": untried, "tried": tried, "summary": said}, "refute()", "r.unnoticed")

    whole = await settled(tree, check)
    if whole.state != "green":
        return reply(f"the check is {whole.state} on the change as it stands, so undoing a hunk proves nothing: {whole.get('why') or whole.get('output', '')[-400:]}")
    listing = await tree.fork()
    try:
        names = (await listing.bash("git diff HEAD --name-only")).get("output", "").split("\n")
    finally:
        await listing.discard()
    for path in filter(None, names):
        if TEST_PATH.search(path) or path.endswith(".md") or (paths and not any(path.startswith(prefix) for prefix in paths)):
            continue
        shown = await tree.diff(path=path)
        header, found = hunks(shown.patch)
        if shown.get("cut"):
            found = found[:-1]
            untried.append({"path": path, "why": shown.cut})
        for hunk in found:
            line = int(HUNK.match(hunk).group(1))
            if TEST_LINE.search(hunk):
                continue
            command = undo(header, hunk)
            if command is None:
                untried.append({"path": path, "line": line, "why": f"the hunk holds the marker {FENCE}"})
                continue

            async def take_out(fork: rlm.Tree, command: str = command) -> str | None:
                report = await fork.bash(command)
                return None if report.get("exit_code") == 0 else f"the hunk did not come out: {str(report.get('output', '')).strip()}"

            found_state = await _probe(tree, check, before=take_out)
            if found_state.state == "abstain":
                untried.append({"path": path, "line": line, "why": found_state.get("why")})
                continue
            tried += 1
            if found_state.state == "green":
                unnoticed.append({"path": path, "line": line, "hunk": hunk})
    return reply()


REPAIR = (
    "The project's own gate is red. Plan the smallest edits that turn every row below green. Fix the "
    "code a row points at. Never weaken a check, a baseline or a test to get there, and plan no edit "
    "for a row that is not this change's to fix: say so in an edit-free answer instead."
)
FIX = {"type": "object", "required": ["test", "change"], "properties": {"test": EDIT, "change": EDIT}}
FIX_ASKED = (
    f"\n\nAnswer with JSON: `test` and `change`, two edits. Each has {EACH_EDIT}. `test` adds one test that "
    "fails today for the reason in the task and touches no other file. `change` makes the fix and touches "
    "no test. Both carry one `proof`: the plain command that runs just that test, which fails today and "
    "passes after the change. Never invert its exit code."
)
VERDICT = {"type": "object", "required": ["real", "reason"], "properties": {"real": {"type": "boolean"}, "reason": {"type": "string"}}}
REAL_OR_SETTLED = (
    "A reviewer left the finding below on this change. Is it real: does the code do what the finding says, "
    "and would a user or a later change be hurt by it? Answer `real` true or false and give `reason` in one "
    "or two sentences a reviewer would accept: the line that shows it, or the rule or line that settles it.\n\n"
)
ANSWERS = {
    "type": "object",
    "required": ["edits"],
    "properties": {"edits": {"type": "array", "items": {**EDIT, "required": [*EDIT["required"], "findings"], "properties": {**EDIT["properties"], "findings": {"type": "array", "items": {"type": "integer"}}}}}},
}
ANSWER_ASKED = (
    f"\n\nAnswer with JSON: `edits`, a list. Each edit has {EACH_EDIT}; and `findings`, the numbers of the "
    "findings it answers. Every finding is answered by exactly one edit, and two edits never change one file."
)
NO_AREA = "nothing was found to read for this: pass `area`, the addresses to start from, such as [\"local://src/rotate.rs\"] or what a grep found"
LOOK = (
    "\n\nAnswer with JSON. `quotes`: each line that helps answer it, as {url, line, text}, the url copied "
    "from the fence the line is in and the text copied from the line. `answer`: what those lines show, "
    "or null when this text does not say. `elsewhere`: paths this text points to that you were not shown."
)
FOUND = {"type": "object", "required": ["answer", "quotes"], "properties": {"answer": {"type": "string"}, "quotes": {"type": "array"}}}
CONCLUDE = "\n\nAnswer from the quoted lines below and nothing else. `quotes` lists the ones your answer rests on, copied whole. Say what they do not settle."
FROM_NAMES = (
    "\n\nNo file here holds this task's words, so you are shown the folder's files by name only, as data "
    "below. Plan the files to create or change from the task itself, and give each writer the paths it must read."
)
NO_PROOF = "the planned proof cannot run here ({}): approve it when asked, or specify a runnable test command"


# What one printed summary shows of the copy's patch and of each row; the rest is one call away.
DIFF_CHARS = 12_000
ROW_CHARS = 400


def _row(row: Any, *keys: str) -> str:
    said = str(next((row[key] for key in keys if isinstance(row, dict) and row.get(key)), row))
    return said if len(said) <= ROW_CHARS else f"{said[:ROW_CHARS]} [… kept {ROW_CHARS} of {len(said)} characters of this row: recipe row {ROW_CHARS}; `r.left` and `r.claims` hold each row whole]"


async def outcome(tree: rlm.Tree | None, claims: list, left: list, **more: Any) -> Any:
    """What a recipe hands back: the tree that holds the work, what was proven, what is left.
    ``summary`` is the whole of it to print once: the counts, each row, the patch, the next call."""
    said = [f"{len(claims)} proven by tests, {len(left)} left", *NEWS]
    NEWS.clear()
    said += [f"proven: {_row(row, 'proof', 'claim')}" for row in claims]
    said += [f"left: {_row(row, 'why', 'text')}" for row in left]
    if more.get("asked"):
        said.append(f"asked: {more['asked']}")
    patch = None
    if tree is not None and tree.name != "self":
        patch = "".join([str((await tree.diff(path=path)).get("patch") or "") for path in await changed(tree)])
        said[0] += f" in tree {tree.name!r}"
        if patch:
            said.append("Your files are unchanged: the work is in a copy. Take it with `await rlm.tree().merge(r.tree)`, drop it with `await r.tree.discard()`. Its patch:")
            said.append(patch[:DIFF_CHARS])
            if len(patch) > DIFF_CHARS:
                said.append(f"[… kept {DIFF_CHARS} of {len(patch)} characters of the patch: recipe diff {DIFF_CHARS}; `(await r.tree.diff(path=p)).patch` has one file whole]")
        else:
            said.append("The copy holds no change: `await r.tree.discard()`, then do what is left by hand.")
    return rlm.Reply({"tree": tree, "claims": claims, "left": left, "summary": "\n".join(said), "patch": patch, **more}, "a recipe", "r.summary")


async def unblock(tree: rlm.Tree) -> list[dict]:
    """Turn ``tree``'s gate green by repairing from its rows; the rows still red when it stops.

        left = await yi.recipes.unblock(fork)        # [] when the gate is green

    Each round reads the gate, drafts repairs from the failing rows and lands them, a writer a
    copy. It stops when the gate is green or a round leaves as many rows as it found. The gate
    is ``check.gate`` from the config; with none set nothing is left and the summary says so.
    """
    red = await gates(tree)
    for _ in rlm.rounds():
        if not red or all(row["path"] is None for row in red):
            break
        plan = await draft(REPAIR, addresses(tree, [row["path"] for row in red]), found=red, tree=tree)
        await write(plan["edits"], tree)
        after = await gates(tree)
        stalled, red = len(after) >= len(red), after
        if stalled:
            break
    return red


async def fix(task: str, area: Any = ()) -> Any:
    """One defect, one place, in a fork: the failing test is written and seen red before the change.

        r = await yi.recipes.fix("rotate() drops the last line when size is 0", area=["local://src/rotate.rs"])
        r.claims, r.left      # then (await r.tree.diff()).files, and rlm.tree().merge(r.tree) or r.tree.discard()

    ``area`` is the addresses the planner reads; without it, what get_context ranks for the
    task. The plan is two edits. The test lands only if
    its own command is red without the change; the change lands only if that command turns green.
    A proof whose command the shell cannot find is planned once more, then asked about. Then
    the gate runs and is repaired. Nothing is merged: ``r.tree`` holds the work.
    """
    area = Slice.of(area) or await gather(task)
    if not area:
        return await outcome(None, [], [], asked=NO_AREA)
    fork = await (await own()).fork()
    plan = await draft(task, area, answer=FIX, asked=FIX_ASKED, tree=fork)
    if plan["unrunnable"]:
        await fork.discard()
        return await outcome(None, [], [], asked=NO_PROOF.format(plan["unrunnable"]))
    # A planner told a proof exits 0 when its edit is right wrote the test's as `cmd; [ $? -ne 0 ]`,
    # which reads green while the test fails; the change's command is the one both are read by.
    for change, want in (({**plan["test"], "proof": plan["change"]["proof"]}, "red"), (plan["change"], "green")):
        if why := await edit(change, fork, want):
            return await outcome(fork, [], [{"brief": change["brief"], "why": why}])
    return await outcome(fork, [{"claim": "red, then green", "proof": plan["change"]["proof"]}], await unblock(fork))


async def answer_review(findings: list, tree: rlm.Tree) -> Any:
    """Answer a review round on ``tree``: each finding judged real or settled, the real ones fixed.

        r = await yi.recipes.answer_review([{"path": "src/a.rs", "line": 40, "text": "the cap is never named"}], fork)
        r.replies       # one row a finding: {finding, real, reply, fixed}

    A finding is a string or ``{path, line, text}``. Every finding is judged before anything is
    edited, by a reader that sees only the finding and its file. Real ones go to one plan and are
    written a copy each; a settled one's reply is the reason. Then the gate runs and is repaired.
    """
    findings = [finding if isinstance(finding, dict) else {"text": str(finding)} for finding in findings]

    async def one(finding: dict) -> Any:
        return await judge(REAL_OR_SETTLED + json.dumps(finding, default=str), addresses(tree, [finding.get("path")]), VERDICT)

    verdicts = await rlm.map(one, over=findings)
    replies = [
        {"finding": number, "real": None, "fixed": False, "reply": f"it could not be judged: {verdict['failed']}"} if "failed" in verdict
        else {"finding": number, "real": verdict["real"], "fixed": False, "reply": verdict["reason"]}
        for number, verdict in enumerate(verdicts)
    ]
    real = [{"finding": row["finding"], **findings[row["finding"]]} for row in replies if row["real"]]
    if real:
        plan = await draft("Fix what these review findings say is wrong.", addresses(tree, [finding.get("path") for finding in real]), found=real, answer=ANSWERS, asked=ANSWER_ASKED, tree=tree)
        failed = {row["brief"]: row["why"] for row in await write(plan["edits"], tree)}
        answered = {number: change for change in plan["edits"] for number in change.get("findings", ())}
        for row in replies:
            if row["real"]:
                change = answered.get(row["finding"])
                why = "the plan gave it no edit" if change is None else failed.get(change["brief"])
                row.update(fixed=why is None, reply=f"not fixed: {why}" if why else f"fixed; its proof is `{change['proof']}`")
    return await outcome(tree, [row for row in replies if row["fixed"]], await unblock(tree), replies=replies)


async def investigate(question: str, area: Any = ()) -> Any:
    """Answer a question about the code from quoted lines, and change nothing.

        r = await yi.recipes.investigate("Where is the retry budget set, and who can change it?")
        r.answer, r.quotes        # each quote {url, line, text} was found on its line

    Readers get one shard each and nothing else. A round reads only what no round has read; a
    path a reader says it was not shown is read in the next. It stops when a round adds nothing
    new to read, then one tool-less call answers from the quotes alone.
    """
    area = Slice.of(area) or await gather(question)
    if not area:
        return await outcome(None, [], [], asked=NO_AREA)
    seen, quotes = Slice(), []
    for _ in rlm.rounds():
        shards = [shard - seen for shard in await (area - seen).shards()]
        fresh = Slice.of(*shards)
        if not fresh:
            break
        pointed, failed = [], []
        quotes.extend(await locate(question + LOOK, [list(shard) for shard in shards if shard], pointed, failed))
        unread = Slice.of([row["shard"] for row in failed])
        seen, area = seen | (fresh - unread), area | Slice.of([f"local://{path}" for path in pointed])
    if not quotes:
        return await outcome(None, [], [], answer=None, quotes=[], read=list(seen), summary="no line that was read answers it")
    rows = [{key: quote[key] for key in ("url", "line", "text")} for quote in quotes]
    said = await judge(question + CONCLUDE + "\n```json\n" + json.dumps(rows, indent=1) + "\n```", (), FOUND)
    return await outcome(None, [], [], answer=said["answer"], quotes=rows, read=list(seen), summary=f"{len(rows)} quoted lines from {len(seen)} addresses: read r.answer")


QUESTION = re.compile(r"^\s*(why|where|whether|how|what|which|who|when|does|do|is|are|can|could|should)\b|\?\s*$", re.I)
KIND = {
    "type": "object",
    "required": ["kind"],
    "properties": {"kind": {"type": "string", "enum": ["fix", "sweep", "remove", "feature"]}, "old_form": {"type": "string"}, "names": {"type": "array", "items": {"type": "string"}}},
}
KIND_ASKED = (
    "\n\nSay which kind of change this is. Answer with JSON: `kind` is `fix` for one defect in one place; "
    "`sweep` for the same edit at many sites, with `old_form`, the exact text every site holds today; "
    "`remove` for deleting something, with `names`, the identifiers that must be gone; `feature` for anything else."
)
REMOVE_ASKED = (
    f"\n\nAnswer with JSON: `edits`, a list. Each edit has {EACH_EDIT}. First the edits that stop each user "
    "from naming what is removed, one file an edit; last, the one edit that deletes it. Two edits never change one file."
)
WHICH = (
    "\n\nWhich of these lines would a change for this task read or alter? `quotes`: each such line as "
    "{url, line, text}, the url copied from its fence. `answer`: one sentence on what this text is for, or null."
)
LENS_ASKED = " `quotes`: each line that shows it, as {url, line, text}, the url copied from its fence. `answer`: the finding in one sentence, or null when you find nothing."


def _path(site: Slice) -> str:
    return next(iter(site)).removeprefix("local://").split("#")[0]


async def changed(tree: rlm.Tree) -> list[str]:
    """Every path ``tree``'s change touches, read inside a fork so the list is never cut."""
    async with await tree.fork() as listing:
        report = await listing.bash("git status --porcelain --untracked-files=all")
    return [row[3:].split(" -> ")[-1] for row in str(report.get("output", "")).splitlines() if len(row) > 3]


async def review(tree: rlm.Tree) -> list[dict]:
    """Readers over what ``tree`` changed, one lens each; a finding stands only on a quote found on its line."""
    area = Slice.of(addresses(tree, await changed(tree)))
    shards = [list(shard) for shard in await area.shards()]
    read = await asyncio.gather(*(locate(brief + LENS_ASKED, shards) for brief in BRIEFS.values()))
    return [{"lens": lens, **{key: quote[key] for key in ("url", "line", "text")}} for lens, quotes in zip(BRIEFS, read) for quote in quotes]


async def _proven(tree: rlm.Tree, edits: list[dict], left: list[dict]) -> list[dict]:
    """A claim for each edit that landed: its proof, and whether the new tests are red without the change."""
    missed = {row["brief"] for row in left}
    tests = [path for path in await changed(tree) if TEST_PATH.search(path)]
    claims = []
    for proof in dict.fromkeys(change["proof"] for change in edits if change["brief"] not in missed):
        seen = await tree.both(proof, tests) if tests else None
        claims.append({"proof": proof, "claim": "red without the change, green with it" if seen and seen.proven else "green; not seen red without the change"})
    return claims


async def sweep(task: str, old_form: str) -> Any:
    """The same change at every place that holds ``old_form``: one site first, then the rest with it as the example.

        r = await yi.recipes.sweep("Rename retry_budget to retry_limit", old_form="retry_budget")
        r.claims, r.left          # the claim is that no tracked line holds old_form any more

    ``old_form`` is a name, matched as a whole word. One writer does the first file, and a first
    file that will not change stops the sweep with ``asked`` before any other is touched. The
    rest are written a copy each, each shown the first file's patch; then the gate runs.
    """
    sites = Slice.of((await (await own()).absent([old_form])).get("rows")).by_file()
    if not sites:
        return await outcome(None, [], [], asked=f"no tracked line holds `{old_form}` as a whole word, so there is nothing to sweep")
    fork = await (await own()).fork()

    def at(site: Slice, example: str = "") -> dict:
        path = _path(site)
        gone = f"git grep -qFw -e {shlex.quote(old_form)} -- {shlex.quote(path)}; found=$?; [ $found -eq 1 ]"
        return {"brief": f"{task}\n\nDo it in `{path}` only, at every place that holds `{old_form}`.{example}", "read": addresses(fork, [path]), "proof": gone}

    first = at(sites[0])
    if why := await edit(first, fork):
        return await outcome(fork, [], [{"brief": first["brief"], "why": why}], asked="the first site did not land, so no other was tried: read why, sharpen the task, call again")
    shown = (await fork.diff(path=_path(sites[0]))).patch
    left = await write([at(site, f"\n\nThe same change, already made in another file:\n```diff\n{shown}\n```") for site in sites[1:]], fork)
    still = await fork.absent([old_form])
    claims = [{"claim": f"no tracked line holds `{old_form}`", "proof": "t.absent"}] if still.state == "green" else []
    return await outcome(fork, claims, [*left, *(still.get("rows") or []), *await unblock(fork)])


async def remove(task: str, names: list[str]) -> Any:
    """Delete something and prove nothing names it: detach every user, delete, then search.

        r = await yi.recipes.remove("Remove the legacy exporter", names=["LegacyExporter", "export_legacy"])
        r.claims, r.left          # the claim is that no tracked line names them

    Every place that names one of ``names`` is found first and sent to the plan as data. The plan
    orders its edits users first and the deletion last; they are written a copy each and merged
    in that order. What still names them afterwards is in ``left``, each with its place.
    """
    uses = (await (await own()).absent(names)).get("rows") or []
    if not uses:
        return await outcome(None, [], [], asked=f"no tracked line names {', '.join(names)}, so there is nothing to remove")
    fork = await (await own()).fork()
    plan = await draft(task, addresses(rlm.tree(), [row["path"] for row in uses]), found=uses, asked=REMOVE_ASKED, tree=fork)
    left = await write(plan["edits"], fork)
    still = await fork.absent(names)
    claims = [{"claim": f"no tracked line names {', '.join(names)}", "proof": "t.absent"}] if still.state == "green" else []
    return await outcome(fork, claims, [*left, *(still.get("rows") or []), *await unblock(fork)])


async def feature(task: str, area: Any = ()) -> Any:
    """A change across files, in a fork: planned once, written a copy an edit, gated, then reviewed.

        r = await yi.recipes.feature("Add a --since flag to yi log", area=hits)
        r.claims, r.left, r.findings

    An area too big for one brief is first narrowed by readers to the lines the task touches.
    A task no file matches, a build from nothing, is planned from the folder's file names alone.
    A plan with no edits, or an area no reader could quote from, stops with ``asked`` before
    anything is written. ``findings`` are a reviewer's, each on a quoted line; none is acted on.
    """
    return await _feature(task, Slice.of(area) or await gather(task))


async def _feature(task: str, area: Slice) -> Any:
    names = None
    if not area:
        await own()
        names = await listing()
        note(f"No file here holds this task's words, so it was planned from the folder's {sum('path' in row for row in names)} file names alone.")
    elif not await area.atomic():
        area = Slice.of(await locate(task + WHICH, [list(shard) for shard in await area.shards()]))
        if not area:
            return await outcome(None, [], [], asked="no reader could quote a line this task touches: the area is the wrong place, so pass a better one")
    fork = await (await own()).fork()
    plan = await draft(task + (FROM_NAMES if names is not None else ""), area, found=names, tree=fork)
    if not plan["edits"]:
        await fork.discard()
        return await outcome(None, [], [], asked="the plan holds no edit: the task names nothing to change in what was read")
    left = await write(plan["edits"], fork)
    claims = await _proven(fork, plan["edits"], left)
    return await outcome(fork, claims, [*left, *await unblock(fork)], findings=await review(fork))


# What a cell has before its 600 s ceiling, less the time to say so: `rlm.ask`'s own default wait.
ROOM = 540.0
_RUNS: dict[str, Any] = {}


async def do(task: Any, area: Any = (), tree: rlm.Tree | None = None) -> Any:
    """One call for a whole piece of work. What you pass picks the recipe.

        r = await yi.recipes.do("rotate() drops the last line when size is 0")
        r.summary, r.claims, r.left, r.get("asked"), r.get("running")

    Work that is not done when the cell's time is nearly up keeps going without the cell:
    ``r.running`` names it, you are woken with its summary when it ends, and
    ``await yi.recipes.result(name)`` returns what it came to. Past its cell it reaches children
    and trees only, never your own tools, so everything it writes is in a fork.
    """
    name = f"run{len(_RUNS) + 1}"
    run = _RUNS[name] = asyncio.ensure_future(_route(task, area, tree))
    try:
        done, _ = await asyncio.wait({run}, timeout=ROOM)
    except asyncio.CancelledError:
        run.cancel()
        raise
    if done:
        try:
            return run.result()
        except rlm.NoRoom as refused:
            return await outcome(None, [], [], asked=f"the host has no room to start this now: {refused}")
        except RuntimeError as failed:
            return await outcome(None, [], [], asked=f"the recipe stopped before any change, so do this by hand: {str(failed)[:ROW_CHARS]}")

    def ended(finished: Any) -> None:
        said = "it was stopped" if finished.cancelled() else f"it failed: {finished.exception()!r}" if finished.exception() else str(finished.result().get("summary", "")).split("\n")[0]
        asyncio.ensure_future(rlm.host_request("program.done", {"name": name, "summary": str(said)}))

    run.add_done_callback(ended)
    said = f"still working as {name!r}: it goes on after this cell and you are woken when it ends; then `r = await yi.recipes.result({name!r})`"
    return rlm.Reply({"running": name, "summary": said}, "do()", "r.running")


async def result(name: str | None = None) -> Any:
    """What a recipe that outlived its cell came to; the newest when no name is given."""
    name = name or next(reversed(_RUNS), None)
    if name not in _RUNS:
        raise KeyError(f"no recipe ran as {name!r}; these did: {', '.join(_RUNS) or 'none'}")
    if not _RUNS[name].done():
        return rlm.Reply({"running": name, "summary": f"{name!r} is still working; you are woken when it ends"}, "result()", "r.running")
    return _RUNS[name].result()


async def _route(task: Any, area: Any = (), tree: rlm.Tree | None = None) -> Any:
    """What ``do`` runs: the recipe that fits what it was given.

        r = await yi.recipes.do("rotate() drops the last line when size is 0")      # a change
        r = await yi.recipes.do("Why does the second reader miss the cache?")        # a question
        r = await yi.recipes.do(findings, tree=fork)                                 # a review round
        r = await yi.recipes.do(fork)                                                # a red gate

    A question is investigated. A list is findings, answered on ``tree``. A Tree has its gate
    repaired. Any other task is classed by one tool-less call as a fix, a sweep, a removal or a
    feature; one no file matches is built from the folder's file names. Work on this session's
    own files is done in a fork of them: ``r.tree`` holds it,
    nothing is merged, and ``r.asked`` is set when the recipe stopped for you to decide.
    """
    if isinstance(task, (rlm.Tree, list, tuple)):
        tree = task if isinstance(task, rlm.Tree) else tree or rlm.tree()
        tree = await (await own()).fork() if tree.name == "self" else tree
        return await answer_review(list(task), tree) if not isinstance(task, rlm.Tree) else await outcome(tree, [], await unblock(tree))
    if QUESTION.search(task):
        return await investigate(task, area)
    await own()
    area = Slice.of(area) or await gather(task)
    if not area:
        return await _feature(task, area)
    kind = await judge(task + KIND_ASKED, area, KIND)
    if kind["kind"] == "sweep" and kind.get("old_form"):
        return await sweep(task, kind["old_form"])
    if kind["kind"] == "remove" and kind.get("names"):
        return await remove(task, kind["names"])
    return await (fix if kind["kind"] == "fix" else _feature)(task, area)
