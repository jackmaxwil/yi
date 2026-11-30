"""The protocol core both twins share: ACP v2 frames in, typed events and one Answer out, no I/O.

Every method that talks to `yi acp` is a generator yielding effects, ("send", line), ("read",),
("call", fn, arg) answered (True, result) or (False, the exception); the blocking twin and `aio`
each run them with their own pipes, so the logic exists once."""
import dataclasses, json, os, re

from . import _schema, _wire

ALLOW, ALWAYS, DENY = "allow", "always", "deny"
MODES = {"auto": "--auto", "ask": "--confirm", "yolo": "--yolo"}
# Words the design names whose door the wire does not have yet, and which stage opens it.
NOT_YET = {
    "tools": "client tools: no per-session tool door on ACP (`_meta.yi.tools` + `_yi/tool_call`, stage D)",
    "check": "check loops: `--check` is `yi ask` only, ACP has no check loop",
    "allow": "per-session rules: no `_meta.yi.allow` on `session/new` (stage B's R2 is not built)",
    "scope": "per-session scope: no `_meta.yi.scope` on `session/new` (R2 is not built)",
    "deny_write": "the wall: no per-session wall words on ACP (R2/R6 are not built)",
    "deny_read": "the wall: no per-session wall words on ACP (R2/R6 are not built)",
    "deny_url": "the wall: no per-session wall words on ACP (R2/R6 are not built)",
    "isolation": "isolation: no worktree or container choice per ACP session",
    "role": "roles: a role belongs to a child, and children are stage C",
    "name": "names: no `_yi/name` setter for a client on ACP",
    "deadline_s": "deadlines: `--deadline` is `yi ask` only",
    "tokens": "token limits: no per-session token budget on ACP",
    "partition": "readers over a partition are children, stage C",
}
QUEUE = ("queue(): input held for after the running turn waits on a turn-end record that names its prompt "
         "(R3, apex/yi#2444); without it a queued prompt's answer cannot be told from the running turn's")
WORDS = {"schema", "model", "thinking", "cwd", "here", "system", "approve", "on_ask"}
SESSION_ID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
BY_NAME = ("a session by name: `session/resume` takes an id, and `session/list` carries a title, "
           "not a name a lookup can trust")
# `AgentEnd.reason` (a RunEnd) is the run's own end; the idle update's stopReason is only the last reply's.
RUN_ENDS = {"error": "error", "length": "length", "guard": "guard", "drained": "drained", "aborted": "cancelled"}
CHILD_ASK = ("a child's ask: `session/request_permission` names no tool or arguments for it, so it was "
             "refused without asking approve")


class NotYet(Exception):
    """A word or verb whose door today's wire does not have; the message names the door."""


class Failed(Exception):
    """Raised by [Answer.require] for a turn that did not stop cleanly, by a verb on a turn that has
    ended, and when a session cannot open."""

    def __init__(self, message, answer=None):
        super().__init__(message)
        self.answer = answer


@dataclasses.dataclass(frozen=True)
class ToolCall:
    tool: str
    args: dict
    id: str
    title: str
    description: str
    rules: tuple = ()
    child: str | None = None
    patch: str | None = None


@dataclasses.dataclass(frozen=True)
class Denied:
    call: ToolCall
    reason: str


@dataclasses.dataclass(frozen=True)
class AskOption:
    label: str
    description: str | None = None
    preview: str | None = None

    def __str__(self):
        return self.label


@dataclasses.dataclass(frozen=True)
class Ask:
    question: str
    options: tuple
    default: str | None
    id: str


@dataclasses.dataclass(frozen=True)
class Text:
    delta: str


@dataclasses.dataclass(frozen=True)
class ToolStart:
    name: str
    args: object
    id: str


@dataclasses.dataclass(frozen=True)
class ToolEnd:
    name: str
    id: str
    result: object
    is_error: bool


@dataclasses.dataclass(frozen=True)
class ChildUpdate:
    name: str
    state: str
    id: object
    cost: object
    update: object


@dataclasses.dataclass(frozen=True)
class Answer:
    text: str
    value: object
    final: str
    usage: object
    cost: float | None
    session: str
    denied: tuple = ()
    asked: tuple = ()

    def __str__(self):
        return self.text

    def __bool__(self):
        return self.final == "stop"

    def require(self):
        """This answer when it stopped cleanly, else [Failed] naming how it ended."""
        if not self:
            raise Failed(f"the turn ended {self.final}", self)
        return self


