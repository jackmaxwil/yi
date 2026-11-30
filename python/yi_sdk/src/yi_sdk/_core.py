"""The protocol core both twins share: ACP v2 frames in, typed events and one Answer out, no I/O.

Every method that talks to `yi acp` is a generator yielding effects, ("send", line), ("read",),
("call", fn, arg); the blocking twin and `aio` each run them with their own pipes, so the logic
exists once."""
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


class NotYet(Exception):
    """A word or verb whose door today's wire does not have; the message names the door."""


class Failed(Exception):
    """Raised by [Answer.require] for a turn that did not stop cleanly, and when a session cannot open."""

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


@dataclasses.dataclass(frozen=True)
class Denied:
    call: ToolCall
    reason: str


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
    cost: float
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


class TurnState:
    """One prompt's run. It has ended only at the idle update after its own running one: a prompt
    is answered when queued, and an idle left from the turn before can arrive first."""

    def __init__(self, options, session):
        self.options, self.session = options, session
        self.items, self.ran, self.done, self.stop, self.error = [], False, False, None, None
        self.calls, self.open_calls, self.denied, self.asked = {}, [], [], []
        self.text, self.prompt_id, self.answer, self.run_end = "", None, None, None
        self.usage, self.cost, self.child_cost = [0, 0, 0, 0, 0], 0.0, {}

    def feed(self, update):
        kind = update.get("sessionUpdate")
        if kind == "state_update":
            state = update.get("state")
            self.ran = self.ran or state == "running"
            if state == "idle" and self.ran:
                self.done, self.stop = True, update.get("stopReason") or "end_turn"
        elif kind == "_yi/event" and not update.get("childId"):
            ev = event(update.get("event"))
            self.track(ev)
            self.items.append(ev)

    def track(self, ev):
        E = _wire.AgentEvent
        match ev:
            case ToolStart(name=n, args=a, id=i):
                self.calls[i] = (n, a if isinstance(a, dict) else {})
                self.open_calls.append(i)
            case ToolEnd(name="ask_user", id=i, is_error=False, result=r) if getattr(r, "terminate", None):
                args = self.calls.get(i, ("", {}))[1]
                options = tuple(o.get("label") if isinstance(o, dict) else o for o in args.get("options") or ())
                self.asked.append(Ask(args.get("question", ""), options, args.get("default"), i))
            case ToolEnd(id=i) if i in self.open_calls:
                self.open_calls.remove(i)
            case E.MessageEnd(message=_wire.AgentMessage.Assistant(usage=u, error_message=err) as m):
                self.text, self.error = _text(m), err or self.error
                if isinstance(u, _wire.Usage):
                    for at, n in enumerate((u.input, u.output, u.cache_read, u.cache_write, u.total_tokens)):
                        self.usage[at] += n if isinstance(n, int) else 0
                    total = getattr(u.cost, "total", 0)
                    self.cost += total if isinstance(total, (int, float)) else 0
            case E.AgentEnd(reason=r):
                self.run_end = r
            case ChildUpdate(id=i, cost=c) if isinstance(c, (int, float)):
                self.child_cost[str(i)] = c

    def call_of(self, params):
        subject = ((params.get("subject") or {}).get("toolCall") or {}).get("toolCallId")
        cid = subject or (self.open_calls[-1] if self.open_calls else "")
        tool, args = self.calls.get(cid, ("", {}))
        rules = tuple(o.get("name", "") for o in params.get("options") or () if o.get("kind") == "allow_always")
        asker = (((params.get("_meta") or {}).get("yi") or {}).get("asker") or {}).get("childId")
        return ToolCall(tool, args, cid, params.get("title", ""), params.get("description", ""), rules, asker)

    def end(self, final=None):
        stop = self.stop or "end_turn"
        value, why = None, None
        if final is None and (stop == "cancelled" or self.run_end == "aborted"):
            final = "cancelled"
        if final is None and (stop != "end_turn" or self.error):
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
        usage = _wire.Usage(input=i, output=o, cache_read=r, cache_write=w, total_tokens=t,
                            cost=_wire.Cost(total=self.cost))
        self.answer = Answer(self.text, value, final, usage, float(self.cost + sum(self.child_cost.values())),
                             self.session, tuple(self.denied), tuple(self.asked))
        return self.answer


