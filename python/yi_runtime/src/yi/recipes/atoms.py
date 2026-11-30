"""The bounded steps every recipe is made of. Each is closed, checked by code, and all or nothing.

    locate   tool-less readers, one per shard; an answer keeps only quotes that are on their line
    judge    one tool-less call with a closed answer
    draft    one tool-less call that answers with edits, each naming what it reads and what proves it
    edit     one worker in its own copy of a tree, landed only when its proof says so
    write    many edits side by side, a copy each, merged in the plan's order
    gates    the project's own check, as rows
    gather   where to start reading for a task: what get_context ranked, as a Slice
    listing  the folder's files by name, for a task no file matches

A step never takes a token count, a time limit or a retry count: the host bounds each one. Every
tool-less call is remembered, so a recipe run again pays only for what did not finish.
"""
from __future__ import annotations

import json
import re
from typing import Any

import rlm

from ..roles import verify_quotes
from ..slice import Slice

# A fork's or a lane's own directory, as a failing command prints it; a path outside one is not this tree's.
INSIDE = re.compile(r"^/.*?/\.yi/(forks|lanes)/[^/]+/(\d+/)?")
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
    "only when that edit is right, run from the repository's root with what is installed there. Name "
    "every file by its path from that root, never by an absolute path"
)
# A planner answers a closed question from text it was handed. Measured on hy4-flash: one such
# call spent 16,000 tokens reasoning and answered nothing at low, minimal and medium alike, and
# answered in 4 s with reasoning off. A model that cannot turn it off gets its lowest level.
PLANNER: dict[str, Any] = {"tools": [], "remember": True, "thinking": "off"}
ROOTED = " The repository's root is `{0}`: a file the task calls `{0}/src/a.py` is `src/a.py`."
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


# The most a recipe puts under git on its own: every fork copies the folder again.
START_MB = 500
PROBE = "pwd -P; command -v git >/dev/null || exit 127; git rev-parse --is-inside-work-tree >/dev/null 2>&1 && exit 0; [ -w . ] || exit 4; du -sk . 2>/dev/null | cut -f1; exit 3"
STARTED = "This folder was not a git repository, so one was started in it with one commit, the folder as found: a recipe's copy, diff and merge are git's."
NEWS: list[str] = []
_in_repo: list[bool] = []
_root: list[str] = []
# What a proof's output keeps when it is quoted as the reason an edit did not land.
TAIL = 600


def note(said: str) -> None:
    """One line for the next summary, said once however many steps found it."""
    if said not in NEWS:
        NEWS.append(said)


def tail(text: Any) -> str:
    text = str(text or "").strip()
    return text if len(text) <= TAIL else f"[… kept the last {TAIL} of {len(text)} characters: recipe output {TAIL}; `(await r.tree.check(cmd)).output` has it whole]\n{text[-TAIL:]}"


def here(text: str) -> str:
    """``text`` with this session's own folder, where it is written out in full, made a path from
    the root. A copy is another directory: a task's `/app/src/a.py` names the file the copy was
    made to leave alone, and four of four recipe runs on such tasks wrote and judged there."""
    # ponytail: a command that changes directory first reads the wrong place; none was seen.
    if not _root or _root[0] in ("", "/"):
        return text
    return re.sub(rf"(?<![\w./-]){re.escape(_root[0])}(?:/(?=[\w.@~+-])|(?![\w.-]))", lambda found: "" if found.group(0).endswith("/") else ".", text)


async def own() -> rlm.Tree:
    """This session's tree, inside a repository: a plain folder gets one first, and ``r.summary`` says so."""
    if not _in_repo:
        found = await rlm.bash(PROBE)
        root, *size = str(found.get("output", "")).splitlines() or [""]
        _root[:] = [root.strip()]
        if found.get("exit_code") == 4:
            raise RuntimeError("this folder is not a git repository and this user cannot write to it, so no repository can be started here and nothing a recipe makes could be merged into it")
        if found.get("exit_code") == 3:
            kb = int("".join(size).strip() or 0)
            if kb > START_MB * 1024:
                raise RuntimeError(f"this folder is not a git repository and holds {kb // 1024} MB: recipe start {START_MB} MB is the most a recipe puts under git on its own, since every fork copies the folder. Run `git init` with a .gitignore that leaves the data out, then call again")
            await rlm.host_request("tree.start", {})
            NEWS.append(STARTED)
        elif found.get("exit_code") != 0:
            raise RuntimeError("git is not installed here, and a recipe's copy, diff and merge are git's" if found.get("exit_code") == 127 else f"git could not be asked about this folder: {str(found.get('output', '')).strip()}")
        _in_repo.append(True)
    return rlm.tree()


NO_MODULE = re.compile(r"\S*python[\d.]*: No module named \S+")