def decode(kind, value):
    """A wire value as the generated class its Rust type names; anything unmodelled stays JSON."""
    if value is None:
        return None
    generic = re.fullmatch(r"(Option|Vec|Box)<(.*)>", kind)
    if generic:
        if generic[1] == "Vec":
            return tuple(decode(generic[2], v) for v in value) if isinstance(value, list) else value
        return decode(generic[2], value)
    shape = _wire.SHAPES.get(kind.split("::")[-1])
    if hasattr(shape, "VARIANTS"):
        variant = shape.VARIANTS.get(value.get(shape.TAG)) if isinstance(value, dict) else None
        return shape.Other(value) if variant is None else _build(variant, value)
    if hasattr(shape, "WIRE") and isinstance(value, dict):
        return _build(shape, value)
    return value


def _build(cls, value):
    return cls(**{name: decode(kind, value.get(wire)) for name, (wire, kind) in cls.WIRE.items()})


def event(raw):
    """One `AgentEvent`, generated class or friendly view; a shape this SDK cannot read is `Other`."""
    try:
        ev = decode("AgentEvent", raw)
    except (TypeError, AttributeError, ValueError):
        return _wire.AgentEvent.Other(raw)
    E = _wire.AgentEvent
    match ev:
        case E.MessageUpdate(assistant_message_event=_wire.AssistantMessageEvent.TextDelta(delta=d)):
            return Text(d or "")
        case E.ToolExecutionStart(tool_call_id=i, tool_name=n, args=a):
            return ToolStart(n, a, i)
        case E.ToolExecutionEnd(tool_call_id=i, tool_name=n, result=r, is_error=e):
            return ToolEnd(n, i, r, bool(e))
        case E.ChildUpdate(update=_wire.ChildUpdate(name=n, status=s, id=i, cost=c) as u):
            return ChildUpdate(n, s, i, c, u)
    return ev


def _text(message):
    return "".join(c.text or "" for c in message.content or () if isinstance(c, _wire.Content.Text))


def _option(raw):
    if isinstance(raw, dict):
        return AskOption(str(raw.get("label", "")), raw.get("description"), raw.get("preview"))
    return AskOption(str(raw))


def _held_idle(update):
    return update.get("sessionUpdate") == "state_update" and update.get("state") == "idle"


