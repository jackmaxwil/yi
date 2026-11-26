"""The bounded steps every recipe is made of. Each is closed, checked by code, and all or nothing.

    locate   tool-less readers, one per shard; an answer keeps only quotes that are on their line
    judge    one tool-less call with a closed answer
    draft    one tool-less call that answers with edits, each naming what it reads and what proves it
    edit     one worker in its own copy of a tree, landed only when its proof says so
    write    many edits side by side, a copy each, merged in the plan's order
    gates    the project's own check, as rows
    gather   where to start reading for a task: what get_context ranked, as a Slice

A step never takes a token count, a time limit or a retry count: the host bounds each one. Every
tool-less call is remembered, so a recipe run again pays only for what did not finish.
"""
from __future__ import annotations

import json
from typing import Any

import rlm

from ..roles import verify_quotes
from ..slice import Slice

EDIT = {
    "type": "object",
    "required": ["brief", "read", "proof"],
    "properties": {"brief": {"type": "string"}, "read": {"type": "array", "items": {"type": "string"}}, "proof": {"type": "string"}},
}
EDITS = {"type": "object", "required": ["edits"], "properties": {"edits": {"type": "array", "items": EDIT}}}
QUOTED = {"type": "object", "required": ["answer", "quotes"], "properties": {"quotes": {"type": "array"}}}
EACH_EDIT = (
    "`brief`, what one writer who sees nothing else must change and why; `read`, the addresses that "
    "writer needs, copied from the ones you were given; and `proof`, one shell command that exits 0 "
    "only when that edit is right, run from the repository's root with what is installed there"
)
ASKED = f"\n\nAnswer with JSON: `edits`, a list. Each edit has {EACH_EDIT}. Keep edits apart: two edits never change one file."


def addresses(tree: rlm.Tree, paths: Any) -> list[str]:
    """Where a tree's files are read from: this session's own by local address, a fork's by its name."""
    return sorted({f"local://{path}" if tree.name == "self" else f"tree://{tree.name}/{path}" for path in paths if path})


async def settled(tree: rlm.Tree, cmd: str | None = None) -> Any:
    """A check read until it is no longer running. No ``cmd`` is the project's gate."""
    reply = await tree.check(cmd)
    while reply.state == "running":
        reply = await tree.check(cmd)
    return reply


def unrunnable(proof: Any) -> str | None:
    """Why a check is no verdict: the shell could not find its command. None when it ran."""
    # ponytail: the shell's own words at exit 127; a runner that hides them reads as red.
    said = str(proof.get("output", "")).strip()
    if proof.get("exit_code") == 127 and "command not found" in said:
        return said[-300:]
    return None


async def judge(question: str, evidence: Any, answer: dict) -> Any:
    """One tool-less call with a closed answer shape."""
    return (await rlm.ask(question, list(evidence), tools=[], schema=answer, remember=True))["json"]


async def draft(task: str, evidence: Any = (), found: Any = None, answer: dict = EDITS, asked: str = ASKED) -> Any:
    """The plan every later step inherits. ``found`` is rows the plan must answer, sent as data."""
    rows = "" if found is None else "\n\nWhat was found, as data:\n```json\n" + json.dumps(found, indent=1, default=str) + "\n```"
    return (await rlm.ask(task + rows + asked, list(evidence), tools=[], schema=answer, remember=True))["json"]


async def gather(task: str) -> Slice:
    """Where to start reading for ``task``. Empty when get_context ranked no lines: the caller asks."""
    from .. import tools

    return Slice.of(((await tools.call("get_context", task=task)).data or {}).get("slices"))


async def locate(question: str, shards: Any, elsewhere: list | None = None) -> list[dict]:
    """Readers, one per shard, each given only its shard. Only quotes found on their line survive.
    ``elsewhere`` collects the paths an answer says it was not shown."""
    shards, found = list(shards), []
    for shard, answer in zip(shards, await rlm.map(question, over=shards, tools=[], schema=QUOTED, remember=True)):
        if "failed" not in answer:
            if elsewhere is not None:
                elsewhere.extend(path for path in answer["json"].get("elsewhere") or () if isinstance(path, str))
            found.extend(await verify_quotes(answer["json"].get("quotes"), within=[shard] if isinstance(shard, str) else list(shard)))
    return found


async def apart(change: dict, base: rlm.Tree) -> Any:
    """One worker on one change, in its own copy of ``base``. The handle's ``tree`` holds what it wrote."""
    copy = await base.fork()
    try:
        handle = await rlm.run(change["brief"], role="worker", tree=copy, partition=list(change.get("read", ())))
    except BaseException:
        await copy.discard()
        raise
    await handle.result()
    return handle


async def _land(change: dict, handle: Any, into: rlm.Tree, want: str) -> str | None:
    """Fold one writer's copy into ``into`` and read its proof there. Why it did not land, or None."""
    before = await into.head()
    merged = await into.merge(handle.tree)
    why = f"it conflicted on {', '.join(merged['conflicts'])}" if merged.get("conflicts") else None
    if why:
        await rlm.discard_worktree(handle.name, force=True)
    else:
        proof = await settled(into, change["proof"])
        if broken := unrunnable(proof):
            why = f"its proof `{change['proof']}` could not run, so it proves nothing: {broken}"
        elif proof.state != want:
            said = proof.get("why") or str(proof.get("output", "")).strip()[-600:]
            why = f"its proof `{change['proof']}` is {proof.state}, not {want}: {said}"
        if why:
            await into.rewind(before)
    await rlm.delete_subagent(handle)
    return why


async def edit(change: dict, into: rlm.Tree, want: str = "green") -> str | None:
    """One change by one worker, landed in ``into`` when its proof reads ``want``. Why it did not, or None."""
    return await _land(change, await apart(change, into), into, want)


async def write(edits: list[dict], into: rlm.Tree) -> list[dict]:
    """Writers side by side, a copy each, merged in the plan's order. A conflict, or a proof that
    is red once merged, redoes that one writer on top of what is already in. Returns a row for
    each edit that still did not land, with why."""
    left = []
    for change, handle in zip(edits, await rlm.map(apart, over=edits, base=into)):
        if isinstance(handle, dict):
            why = handle["failed"]
        elif why := await _land(change, handle, into, "green"):
            why = await edit({**change, "brief": f"{change['brief']}\n\nA first attempt did not land: {why}"}, into)
        if why:
            left.append({"brief": change["brief"], "why": why})
    return left


async def gates(tree: rlm.Tree) -> list[dict]:
    """The project's own check on ``tree`` as rows: empty when green, one row per failure with its
    place when red, one row saying why when nothing could judge it."""
    try:
        reply = await settled(tree)
    except RuntimeError as refused:
        return [{"path": None, "line": None, "text": str(refused)}]
    if reply.state == "green":
        return []
    if reply.state == "abstain":
        return [{"path": None, "line": None, "text": f"the gate could not be judged: {reply.get('why')}"}]
    return reply.rows