def verdict(choice):
    """The ACP option id for what a callback returned; anything but an allow is a refusal."""
    if choice is True or choice == ALLOW:
        return "allow_once"
    if choice == ALWAYS:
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
        self.options, self.sid, self.turn, self.dead = options, None, None, False
        self.replies, self.serial = {}, 0
        self.cwd = os.path.abspath(os.fspath(options.get("cwd") or os.getcwd()))

    def send(self, method, params, notify=False):
        self.serial += 1
        rid = None if notify else f"sdk{self.serial}"
        frame = {"jsonrpc": "2.0", "method": method, "params": params, **({} if notify else {"id": rid})}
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
        method, rid = frame.get("method"), frame.get("id")
        if method is None and rid is not None:
            self.replies[rid] = frame
            turn = self.turn
            if turn and rid == turn.prompt_id and "error" in frame:
                turn.done, turn.stop = True, "_yi/error"
        elif method == "session/request_permission" and rid is not None:
            yield from self.permission(rid, frame.get("params") or {})
        elif rid is not None:
            yield ("send", json.dumps({"jsonrpc": "2.0", "id": rid,
                                       "error": {"code": -32601, "message": f"{method}: not served by yi-sdk"}}))
        elif method == "session/update" and self.turn:
            params = frame.get("params") or {}
            if params.get("sessionId") == self.sid:
                self.turn.feed(params.get("update") or {})

    def permission(self, rid, params):
        """Fail closed: with no callable, every ask is refused and recorded."""
        turn = self.turn or TurnState(self.options, self.sid)
        call = turn.call_of(params)
        approve = self.options.get("approve", "auto")
        if callable(approve):
            choice = yield ("call", approve, call)
            option = verdict(choice)
            reason = "the approve callback refused it"
        else:
            option, reason = "reject_once", "no approve callback was given, so the ask was refused"
        if option == "reject_once":
            turn.denied.append(Denied(call, reason))
        yield from self.reply(rid, {"outcome": {"outcome": "selected", "optionId": option}})

    def open(self, sid=None, last=False):
        yield from self.call("initialize", {"protocolVersion": 2, "info": {"name": "yi-sdk", "version": "0.1.0"}})
        if last:
            listed = (yield from self.call("session/list", {})).get("sessions") or []
            here = [s for s in listed if s.get("cwd") in (None, self.cwd)]
            if not here:
                raise Failed(f"no stored session in {self.cwd}")
            sid = max(here, key=lambda s: ((s.get("_meta") or {}).get("yi") or {}).get("createdAt") or 0)["sessionId"]
        if sid:
            yield from self.call("session/resume", {"sessionId": sid, "cwd": self.cwd})
            self.sid = sid
        else:
            self.sid = (yield from self.call("session/new", {"cwd": self.cwd, "mcpServers": []}))["sessionId"]
        return self.sid

    def start(self, text):
        if self.turn and self.turn.answer is None:
            yield from self.finish(self.turn)
        turn = self.turn = TurnState(self.options, self.sid)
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
        with one more prompt on the same turn."""
        on_ask = self.options.get("on_ask")
        if not (on_ask and turn.asked and turn.stop == "end_turn") or self.dead:
            return False
        reply = yield ("call", on_ask, turn.asked[-1])
        if reply is None:
            return False
        turn.asked.clear()
        turn.ran, turn.done, turn.stop = False, False, None
        turn.prompt_id = yield from self.prompt(str(reply))
        return True

    def finish(self, turn):
        while (yield from self.next(turn)) is not None:
            pass
        return turn.answer

    def steer(self, text):
        yield from self.send("_yi/steer", {"sessionId": self.sid, "text": text})

    def cancel(self):
        yield from self.send("session/cancel", {"sessionId": self.sid})

    def close(self):
        if self.turn and self.turn.answer is None and not self.dead:
            yield from self.cancel()
            yield from self.finish(self.turn)
        if self.sid and not self.dead:
            try:
                yield from self.call("session/close", {"sessionId": self.sid})
            except Failed:
                pass