class TurnState:
    """One prompt's run. Its events begin at the `user_message` update carrying the message id
    the prompt's reply names, so a run the session started on its own, or one ahead of a queued
    prompt, is never taken for it; it ends at the next idle."""

    def __init__(self, options, session, children=None):
        self.options, self.session, self.children = options, session, {} if children is None else children
        self.items, self.held, self.mine, self.done, self.stop, self.error = [], [], False, False, None, None
        self.calls, self.requested, self.denied, self.asked = {}, [], [], []
        self.text, self.prompt_id, self.msg_id, self.answer, self.run_end = "", None, None, None, None
        self.replied_to = False
        self.usage, self.cost, self.unknown, self.gaps = [0, 0, 0, 0, 0], 0.0, False, 0
        self.child_cost, self.child_tokens = 0.0, 0

    def replied(self, result):
        """The prompt's reply: its message id marks where this turn's events begin."""
        self.msg_id, self.replied_to = result.get("messageId"), True
        if self.msg_id is None and result.get("queuePlace"):
            self.done, self.stop, self.error = True, "_yi/error", "queued behind another run, with no message id"
            return
        self.claim()

    def feed(self, update):
        if self.mine:
            self.take(update)
        else:
            self.held.append(update)
            self.claim()

    def claim(self):
        if not self.replied_to or self.done:
            return
        mark = [at for at, u in enumerate(self.held)
                if u.get("sessionUpdate") == "user_message" and u.get("messageId") == self.msg_id]
        if self.msg_id is None:
            mark = [0]
        if mark:
            held, self.held, self.mine = self.held[mark[0]:], [], True
            for update in held:
                self.take(update)
            return
        idles = [at for at, u in enumerate(self.held) if _held_idle(u)]
        if idles:
            del self.held[:idles[-1] + 1]

    def take(self, update):
        kind = update.get("sessionUpdate")
        if _held_idle(update):
            self.done, self.stop = True, update.get("stopReason") or "end_turn"
        elif kind == "_yi/event_gap":
            self.gaps += 1
        elif kind == "_yi/event" and not update.get("childId"):
            ev = event(update.get("event"))
            self.track(ev)
            self.items.append(ev)

    def track(self, ev):
        E = _wire.AgentEvent
        match ev:
            case ToolStart(name=n, args=a, id=i):
                self.calls[i] = (n, a if isinstance(a, dict) else {})
            case ToolEnd(name="ask_user", id=i, is_error=False, result=r) if getattr(r, "terminate", None):
                args = self.calls.get(i, ("", {}))[1]
                options = tuple(_option(o) for o in args.get("options") or ())
                self.asked.append(Ask(args.get("question", ""), options, args.get("default"), i))
            case E.PermissionRequested(tool_call_id=i, title=t):
                self.requested.append((i, t))
            case E.MessageEnd(message=_wire.AgentMessage.Assistant(usage=u, error_message=err) as m):
                self.text, self.error = _text(m), err or self.error
                if isinstance(u, _wire.Usage):
                    self.unknown = self.unknown or u.unknown is True
                    for at, n in enumerate((u.input, u.output, u.cache_read, u.cache_write, u.total_tokens)):
                        self.usage[at] += n if isinstance(n, int) else 0
                    total = getattr(u.cost, "total", 0)
                    self.cost += total if isinstance(total, (int, float)) else 0
            case E.AgentEnd(reason=r):
                self.run_end = r
            case ChildUpdate(id=i, cost=c, update=u):
                self.charge(str(i), c, getattr(u, "token_count", 0))

    def charge(self, child, cost, tokens):
        """A child reports its incarnation's running total: charge what grew since its last report
        in this session, and a smaller total as a new incarnation's whole."""
        cost = cost if isinstance(cost, (int, float)) else None
        tokens = tokens if isinstance(tokens, int) else 0
        was_cost, was_tokens = self.children.get(child, (0, 0))
        if cost is not None:
            self.child_cost += cost - was_cost if cost >= was_cost else cost
        self.child_tokens += tokens - was_tokens if tokens >= was_tokens else tokens
        self.children[child] = (was_cost if cost is None else cost, tokens)

    def call_of(self, params):
        """(the asked call, why it cannot be judged or None). Only what the request itself names
        counts: an edit's subject, or this root's `PermissionRequested` event with the same title."""
        subject = (params.get("subject") or {}).get("toolCall") or {}
        diff = next((c for c in subject.get("content") or () if c.get("type") == "diff"), {})
        patch = (diff.get("patch") or {}).get("text")
        title = params.get("title", "")
        rules = tuple(o.get("name", "") for o in params.get("options") or () if o.get("kind") == "allow_always")
        child = (((params.get("_meta") or {}).get("yi") or {}).get("asker") or {}).get("childId")
        sid = subject.get("toolCallId")
        named = [i for i, t in self.requested if t == title and (sid is None or i == sid)]
        self.requested = [(i, t) for i, t in self.requested if i not in named[:1]]
        cid = sid or (named[0] if len(named) == 1 else "")
        call = ToolCall("", {}, cid, title, params.get("description", ""), rules, child, patch)
        if child is not None:
            return call, CHILD_ASK
        if cid not in self.calls or (sid is None and len(named) != 1):
            return call, "the ask names no call this session started, so it was refused without asking approve"
        tool, args = self.calls[cid]
        return dataclasses.replace(call, tool=tool, args=args), None

    def end(self, final=None):
        stop, value = self.stop or "end_turn", None
        if final is None:
            if self.run_end in RUN_ENDS:
                final = RUN_ENDS[self.run_end]
            elif self.run_end not in (None, "stop") or stop not in ("end_turn", "cancelled", "max_tokens"):
                final = "error"
            elif stop != "end_turn":
                final = {"cancelled": "cancelled", "max_tokens": "length"}[stop]
            elif self.error:
                final = "error"
        if final is None and self.asked:
            final = "asked"
        if final is None and self.denied:
            final = "denied"
        if final is None and self.options.get("schema") is not None:
            value, why = _schema.value_of(self.options["schema"], self.text)
            final = "error" if why else None
        if final is None:
            final = "stop" if self.text.strip() else "no_answer"
        i, o, r, w, t = self.usage
        cost = None if self.unknown else float(self.cost + self.child_cost)
        usage = _wire.Usage(input=i, output=o, cache_read=r, cache_write=w, total_tokens=t + self.child_tokens,
                            cost=_wire.Cost(total=cost), unknown=self.unknown or None)
        self.answer = Answer(self.text, value, final, usage, cost, self.session, tuple(self.denied), tuple(self.asked))
        return self.answer


