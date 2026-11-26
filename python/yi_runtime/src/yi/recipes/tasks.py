"""Whole pieces of work as one call. Each returns rows to read; none merges anything.

    bisect   the commit that broke a check, by halving the history. No model.
    refute   the hunks of a change no test notices, by undoing one at a time. No model.

Every probe runs in a fork that is discarded, so this session's files are never touched. A cut
is a row in what comes back, never a silence.
"""
from __future__ import annotations

import re
import shlex
from typing import Any

import rlm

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


async def _verdict(tree: rlm.Tree, check: str) -> Any:
    """A check read until it is no longer running."""
    reply = await tree.check(check)
    while reply.state == "running":
        reply = await tree.check(check)
    return reply


async def _probe(source: rlm.Tree, check: str, at: str | None = None, before: Any = None) -> Any:
    """``check`` in a fork of ``source`` that is discarded whatever happens."""
    fork = await source.fork(at=at)
    try:
        if before is not None and (refused := await before(fork)):
            return rlm.Reply({"state": "abstain", "why": refused}, "check", "c.state")
        return await _verdict(fork, check)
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

    whole = await _verdict(tree, check)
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