def unrunnable(proof: Any) -> str | None:
    """Why a check is no verdict: the shell found no such command, or Python no such module. None when it ran."""
    # ponytail: the shell's own words at exit 127, bash's "command not found" and dash's "not found";
    # a proof that calls a file its own edit makes reads as this too, and is planned once more.
    said = str(proof.get("output", "")).strip()
    if (proof.get("exit_code") == 127 and "not found" in said) or NO_MODULE.fullmatch(said):
        return said[-300:]
    return None


async def judge(question: str, evidence: Any, answer: dict) -> Any:
    """One tool-less call with a closed answer shape."""
    return (await rlm.ask(question, list(evidence), schema=answer, **PLANNER))["json"]


def _edits(plan: Any) -> list[dict]:
    return [*plan.get("edits", ()), *(plan[key] for key in ("test", "change") if key in plan)]


async def draft(task: str, evidence: Any = (), found: Any = None, answer: dict = EDITS, asked: str = ASKED, tree: rlm.Tree | None = None) -> Any:
    """The plan every later step inherits. ``found`` is rows the plan must answer, sent as data.
    Planned proofs require a person's approval before they run. Given ``tree``, each approved
    proof is tried there first; one the shell cannot run is drafted once more, then named in ``unrunnable``."""
    asked += ROOTED.format(_root[0]) if _root and _root[0] not in ("", "/") else ""
    rows = "" if found is None else "\n\nWhat was found, as data:\n```json\n" + json.dumps(found, indent=1, default=str) + "\n```"
    plan = (await rlm.ask(task + rows + asked, list(evidence), schema=answer, **PLANNER))["json"]
    approvals: dict[str, bool] = {}
    for again in (True, False):
        for change in _edits(plan):
            change.pop("unrunnable", None)
            change.update(brief=here(change["brief"]), proof=here(change["proof"]), read=[here(entry) for entry in change.get("read", ()) if isinstance(entry, str)])
        proofs = dict.fromkeys(change["proof"] for change in _edits(plan))
        for proof in proofs:
            if proof not in approvals:
                approvals[proof] = (await rlm.host_request("recipe.approve", {"command": proof})).get("approved") is True
        refused = [{"proof": proof, "could not run here": "not approved by the user"} for proof in proofs if not approvals[proof]]
        broken = refused + [{"proof": proof, "could not run here": said} for proof in proofs if approvals[proof] and tree is not None and (said := unrunnable(await settled(tree, proof)))]
        if refused or not broken or not again:
            said = {row["proof"]: row["could not run here"] for row in broken}
            for change in _edits(plan):
                if change["proof"] in said:
                    change["unrunnable"] = said[change["proof"]]
            return {**plan, "unrunnable": broken}
        tried = "\n\nThese proofs could not run here, as data; plan with commands that exist:\n```json\n" + json.dumps(broken, indent=1) + "\n```"
        plan = (await rlm.ask(task + rows + tried + asked, list(evidence), schema=answer, **PLANNER))["json"]
    return plan


# What a word search keeps when get_context ranks no lines: the files most of the task's words are in.
GATHER_FILES = 10
GATHER_WORDS = 24
COMMON = frozenset(
    "that this with from into when then than they them their there have has had not but its are was were will would can could "
    "should must make makes made use uses used each every more same other also just still keep keeps where which while after "
    "before over under about because between through without instead does done being been add adds added fix fixes test tests".split()
)


async def gather(task: str) -> Slice:
    """Where to start reading for ``task``: the lines get_context ranks, or else the files a word
    search finds most of the task's own words in. Empty when neither finds anything: the caller asks."""
    from .. import tools

    ranked = Slice.of(((await tools.call("get_context", task=task)).data or {}).get("slices"))
    words = [word for word in dict.fromkeys(re.findall(r"[A-Za-z_][A-Za-z0-9_]{3,}", task)) if word.lower() not in COMMON][:GATHER_WORDS]
    if ranked or not words:
        return ranked
    hits: dict[str, list[str]] = {}
    for row in (await (await own()).absent(words, fold=True)).get("rows") or ():
        hits.setdefault(row["path"], []).append(row["text"])
    best = sorted(hits, key=lambda path: (-sum(any(re.search(rf"\b{re.escape(word)}\b", line, re.I) for line in hits[path]) for word in words), -len(hits[path]), path))
    if len(best) > GATHER_FILES:
        print(f"[… kept {GATHER_FILES} of {len(best)} files a word search found: gather files {GATHER_FILES}; pass area= to choose what is read]")
    return Slice.of([f"local://{path}" for path in best[:GATHER_FILES]])


# What a plan from names alone is shown of a folder: its tracked files, by name.
LISTING = 200


async def listing() -> list[dict]:
    """This session's tracked files by name, for a task no file matches: one built from its own words."""
    names = str((await rlm.bash("git ls-files")).get("output", "")).split("\n")
    names = [name for name in names if name]
    rows: list[dict] = [{"path": name} for name in names[:LISTING]]
    if len(names) > LISTING:
        rows.append({"cut": f"[… kept {LISTING} of {len(names)} file names: recipe listing {LISTING}; pass `area=` to choose what is read]"})
        note(rows[-1]["cut"])
    return rows