def verdict(choice):
    """The ACP option id for what a callback returned; anything but an allow is a refusal."""
    if choice is True or (isinstance(choice, str) and choice == ALLOW):
        return "allow_once"
    if isinstance(choice, str) and choice == ALWAYS:
        return "allow_always"
    return "reject_once"


def argv(binary, options):
    """`yi acp`'s launch flags: one process per root session, so launch flags are per session."""
    for word in options:
        if word in NOT_YET:
            raise NotYet(f"{word}=: {NOT_YET[word]}")
        if word not in WORDS:
            raise TypeError(f"unknown option {word}=")
    args, model = [binary, "acp"], options.get("model")
    if model is not None:
        args += model.flags() if hasattr(model, "flags") else ["--model", str(model)]
    if options.get("thinking") is not None:
        args += ["--thinking", str(options["thinking"])]
    if options.get("here"):
        args.append("--here")
    if options.get("cwd") is not None:
        args += ["--cwd", os.fspath(options["cwd"])]
    if options.get("system"):
        args += ["--system", options["system"]]
    if options.get("schema") is not None:
        args += ["--schema", json.dumps(_schema.schema_of(options["schema"]))]
    approve = options.get("approve", "auto")
    args.append(MODES.get(approve, "--confirm") if not callable(approve) else "--confirm")
    if not callable(approve) and approve not in MODES:
        raise ValueError(f"approve= takes auto, ask, yolo or a callable, not {approve!r}")
    return args


