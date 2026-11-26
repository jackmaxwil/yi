"""Whole pieces of work as one call. Each returns rows to read; none merges into your files.

    bisect         the commit that broke a check, by halving the history. No model.
    refute         the hunks of a change no test notices, by undoing one at a time. No model.
    unblock        a red gate turned green: repair from the rows, repeat until a round fixes nothing.
    fix            one defect: the failing test first, then the change, in a fork you may merge.
    answer_review  a reviewer's findings: each judged real or settled, the real ones fixed.

Every write lands in a fork or a tree you named, so this session's files are never touched. A cut
is a row in what comes back, never a silence.
"""
from __future__ import annotations

import json
import re
import shlex
from typing import Any

import rlm

from .atoms import EACH_EDIT, EDIT, addresses, draft, edit, gates, judge, settled, write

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
    "fails today for the reason in the task and touches no other file; its `proof` runs just that test. "
    "`change` makes the fix and touches no test; its `proof` is the same command."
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


def outcome(tree: rlm.Tree | None, claims: list, left: list, **more: Any) -> Any:
    """What a recipe hands back: the tree that holds the work, what was proven, what is left."""
    held = tree is not None and tree.name != "self"
    said = f"{len(claims)} proven, {len(left)} left" + (f" in tree {tree.name!r}: read t.diff(), then rlm.tree().merge(t) or t.discard()" if held else "")
    return rlm.Reply({"tree": tree, "claims": claims, "left": left, "summary": said, **more}, "a recipe", "r.left")


async def unblock(tree: rlm.Tree) -> list[dict]:
    """Turn ``tree``'s gate green by repairing from its rows; the rows still red when it stops.

        left = await yi.recipes.unblock(fork)        # [] when the gate is green

    Each round reads the gate, drafts repairs from the failing rows and lands them, a writer a
    copy. It stops when the gate is green or a round leaves as many rows as it found. The gate
    is ``check.gate`` from the config; with none set the one row says so.
    """
    red = await gates(tree)
    for _ in rlm.rounds():
        if not red or all(row["path"] is None for row in red):
            break
        plan = await draft(REPAIR, addresses(tree, [row["path"] for row in red]), found=red)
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

    ``area`` is the addresses the planner reads. The plan is two edits. The test lands only if
    its own command is red without the change; the change lands only if that command turns green.
    Then the gate runs and is repaired. Nothing is merged: ``r.tree`` holds the work.
    """
    if not area:
        return outcome(None, [], [], asked="fix needs `area`: the addresses to read, such as [\"local://src/rotate.rs\"] or what a grep found")
    plan = await draft(task, area, answer=FIX, asked=FIX_ASKED)
    fork = await rlm.tree().fork()
    for change, want in ((plan["test"], "red"), (plan["change"], "green")):
        if why := await edit(change, fork, want):
            return outcome(fork, [], [{"brief": change["brief"], "why": why}])
    return outcome(fork, [{"claim": "red, then green", "proof": plan["change"]["proof"]}], await unblock(fork))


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
        plan = await draft("Fix what these review findings say is wrong.", addresses(tree, [finding.get("path") for finding in real]), found=real, answer=ANSWERS, asked=ANSWER_ASKED)
        failed = {row["brief"]: row["why"] for row in await write(plan["edits"], tree)}
        answered = {number: change for change in plan["edits"] for number in change.get("findings", ())}
        for row in replies:
            if row["real"]:
                change = answered.get(row["finding"])
                why = "the plan gave it no edit" if change is None else failed.get(change["brief"])
                row.update(fixed=why is None, reply=f"not fixed: {why}" if why else f"fixed; its proof is `{change['proof']}`")
    return outcome(tree, [row for row in replies if row["fixed"]], await unblock(tree), replies=replies)