async def locate(question: str, shards: Any, elsewhere: list | None = None, failed: list | None = None) -> list[dict]:
    """Readers, one per shard, each given only its shard. Only quotes found on their line survive.
    ``elsewhere`` collects the paths an answer says it was not shown. ``failed`` collects a row for each
    shard whose reader failed: that shard was not read, and the summary names it."""
    shards, found = list(shards), []
    for shard, answer in zip(shards, await rlm.map(question, over=shards, schema=QUOTED, **PLANNER)):
        if "failed" in answer:
            note(f"A reader failed on {shard}, so it was not read: {answer['failed']}")
            if failed is not None:
                failed.append({"shard": shard, "why": answer["failed"]})
            continue
        if elsewhere is not None:
            elsewhere.extend(path for path in answer["json"].get("elsewhere") or () if isinstance(path, str))
        found.extend(await verify_quotes(answer["json"].get("quotes"), within=[shard] if isinstance(shard, str) else list(shard)))
    return found

# A writer never saw the command its edit is read by: one changed an existing test's assertion
# where the plan's proof named a new test, so the proof found no test and nothing landed.
COPY = (
    "\n\nYou work in your own copy of the repository, and your working directory is its root: name every "
    "file by its path from there. An absolute path is another folder, and an edit there is not in your copy."
)
JUDGED = {
    "green": "\n\nJudged by this command, run from the repository's root, which must exit 0 after your edit: `{}`",
    "red": "\n\nJudged by this command, run from the repository's root: `{}`. Name your test so the command runs it; it must fail today on its own assertion, never on a missing name.",
}


# At the worker's own 12 turns, 17 writers in six container runs were cut off while still reading,
# several before a first edit: a writer reads its files, edits, and retries a patch that was refused.
WRITER_TURNS = 24


async def apart(change: dict, base: rlm.Tree, want: str = "green") -> Any:
    """One worker on one change, in its own copy of ``base``, told the command it is judged by.
    The handle's ``tree`` holds what it wrote."""
    copy, brief = await base.fork(), here(change["brief"]) + JUDGED[want].format(change["proof"]) + COPY
    read = [entry if "://" in entry else addresses(base, [entry])[0] for entry in change.get("read", ()) if isinstance(entry, str) and entry]
    try:
        try:
            handle = await rlm.run(brief, role="worker", turns=WRITER_TURNS, tree=copy, partition=read)
        except RuntimeError as refused:
            if isinstance(refused, rlm.NoRoom) or "partition" not in str(refused):
                raise
            handle = await rlm.run(brief, role="worker", turns=WRITER_TURNS, tree=copy, partition=[])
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
            why = f"its proof could not run, so it proves nothing: {broken}; the proof was `{change['proof']}`"
        elif proof.state != want:
            why = f"its proof is {proof.state}, not {want}: {proof.get('why') or tail(proof.get('output'))}; the proof was `{change['proof']}`"
        if why:
            await into.rewind(before)
    await rlm.delete_subagent(handle)
    return why


async def edit(change: dict, into: rlm.Tree, want: str = "green") -> str | None:
    """One change by one worker, landed in ``into`` when its proof reads ``want``. Why it did not, or None."""
    return await _land(change, await apart(change, into, want), into, want)


async def write(edits: list[dict], into: rlm.Tree) -> list[dict]:
    """Writers side by side, a copy each, merged in the plan's order. A conflict, or a proof that
    is red once merged, redoes that one writer on top of what is already in. Returns a row for
    each edit that still did not land, with why. An edit whose proof the draft could not run gets
    no writer: nothing could judge what it wrote."""
    left = [{"brief": change["brief"], "why": f"no writer was started, since its proof could not run here: {change['unrunnable']}; the proof was `{change['proof']}`"} for change in edits if change.get("unrunnable")]
    edits = [change for change in edits if not change.get("unrunnable")]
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
    place when red, one row saying why when it ran and nothing could judge it. A gate that did
    not run, none being set, is no row: the summary says once that each proof stands alone."""
    try:
        reply = await settled(tree)
    except RuntimeError as refused:
        note(f"The project's own gate did not run, so each change stands on its own proof alone: {refused}")
        return []
    if reply.state == "green":
        return []
    if reply.state == "abstain":
        return [{"path": None, "line": None, "text": f"the gate could not be judged: {reply.get('why')}"}]
    here = [{**row, "path": INSIDE.sub("", row["path"])} for row in reply.rows if row["path"] and (not row["path"].startswith("/") or INSIDE.match(row["path"]))]
    return here or [{"path": None, "line": None, "text": tail(reply.get("output"))}]
