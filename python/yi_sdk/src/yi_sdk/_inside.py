"""`yi_sdk.aio` as a cell of Yi's kernel: the core's `_yi/host` frames go over the kernel's own host
channel (`rlm.host_request`), with the cell's authority, and nothing else is sent."""
import json, sys

from ._core import Failed

# The code `_yi/host` answers a verb its handler refused; the core raises it as `Failed`.
HOST_FAILED = -32002
PROMPT = ("prompting this session from its own cell: the cell runs inside that session's turn, so the prompt "
          "would wait on the turn that waits on it; start a child instead, `await s.run(prompt, name=...)` "
          "then `await s.result(name)`")
WHY = {
    "session/prompt": PROMPT,
    "run": PROMPT,
    "ask": PROMPT,
    "connect": "connect(): a daemon is joined from outside Yi; in a cell, `yi_sdk.aio.session()` is already "
               "the cell's own session",
}


class OutsideOnly(Failed):
    """A call that only a program outside Yi can make, raised inside a kernel cell; the message
    says why and what to call there instead."""


def channel():
    """The kernel's `rlm.host_request` when this runs in a cell of Yi's kernel, else None: the
    `rlm` module with its Jupyter comm and a live kernel, never a variable someone could set."""
    rlm = sys.modules.get("rlm")
    shell = getattr(rlm, "get_ipython", None)
    if getattr(rlm, "Comm", None) is None or shell is None or getattr(shell(), "kernel", None) is None:
        return None
    return getattr(rlm, "host_request", None)


def outside(what):
    if channel() is not None:
        raise OutsideOnly(WHY[what])


def bare(id, last, options):
    """Inside, the session is the cell's own and already running: a word that picks or launches
    one has nothing to act on, so it is refused, never dropped."""
    words = [*(["id"] if id is not None else []), *(["last"] if last else []), *options]
    if words:
        raise OutsideOnly(f"{words[0]}=: it picks or launches a session, and inside Yi the session is the "
                          "cell's own, already running; call `yi_sdk.aio.session()` with no arguments there "
                          "(a child takes its own model: `s.run(prompt, model=...)`)")


class Channel:
    """The async pipe's place for a cell: a `_yi/host` frame becomes one `rlm.host_request`, its
    reply or refusal the frame the core reads next; any other method is refused before it is sent."""

    tail, proc = (), None

    def __init__(self, ask):
        self.ask, self.replies = ask, []

    async def run(self, gen, deadline=None):
        value = None
        while True:
            try:
                effect = gen.send(value)
            except StopIteration as stop:
                return stop.value
            value = await self.do(effect)

    async def do(self, effect):
        if effect[0] == "read":
            if not self.replies:
                raise OutsideOnly("the session's event stream: a cell has none to read; `events()`, "
                                  "`pending()` and turns are a client's, outside Yi")
            return self.replies.pop(0)
        frame = json.loads(effect[1])
        method, params = frame.get("method"), frame.get("params") or {}
        if method != "_yi/host":
            raise OutsideOnly(WHY.get(method) or f"{method}: a program inside Yi reaches its session through "
                              "the cell's host verbs only (children, mail, tree, memory, watchers, "
                              "subscriptions, goals); run the program outside Yi for this")
        try:
            reply = {"id": frame["id"], "result": await self.ask(params["verb"], params["payload"])}
        except RuntimeError as refused:
            reply = {"id": frame["id"], "error": {"code": HOST_FAILED, "message": str(refused)}}
        self.replies.append(reply)
        return True

    def reaper(self):
        raise OutsideOnly("kill(): the cell's session is not a process this program started; stop a child "
                          "with `await s.interrupt(name)`")

    async def close(self):
        pass