class Core:
    """One `yi acp` child holding one root session."""

    def __init__(self, options):
        self.options, self.sid, self.turn, self.dead, self.closing = options, None, None, False, False
        self.replies, self.forget, self.serial, self.children, self.info = {}, set(), 0, {}, {}
        self.cwd = os.path.abspath(os.fspath(options.get("cwd") or os.getcwd()))

    def send(self, method, params, forget=False):
        self.serial += 1
        rid = f"sdk{self.serial}"
        if forget:
            self.forget.add(rid)
        frame = {"jsonrpc": "2.0", "method": method, "params": params, "id": rid}
        self.dead = self.dead or not (yield ("send", json.dumps(frame)))
        return rid

    def reply(self, rid, result):
        self.dead = self.dead or not (yield ("send", json.dumps({"jsonrpc": "2.0", "id": rid, "result": result})))

    def call(self, method, params):
        rid = yield from self.send(method, params)
        while rid not in self.replies and not self.dead:
            yield from self.pump()
        frame = self.replies.pop(rid, None)
        if frame is None or "error" in frame:
            why = (frame or {}).get("error", "yi acp closed its stream")
            raise Failed(f"{method}: {why.get('message', why) if isinstance(why, dict) else why}")
        return frame.get("result") or {}

    def pump(self):
        frame = yield ("read",)
        if frame is None:
            self.dead = True
            return
        if not isinstance(frame, dict):
            return
        method, rid, turn = frame.get("method"), frame.get("id"), self.turn
        if method is None and rid is not None:
            if rid in self.forget:
                self.forget.discard(rid)
            elif turn and rid == turn.prompt_id:
                if "error" in frame:
                    turn.done, turn.stop = True, "_yi/error"
                else:
                    turn.replied(frame.get("result") or {})
            else:
                self.replies[rid] = frame
        elif method == "session/request_permission" and rid is not None:
            yield from self.permission(rid, frame.get("params") or {})
        elif rid is not None:
            yield ("send", json.dumps({"jsonrpc": "2.0", "id": rid,
                                       "error": {"code": -32601, "message": f"{method}: not served by yi-sdk"}}))
        elif method == "session/update" and turn:
            params = frame.get("params") or {}
            if params.get("sessionId") == self.sid:
                turn.feed(params.get("update") or {})

    def permission(self, rid, params):
        """Fail closed: with no callable, every ask is refused and recorded, and so is an ask the
        request does not tie to a call this session started. A callback that raises refuses too."""
        turn = self.turn or TurnState(self.options, self.sid, self.children)
        subject = (params.get("subject") or {}).get("toolCall")
        is_child = (((params.get("_meta") or {}).get("yi") or {}).get("asker") or {}).get("childId")
        # Invariant: Yi emits PermissionRequested before it sends the ask, so the event is on its way.
        while not (subject or is_child or not turn.mine or self.dead or turn.done or turn.answer is not None
                   or any(t == params.get("title") for _, t in turn.requested)):
            yield from self.pump()
        call, why = turn.call_of(params)
        approve, raised = self.options.get("approve", "auto"), None
        if why is not None:
            option, reason = "reject_once", why
        elif self.closing:
            option, reason = "reject_once", "the session was closing, so the ask was refused"
        elif callable(approve):
            ok, choice = yield ("call", approve, call)
            raised = None if ok else choice
            option = "reject_once" if raised else verdict(choice)
            reason = f"the approve callback raised {type(raised).__name__}" if raised else "the approve callback refused it"
        else:
            option, reason = "reject_once", "no approve callback was given, so the ask was refused"
        if option == "reject_once":
            turn.denied.append(Denied(call, reason))
        yield from self.reply(rid, {"outcome": {"outcome": "selected", "optionId": option}})
        if raised is not None:
            raise raised

    def open(self, sid=None, last=False):
        if sid is not None and not SESSION_ID.fullmatch(str(sid)):
            raise NotYet(BY_NAME)
        init = yield from self.call("initialize", {"protocolVersion": 2, "info": {"name": "yi-sdk", "version": "0.1.0"}})
        if init.get("protocolVersion") != 2:
            raise Failed(f"yi acp speaks ACP protocol version {init.get('protocolVersion')!r}; yi-sdk speaks 2")
        self.info = init.get("info") or {}
        if last:
            listed = (yield from self.call("session/list", {})).get("sessions") or []
            if not listed:
                raise Failed(f"no stored session in {self.cwd}")
            sid = max(listed, key=lambda s: ((s.get("_meta") or {}).get("yi") or {}).get("createdAt") or 0)["sessionId"]
        if sid:
            yield from self.call("session/resume", {"sessionId": sid, "cwd": self.cwd})
            self.sid = sid
        else:
            self.sid = (yield from self.call("session/new", {"cwd": self.cwd, "mcpServers": []}))["sessionId"]
        return self.sid

    def start(self, text):
        if self.turn and self.turn.answer is None:
            yield from self.finish(self.turn)
        turn = self.turn = TurnState(self.options, self.sid, self.children)
        turn.prompt_id = yield from self.prompt(text)
        return turn

    def prompt(self, text):
        params = {"sessionId": self.sid, "prompt": [{"type": "text", "text": text}]}
        return (yield from self.send("session/prompt", params))

    def next(self, turn):
        """The turn's next event, or None once its Answer is made."""
        while not turn.items:
            if turn.answer is not None:
                return None
            if turn.done:
                if not (yield from self.answer_asks(turn)):
                    turn.end()
                continue
            if self.dead:
                turn.end("error")
                continue
            yield from self.pump()
        return turn.items.pop(0)

    def answer_asks(self, turn):
        """A root's `ask_user` ends its turn and the next prompt is the answer, so `on_ask` replies
        with one more prompt on the same turn; never while the session is closing."""
        on_ask = self.options.get("on_ask")
        if not (on_ask and turn.asked and turn.stop == "end_turn") or self.dead or self.closing:
            return False
        ok, reply = yield ("call", on_ask, turn.asked[-1])
        if not ok:
            raise reply
        if reply is None:
            return False
        turn.asked.clear()
        turn.held, turn.mine, turn.done, turn.stop, turn.msg_id, turn.replied_to = [], False, False, None, None, False
        turn.prompt_id = yield from self.prompt(str(reply))
        return True

    def finish(self, turn):
        while (yield from self.next(turn)) is not None:
            pass
        return turn.answer

    def live(self, verb, turn):
        turn = turn or self.turn
        if turn is None or turn.answer is not None:
            raise Failed(f"{verb}(): the turn has ended, so nothing was sent")
        return turn

    def steer(self, text, turn=None):
        self.live("steer", turn)
        yield from self.send("_yi/steer", {"sessionId": self.sid, "text": text}, forget=True)

    def cancel(self, turn=None):
        self.live("cancel", turn)
        yield from self.send("session/cancel", {"sessionId": self.sid}, forget=True)

    def close(self):
        self.closing = True
        if self.turn and self.turn.answer is None and not self.dead:
            yield from self.cancel()
            yield from self.finish(self.turn)
        if self.sid and not self.dead:
            try:
                yield from self.call("session/close", {"sessionId": self.sid})
            except Failed:
                pass
