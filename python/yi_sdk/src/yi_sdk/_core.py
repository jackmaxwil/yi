"""The protocol core both twins share: ACP v2 frames in, typed events and one Answer out, no I/O.

Every method that talks to `yi acp` is a generator yielding effects, ("send", line), ("read",),
("call", fn, arg) answered (True, result) or (False, the exception); the blocking twin and `aio`
each run them with their own pipes, so the logic exists once."""
import dataclasses, inspect, json, os, re, time, types, typing, uuid

from . import _wire
from ._version import VERSION

ALLOW, ALWAYS, DENY = "allow", "always", "deny"
MODES = {"auto": "--auto", "ask": "--confirm", "yolo": "--yolo"}
# Words the design names whose door the wire does not have yet, and which stage opens it.
NOT_YET = {
    "role": "roles: a role belongs to a child; start one with `Session.run(prompt, role=...)`",
    "partition": "a partition is a child's: `Session.run(prompt, partition=[...])`",
}
# Words that only narrow, each passed as its repeatable `yi ask` flag.
NARROWING = {"scope": "--scope", "deny_write": "--deny-write", "deny_read": "--deny-read", "deny_url": "--deny-url"}
WORDS = {"model", "thinking", "cwd", "here", "isolation", "system", "approve", "on_ask", "tools", "session_dir",
         "deadline_s", "unattended", "allow", "name", "tokens", *NARROWING}
SESSION_ID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", re.IGNORECASE)
# How many sessions a refused name lists before its cut row.
NAMES_SHOWN = 8
# Words a daemon's session cannot take; every other launch word rides its `session/new` (`_meta.yi.launch`).
ATTACHED_NOT_YET = {
    "session_dir": "the session directory: the daemon's workers store sessions where the daemon does",
    "unattended": "an unattended session: the daemon's workers take no `--headless`, and `session/new` carries no "
                  "such word; open a private session for it",
}
# The launch words a daemon session's `session/new` carries, by their wire name.
LAUNCH = {"scope": "scope", "deny_write": "denyWrite", "deny_read": "denyRead", "deny_url": "denyUrl",
          "allow": "allow", "name": "name", "tokens": "tokens", "deadline_s": "deadlineS", "system": "system",
          "here": "here", "isolation": "isolation"}
# A joined session is someone else's: a program prompts it, but never reconfigures it.
JOINED_NOT_YET = {
    "mode": "a mode word on a joined session: it would change the person's session",
    "model": "model= on a joined session: it would change the person's session",
    "thinking": "thinking= on a joined session: it would change the person's session",
}
# A daemon's worker runs a check with the daemon's authority, outside its permission gate.
CHECK_ATTACHED = ("check=: a daemon session runs no client's check, which would run with the daemon's authority and "
                  "outside its permission gate; open a private session (`yi.session(...)`) for a checked prompt")
DROPPED = "the daemon closed this connection: it stopped, or it dropped a client more than 4096 lines behind"
# `AgentEnd.reason` (a RunEnd) is the run's own end; the idle update's stopReason is only the last reply's.
RUN_ENDS = {"error": "error", "length": "length", "guard": "guard", "drained": "drained", "aborted": "cancelled"}
# A child's ask names its tool only in a title of Yi's "<tool> requires permission"; any other title
# (egress, git push, a plan's proof) leaves `ToolCall.tool` None, never a guessed name.
ASKED = re.compile(r"(\S+) requires permission")
TOOL_NAME = re.compile(r"[A-Za-z0-9_-]{1,64}")
# The kernel's `list_subagents` reads the roster's words as `status()` states.
ROSTER = {"running": "running", "completed": "finished", "error": "failed"}


class NotYet(Exception):
    """A word or verb whose door today's wire does not have; the message names the door."""


class Failed(Exception):
    """Raised by [Answer.require] for a turn that did not stop cleanly, by a verb on a turn that has
    ended, when a session cannot open, and by a child verb the host refused."""

    def __init__(self, message, answer=None):
        super().__init__(message)
        self.answer = answer


class WallRefused(Failed):
    """The wall the `deny_*` words ask for cannot be launched (git already holds a read-walled file, a
    host no client sends), a reopen's `scope=` is wider than the session's, or its narrowing record does not read; nothing ran."""


# What `yi acp` says when it refuses a launch wall, a reopen's wider scope, or one that walls less.
WALL_REFUSALS = ("the launch wall:", "holds a launch narrowing")


class Busy(Failed):
    """A verb refused at a wait cap (`-32000`): a child verb's, or `queue()` past `QUEUE_CAP` (8)
    waiting prompts; the message names the cap and what frees a slot."""


class EntriesCut(Failed):
    """`events(since=)` met a live commit whose ancestry the replay frame capped: `kept` of `total`
    entries came, so it stops at `cursor`, the last entry it yielded; `events(since=cursor)` again
    replays the rest uncapped."""

    def __init__(self, notice, kept, total, cursor):
        super().__init__(notice)
        self.kept, self.total, self.cursor = kept, total, cursor


HOST_ERRORS = {-32000: Busy, -32001: NotYet, -32002: Failed}


class Tool:
    """A Python function the model may call, made by [tool]: still callable as the function."""

    def __init__(self, fn, name=None, timeout=None):
        self.fn, self.name = fn, name or fn.__name__
        if not TOOL_NAME.fullmatch(self.name):
            raise ValueError(f"@yi.tool: {self.name!r} is not 1 to 64 of A-Z a-z 0-9 _ -, which Yi refuses")
        self.hints, props, required, self.absent = _hints(fn), {}, [], []
        for p in inspect.signature(fn).parameters.values():
            if p.kind in (p.VAR_POSITIONAL, p.VAR_KEYWORD) or p.name not in self.hints:
                raise TypeError(f"@yi.tool: {self.name}'s parameter {p.name} needs a type hint and a name")
            props[p.name] = json_schema(self.hints[p.name])
            if p.default is p.empty:
                (required if _optional(self.hints[p.name]) is None else self.absent).append(p.name)
        self.declaration = {"name": self.name, "description": inspect.getdoc(fn) or "",
                            "inputSchema": {"type": "object", "properties": props, "required": required}}
        if timeout is not None:
            self.declaration["timeoutMs"] = round(timeout * 1000)

    def __call__(self, *args, **kwargs):
        return self.fn(*args, **kwargs)

    def invoke(self, args):
        """The function called with the model's arguments, each built as its hint; an omitted
        `X | None` with no default is None, and an undeclared argument refuses the call unrun."""
        declared = self.declaration["inputSchema"]["properties"]
        unknown = [k for k in args if k not in declared]
        if unknown:
            raise TypeError(f"{self.name} takes no argument {', '.join(unknown)}; it takes "
                            f"{', '.join(declared) or 'none'}, so the call was refused before it ran")
        return self.fn(**dict.fromkeys(self.absent) | {k: typed(self.hints[k], v) for k, v in args.items()})


def tool(fn=None, *, name=None, timeout=None):
    """`@yi.tool` or `@yi.tool(name=, timeout=)`: the name, the docstring as its description, and
    an input schema from the type hints; `timeout` is seconds Yi waits before failing the call."""
    return Tool(fn, name, timeout) if fn is not None else lambda fn: Tool(fn, name, timeout)


def tool_reply(rid, ok, value):
    """A `_yi/tool_call` reply: a str as is, else compact JSON; an exception as its type and message."""
    if ok and not isinstance(value, str):
        try:
            value = json.dumps(value, separators=(",", ":"))
        except (TypeError, ValueError) as error:
            ok, value = False, error
    text = value if ok else f"{type(value).__name__}: {value}".removesuffix(": ")
    result = {"content": [{"type": "text", "text": text}], **({} if ok else {"isError": True})}
    return json.dumps({"jsonrpc": "2.0", "id": rid, "result": result})


@dataclasses.dataclass(frozen=True)
class ToolCall:
    tool: str | None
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
class Stored:
    """One stored entry from `events(since=)`: `id` is the cursor that resumes after it, `entry`
    the generated `Entry` (an unread shape stays `Entry.Other`)."""
    id: str
    entry: object


# How many live entries an `events(since=)` feed holds unread before it closes.
FEED_CAP = 4096
KEPT = re.compile(r"kept (\d+) of (\d+)")


class Entries:
    """`events(since=)`'s feed: the resume's replay, then each live commit, every entry once. A
    commit read while the replay is still arriving waits for it, so nothing lands out of order."""

    def __init__(self, since, attached=False):
        self.replaying, self.replay, self.held, self.seen, self.out = True, [], [], set(), []
        # The resume's id, which its replay frames carry; on a daemon, frames for another client's are not this feed's.
        self.rid, self.attached, self.mine = None, attached, False
        self.cursor = None if since == 0 else str(since)
        # How many items at the front of `out` came from the replay; the rest are live.
        self.replayed, self.closed = 0, False

    def take(self, update, to=None):
        kind = update.get("sessionUpdate")
        if self.closed or update.get("childId") or kind not in ("_yi/replay", "_yi/committed"):
            return
        if kind == "_yi/replay":
            ours = to == self.rid if self.attached else to in (None, self.rid)
            self.mine = self.mine or (ours and to is not None)
            if self.replaying and ours:
                self.replay.extend(update.get("entries") or ())
            return
        rows = [*(update.get("ancestors") or ()), update.get("entry")]
        notice = update.get("ancestors_notice")
        total = KEPT.search(notice or "")
        cut = [(notice, len(rows) - 1, int(total[2]) if total else None)] if notice else []
        if self.replaying:
            self.held.extend(cut + rows)
        else:
            self.add(cut + rows)

    def settle(self):
        self.replaying = False
        self.add(self.replay + self.held)
        self.replay = self.held = None
        self.replayed = len(self.out)

    def add(self, rows):
        for row in rows:
            if isinstance(row, tuple):
                self.out.append(row)
            elif isinstance(row, dict) and row.get("id") is not None and row["id"] not in self.seen:
                self.seen.add(row["id"])
                self.out.append(Stored(row["id"], decode("Entry", row)))
        live = len(self.out) - self.replayed
        if not self.replaying and live > FEED_CAP:
            # Invariant: an unread feed holds at most FEED_CAP live entries, then closes with a notice.
            self.out[self.replayed:] = [(f"[…] kept 0 of {live} live entries: FEED_CAP ({FEED_CAP}) waited unread, "
                                         "so this feed closed; events(since=cut.cursor) replays them from the store",
                                         0, live)]
            self.closed = True

    def next(self):
        item = self.out.pop(0)
        self.replayed = max(0, self.replayed - 1)
        if isinstance(item, tuple):
            raise EntriesCut(item[0], item[1], item[2], self.cursor)
        self.cursor = item.id
        return item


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
class SessionInfo:
    """One row of a daemon's `session/list`: `state` is its last state update, `unseen` the
    transitions it made with no client attached."""
    id: str
    name: str | None
    cwd: str
    state: str | None
    attached: bool
    unseen: int
    pinned: bool


def roster(rows):
    """`list_subagents()` rows, in the kernel's `status()` words."""
    return tuple(dataclasses.replace(row, status=ROSTER.get(row.status, row.status)) for row in rows)


@dataclasses.dataclass(frozen=True)
class Answer:
    """`value` is the host-checked answer to a `schema=`, built as that type; `error` says why a
    turn failed, a schema miss included; `events_dropped` counts events lost mid-run; `leftovers`
    the session's children still running as the turn's run ended, as `list_subagents()` lists them;
    `check` how a `check=` loop ended ([CheckRelease]), None without one."""
    text: str
    final: str
    usage: object
    cost: float | None
    session: str
    denied: tuple = ()
    asked: tuple = ()
    value: object = None
    error: str | None = None
    events_dropped: int | None = None
    leftovers: tuple = ()
    check: object = None

    def __str__(self):
        return self.text

    def __bool__(self):
        return self.final == "stop"

    def require(self):
        """This answer when it stopped cleanly, else [Failed] naming how it ended."""
        if not self:
            raise Failed(f"the turn ended {self.final}" + (f": {self.error}" if self.error else ""), self)
        return self


def _optional(shape):
    """The X of `X | None`, else None."""
    args = typing.get_args(shape)
    if typing.get_origin(shape) in (typing.Union, types.UnionType) and type(None) in args and len(args) == 2:
        return next(a for a in args if a is not type(None))
    return None


SCALARS = {str: "string", int: "integer", float: "number", bool: "boolean"}


def _hints(shape):
    try:
        return typing.get_type_hints(shape)
    except Exception as error:
        raise TypeError(f"the annotations of {shape.__qualname__} do not resolve: {error}") from None


def _fields(shape):
    """The fields a constructor takes; an `init=False` field is neither asked for nor built."""
    return [f for f in dataclasses.fields(shape) if f.init]


def _defaulted(field):
    return field.default is not dataclasses.MISSING or field.default_factory is not dataclasses.MISSING


def _required(field, hint):
    return not _defaulted(field) and _optional(hint) is None


def json_schema(shape, seen=()):
    """The JSON schema `schema=` names, in the subset Yi checks (`type`, `properties`, `required`,
    `items`). `X | None` sends X's schema, since the subset has no union: absent is None, null refused."""
    if isinstance(shape, dict):
        return shape
    if _optional(shape) is not None:
        return json_schema(_optional(shape), seen)
    if dataclasses.is_dataclass(shape) and isinstance(shape, type):
        if shape in seen:
            raise TypeError(f"schema=: {shape.__qualname__} is a recursive dataclass, which a schema cannot describe")
        hints, fields = _hints(shape), _fields(shape)
        return {"type": "object", "properties": {f.name: json_schema(hints[f.name], (*seen, shape)) for f in fields},
                "required": [f.name for f in fields if _required(f, hints[f.name])]}
    origin, args = typing.get_origin(shape) or shape, typing.get_args(shape)
    if origin is list and len(args) <= 1:
        return {"type": "array", **({"items": json_schema(args[0], seen)} if args else {})}
    if origin is dict and (not args or args[0] is str):
        if args:
            json_schema(args[1], seen)
        return {"type": "object"}
    if args or origin not in SCALARS:
        raise TypeError(f"schema= takes a dataclass, list[...], dict[str, ...], str, int, float, bool, X | None or "
                        f"a JSON schema dict, not {shape!r}")
    return {"type": SCALARS[origin]}


def typed(shape, value):
    """A checked answer built as the type `schema=` named. Yi checks no map's values, so a value
    that is not the type raises TypeError, which ends the turn in error."""
    if isinstance(shape, dict):
        return value
    if _optional(shape) is not None:
        return None if value is None else typed(_optional(shape), value)
    if dataclasses.is_dataclass(shape) and isinstance(shape, type):
        if not isinstance(value, dict):
            raise TypeError(f"{shape.__qualname__} needs an object, not {value!r}")
        hints, made = _hints(shape), {}
        for f in _fields(shape):
            if f.name in value:
                made[f.name] = typed(hints[f.name], value[f.name])
            elif not _defaulted(f) and _optional(hints[f.name]) is not None:
                made[f.name] = None
        return shape(**made)
    origin, args = typing.get_origin(shape) or shape, typing.get_args(shape)
    if not isinstance(value, {list: list, dict: dict, float: (int, float)}.get(origin, origin)) or \
            (isinstance(value, bool) and origin is not bool):
        raise TypeError(f"{value!r} is not a {getattr(shape, '__name__', shape)}")
    if origin is list and args:
        return [typed(args[0], v) for v in value]
    if origin is dict and args:
        return {k: typed(args[1], v) for k, v in value.items()}
    return float(value) if origin is float else value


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


def _record(update):
    """The run's end record on an idle update, or None where the session offers none."""
    return (((update.get("_meta") or {}).get("yi") or {}).get("turn")) if _held_idle(update) else None


class TurnState:
    """One prompt's run. Its events begin at the `user_message` update carrying the message id
    the prompt's reply names, so a run the session started on its own, or one ahead of a queued
    prompt, is never taken for it; it ends at the record naming that id, or, on a session that
    offers no record, at the next idle."""

    def __init__(self, options, session, children=None, schema=None):
        self.options, self.session, self.children = options, session, {} if children is None else children
        self.check = None
        self.schema, self.sent_schema, self.record, self.shared_text = schema, None, None, None
        self.binary, self.ahead_cancelled, self.unqueue = None, False, False
        self.items, self.held, self.mine, self.done, self.stop, self.error = [], [], False, False, None, None
        self.calls, self.requested, self.denied, self.asked = {}, [], [], []
        self.text, self.prompt_id, self.msg_id, self.answer, self.run_end = "", None, None, None, None
        self.replied_to, self.queued, self.reply_at, self.shared_ends = False, False, 0, False
        self.usage, self.cost, self.unknown, self.gaps = [0, 0, 0, 0, 0], 0.0, False, 0
        self.child_cost, self.child_tokens = 0.0, 0

    def replied(self, result):
        """The prompt's reply: its message id marks where this turn's events begin."""
        self.msg_id, self.replied_to = result.get("messageId"), True
        self.queued, self.reply_at = bool(result.get("queuePlace")), len(self.held)
        if self.msg_id is None and result.get("queuePlace"):
            self.done, self.stop, self.error = True, "_yi/error", "queued behind another run, with no message id"
            return
        self.claim()

    def feed(self, update):
        if self.done:
            return
        if self.mine:
            self.take(update)
        else:
            self.held.append(update)
            self.claim()

    def claim(self):
        if not self.replied_to or self.done:
            return
        mark = [at for at, u in enumerate(self.held)
                if (u.get("sessionUpdate") == "user_message" and u.get("messageId") == self.msg_id)
                or self.msg_id in (_record(u) or {}).get("messageIds", ())]
        if self.msg_id is None:
            mark = [0]
        if mark:
            held, self.held, self.mine = self.held[mark[0]:], [], True
            for update in held:
                self.take(update)
            return
        dropped = [u for u in self.held if u.get("sessionUpdate") == "_yi/prompt_dropped"
                   and u.get("messageId") == self.msg_id]
        # Invariant: a run ahead's record is no drop; a cancel keeps a queued prompt, a close drops it.
        idles = [at for at, u in enumerate(self.held) if _held_idle(u)]
        cut = [at for at in idles if _record(self.held[at]) is None]
        if dropped or (cut and cut[-1] >= self.reply_at):
            # Invariant: a run that ends after the reply without taking the prompt has dropped it.
            self.done, self.stop, self.held = True, "dropped", []
        elif idles:
            if idles[-1] >= self.reply_at:
                self.ahead_cancelled = (_record(self.held[idles[-1]]) or {}).get("end") == "aborted"
            del self.held[:idles[-1] + 1]
            self.reply_at = max(0, self.reply_at - idles[-1] - 1)

    def take(self, update):
        kind = update.get("sessionUpdate")
        if self.done:
            return
        record = _record(update)
        if record is not None and self.msg_id is not None and self.msg_id not in record.get("messageIds", ()) \
                and not record.get("eventsDropped"):
            return
        if _held_idle(update):
            self.done, self.stop, self.record = True, update.get("stopReason") or "end_turn", record
            if record is None and self.shared_text is not None:
                self.stop, self.text = "shared", self.shared_text
        elif kind == "user_message" and self.shared_ends and update.get("messageId") != self.msg_id:
            # Invariant: with no record, another client's prompt in this run ends it at what came before.
            self.shared_text = self.text if self.shared_text is None else self.shared_text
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
                named = [o["label"] for o in args.get("options") or () if isinstance(o, dict) and o.get("recommended")]
                default = named[0] if len(named) == 1 else args.get("default")
                self.asked.append(Ask(args.get("question", ""), options, default, i))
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

    def call_of(self, params, consume=True):
        """(the asked call, why it cannot be judged or None). Only what the request itself names
        counts: an edit's subject, or this root's `PermissionRequested` event with the same title."""
        subject = (params.get("subject") or {}).get("toolCall") or {}
        diff = next((c for c in subject.get("content") or () if c.get("type") == "diff"), {})
        patch = (diff.get("patch") or {}).get("text")
        title = params.get("title", "")
        rules = tuple(o.get("name", "") for o in params.get("options") or () if o.get("kind") == "allow_always")
        child = (((params.get("_meta") or {}).get("yi") or {}).get("asker") or {}).get("childId")
        sid = subject.get("toolCallId")
        if child is not None:
            asked = ASKED.fullmatch(title)
            return ToolCall(asked[1] if asked else None, {}, sid or "", title, params.get("description", ""),
                            rules, child, patch), None
        named = [i for i, t in self.requested if t == title and (sid is None or i == sid)]
        if consume:
            self.requested = [(i, t) for i, t in self.requested if i not in named[:1]]
        cid = sid or (named[0] if len(named) == 1 else "")
        call = ToolCall("", {}, cid, title, params.get("description", ""), rules, child, patch)
        if cid not in self.calls or (sid is None and len(named) != 1):
            return call, "the ask names no call this session started, so it was refused without asking approve"
        tool, args = self.calls[cid]
        return dataclasses.replace(call, tool=tool, args=args), None

    def end(self, final=None):
        record, value, why, unbuilt = self.record or {}, None, self.error, None
        if record:
            self.run_end = record.get("end", self.run_end)
            said, miss = record.get("message"), record.get("answerError")
            why = (miss if said and miss and miss.startswith(said) else ": ".join(filter(None, (said, miss)))) or why
            if "answer" in record and self.schema is not None:
                try:
                    value = typed(self.schema, record["answer"])
                except Exception as error:
                    unbuilt = f"the checked answer did not build as {self.schema!r}: {error}"
        stop = self.stop or "end_turn"
        if final is None and stop in ("dropped", "shared"):
            final = stop
        if final is None and record.get("kind") in ("quota", "lease_spent"):
            final = record["kind"]
        if final is None:
            if self.run_end in RUN_ENDS:
                final = RUN_ENDS[self.run_end]
            elif self.run_end not in (None, "stop") or stop not in ("end_turn", "cancelled", "max_tokens"):
                final = "error"
            elif stop != "end_turn":
                final = {"cancelled": "cancelled", "max_tokens": "length"}[stop]
            elif record.get("kind") not in (None, "stop", "no_answer"):
                final = record["kind"]
            elif self.error:
                final = "error"
        if final is None and self.asked:
            final = "asked"
        if final is None and self.denied:
            final = "denied"
        if final is None:
            final = "stop" if self.text.strip() else "no_answer"
        if unbuilt is not None:
            final, why = "error", unbuilt
        elif self.schema is not None and not record and final in ("stop", "no_answer"):
            # Invariant: a schema the binary ignored never reads as success.
            final, why = "error", (f"this yi ({self.binary or 'version unknown'}) did not answer the schema: "
                                   "its run ended with no turn record")
        if "usage" in record:
            usage = decode("Usage", record["usage"])
            cost = None if usage.unknown else float(getattr(usage.cost, "total", 0) or 0)
        else:
            i, o, r, w, t = self.usage
            cost = None if self.unknown else float(self.cost + self.child_cost)
            usage = _wire.Usage(input=i, output=o, cache_read=r, cache_write=w, total_tokens=t + self.child_tokens,
                                cost=_wire.Cost(total=cost), unknown=self.unknown or None)
        check = decode("CheckLine", record.get("check"))
        if check is not None and check.kind != "green" and final == "stop":
            final, why = "check_red", f"the check released {check.kind}: {check.evidence}"
        elif self.check and check is None and final in ("stop", "no_answer"):
            # Invariant: a check the binary ignored never reads as green.
            final, why = "error", (f"this yi ({self.binary or 'version unknown'}) did not run the check: its "
                                   "turn record carries no check result, so it is too old for check=")
        self.answer = Answer(self.text, final, usage, cost, self.session, tuple(self.denied), tuple(self.asked),
                             value, why if final != "stop" else None, record.get("eventsDropped"),
                             roster(decode("Vec<HostSubagent>", record.get("leftovers") or [])), check)
        return self.answer


def verdict(choice):
    """The ACP option id for what a callback returned; anything but an allow is a refusal."""
    if choice is True or (isinstance(choice, str) and choice == ALLOW):
        return "allow_once"
    if isinstance(choice, str) and choice == ALWAYS:
        return "allow_always"
    return "reject_once"


def check(options, attached):
    for word, value in options.items():
        kid = f"; a child takes it: Session.run(prompt, {word}=...)" if word in _wire.RLM_RUN_KWARGS else ""
        if word in NOT_YET:
            raise NotYet(f"{word}=: {NOT_YET[word]}{kid if 'Session.run' not in NOT_YET[word] else ''}")
        if word not in WORDS:
            raise TypeError(f"unknown option {word}={kid}")
        if attached and word in ATTACHED_NOT_YET and value:
            raise NotYet(f"{word}=: {ATTACHED_NOT_YET[word]}")
    isolation = options.get("isolation")
    if isolation is not None and not isinstance(isolation, str):
        raise TypeError(f"isolation= takes \"none\", \"worktree\" or \"container:<image>\", not {isolation!r}")
    if isolation not in (None, "none", "worktree") and not isolation.startswith("container:"):
        raise ValueError(f"isolation= takes \"none\", \"worktree\" or \"container:<image>\", not {isolation!r}")
    if attached and isolation and isolation.startswith("container:"):
        raise NotYet(f"isolation={isolation}: a daemon session takes no container; open a private session for it")
    if attached and hasattr(options.get("model"), "flags"):
        raise NotYet("model=: a cassette is a launch flag, and `yi serve` refuses `--faux`; name a model id")
    for word in (*NARROWING, "allow"):
        many(word, options.get(word))
    tokens = options.get("tokens")
    if tokens is not None and (type(tokens) is not int or tokens < 1):
        raise ValueError(f"tokens= takes a whole number of tokens, 1 or more; got {tokens!r}")
    name = options.get("name")
    if name is not None and (not isinstance(name, str) or not name):
        raise ValueError(f"name= takes a non-empty str; got {name!r}")
    secs = options.get("deadline_s")
    if secs is not None and not (isinstance(secs, (int, float)) and 1 <= secs < float("inf")):
        raise ValueError(f"deadline_s= takes a number of seconds, 1 or more; got {secs!r}")
    approve = options.get("approve", "auto")
    if not callable(approve) and approve not in MODES and not (attached and approve is None):
        raise ValueError(f"approve= takes auto, ask, yolo or a callable, not {approve!r}")
    for lent in options.get("tools") or ():
        if not isinstance(lent, Tool):
            raise TypeError(f"tools= takes functions made with @yi.tool, not {lent!r}")
    if attached and approve == "ask":
        raise ValueError("approve=\"ask\" with no function on a daemon session: every ask of this program's run "
                         "would wait for an answer nobody gives; pass a function")


def checks(check):
    """`check=` as the commands it names: one command, or a list of them, each rerun until green."""
    given = [] if check is None else [check] if isinstance(check, str) else check
    if not isinstance(given, (list, tuple)) or not all(isinstance(c, str) for c in given):
        raise TypeError(f"check= takes a command or a list of them, not {check!r}")
    if any(not c.strip() for c in given):
        raise ValueError("check=: a command is empty")
    return list(given)


def many(word, value):
    """One path or glob, or a list of them, as the flag's repeated values."""
    given = [] if value is None else [value] if isinstance(value, (str, os.PathLike)) else value
    if not isinstance(given, (list, tuple)) or not all(isinstance(v, (str, os.PathLike)) for v in given):
        raise TypeError(f"{word}= takes a str or a list of them, not {value!r}")
    return [os.fspath(v) for v in given]


def argv(binary, options):
    """`yi acp`'s launch flags: one process per root session, so launch flags are per session."""
    args, model = [binary, "acp"], options.get("model")
    if model is not None:
        args += model.flags() if hasattr(model, "flags") else ["--model", str(model)]
    if options.get("thinking") is not None:
        args += ["--thinking", str(options["thinking"])]
    if options.get("here"):
        args.append("--here")
    if options.get("isolation") is not None:
        args += ["--isolation", options["isolation"]]
    if options.get("cwd") is not None:
        args += ["--cwd", os.fspath(options["cwd"])]
    if options.get("system"):
        args += ["--system", options["system"]]
    if options.get("session_dir") is not None:
        args += ["--session-dir", os.fspath(options["session_dir"])]
    if options.get("deadline_s") is not None:
        args += ["--deadline", str(int(options["deadline_s"]))]
    if options.get("unattended"):
        args.append("--headless")
    for word, flag in (*NARROWING.items(), ("allow", "--allow")):
        for value in many(word, options.get(word)):
            args += [flag, value]
    if options.get("name") is not None:
        args += ["--name", options["name"]]
    if options.get("tokens") is not None:
        args += ["--tokens", str(options["tokens"])]
    approve = options.get("approve", "auto")
    args.append(MODES.get(approve, "--confirm") if not callable(approve) else "--confirm")
    return args


def _ms(timeout):
    """Seconds as the host's milliseconds; a negative or non-numeric timeout is refused, not replaced."""
    if not isinstance(timeout, (int, float)) or not 0 <= timeout < float("inf"):
        raise ValueError(f"timeout must be a number of seconds, 0 or more; got {timeout!r}")
    return int(timeout * 1000)


def _selector(target, field):
    """A child or a job named by string, or by the object a verb returned for it."""
    if isinstance(target, str):
        if not target.strip():
            raise ValueError("target must not be empty")
        return target.strip()
    if getattr(target, field, None) is None:
        raise TypeError(f"target must be a name or a child a verb returned, got {type(target).__name__}")
    return getattr(target, field)


def _mail(target, message, **options):
    if not isinstance(message, str) or not message:
        raise ValueError("message must be a non-empty str")
    selector = target if isinstance(target, str) else getattr(target, "session_name", None) or target.name
    return {"target": selector, "message": message, **{k: v for k, v in options.items() if v is not None}}


class Received(tuple):
    """`receive`'s envelopes in send order (empty when `timeout_ms` passed), with the host's clamp."""

    def __new__(cls, envelopes, timeout_ms, clamped):
        made = super().__new__(cls, envelopes or ())
        made.timeout_ms, made.clamped = timeout_ms, clamped
        return made


class Core:
    """One root session over one stream: a private `yi acp` child, or a connection to `yi serve`
    (`attached`), where other clients share the session and its asks."""

    records = True

    def __init__(self, options, attached=False):
        check(options, attached)
        self.options, self.attached, self.sid, self.turn = options, attached, None, None
        self.dead, self.closing, self.tailing, self.created = False, False, False, False
        # `queue()`'s turns in the order sent, each its own run after the ones ahead; `events(since=)`'s feed.
        self.queued, self.feeds = [], []
        self.replies, self.forget, self.serial, self.children, self.info = {}, set(), 0, {}, {}
        # The `_yi/host` requests in flight: an ask about a command one carries names its id.
        self.hosting = set()
        # The token of each cell this program sent with `_yi/kernel_execute`, which its ask carries,
        # by request id until the reply names the cell, then by call id until the cell ends.
        self.cells, self.cell_calls = {}, {}
        cwd = options.get("cwd") or (None if attached else os.getcwd())
        self.cwd = cwd and os.path.abspath(os.fspath(cwd))
        # Every run on the session, any client's: `events()` and `pending()` read it.
        self.watch = TurnState(options, None)
        self.watch.mine = True

    def send(self, method, params, forget=False):
        self.serial += 1
        rid = f"sdk{self.serial}"
        if forget:
            self.forget.add(rid)
        if method == "_yi/kernel_execute":
            params = {**params, "token": params.get("token") or uuid.uuid4().hex}
            self.cells[rid] = params["token"]
        frame = {"jsonrpc": "2.0", "method": method, "params": params, "id": rid}
        self.dead = self.dead or not (yield ("send", json.dumps(frame)))
        return rid

    def reply(self, rid, result):
        self.dead = self.dead or not (yield ("send", json.dumps({"jsonrpc": "2.0", "id": rid, "result": result})))

    def call(self, method, params):
        rid = yield from self.send(method, params)
        return (yield from self.answer(method, rid))

    def answer(self, method, rid):
        if method == "_yi/host":
            self.hosting.add(rid)
        try:
            while rid not in self.replies and not self.dead:
                yield from self.pump()
        finally:
            self.hosting.discard(rid)
        frame = self.replies.pop(rid, None)
        if frame is None or "error" in frame:
            why = (frame or {}).get("error", DROPPED if self.attached else "yi acp closed its stream")
            if method == "_yi/host" and isinstance(why, dict):
                raise HOST_ERRORS.get(why.get("code"), Failed)(why.get("message"))
            raise Failed(f"{method}: {why.get('message', why) if isinstance(why, dict) else why}")
        return frame.get("result") or {}

    def host(self, verb, payload, kind, field=None):
        """One child verb over `_yi/host`, its reply (or the reply's `field`) as the generated `kind`."""
        reply = yield from self.call("_yi/host", {"sessionId": self.sid, "verb": verb, "payload": payload})
        return decode(kind, reply if field is None else reply.get(field))

    def child_run(self, prompt, kwargs):
        unknown = sorted(set(kwargs) - set(_wire.RLM_RUN_KWARGS))
        if unknown:
            raise TypeError(f"Session.run() starts a child and got {', '.join(unknown)}; rlm.run takes "
                            f"{', '.join(_wire.RLM_RUN_KWARGS)} (a root's turn is yi.run or Session.start)")
        if "schema" in kwargs:
            kwargs = {**kwargs, "schema": json_schema(kwargs["schema"])}
        return (yield from self.host("rlm.run", {"prompt": prompt, "kwargs": kwargs}, "HostSpawnReply"))

    def wait(self, timeout, cursor):
        payload = {"timeout_ms": _ms(timeout), **({} if cursor is None else {"cursor": cursor})}
        return (yield from self.host("rlm.wait", payload, "HostWaitReply"))

    def result(self, target, schema, timeout):
        """The kernel's `rlm.result`: with `timeout`, a running child is waited for on a cursor of
        this call's own; a schema class builds `json` as that type."""
        payload = {"target": getattr(target, "rlm_child_id", target)}
        if schema is not None:
            payload["schema"] = json_schema(schema)
        deadline, cursor = time.monotonic() + (timeout or 0), 0
        while True:
            try:
                reply = yield from self.host("rlm.result", payload, "HostResultReply")
                break
            except Failed as running:
                left = deadline - time.monotonic()
                if timeout is None or "still running" not in str(running):
                    raise
                if left <= 0:
                    raise TimeoutError(f"child {payload['target']} did not finish within {timeout}s") from None
                try:
                    cursor = (yield from self.wait(min(left, 300), cursor)).cursor
                except Failed as why:
                    raise Failed(f"{running}; {why}") from None
        if schema is None or isinstance(schema, dict):
            return reply
        return dataclasses.replace(reply, json=typed(schema, reply.json))

    def status(self, name):
        members = yield from self.host("rlm.status", {} if name is None else {"name": name},
                                   "Vec<HostMember>", "members")
        if name is None:
            return members
        named = [m for m in members if m.name == name] or [m for m in members if str(m.name).endswith(f"/{name}")]
        if len(named) == 1:
            return named[0]
        known = ", ".join(repr(m.name) for m in (yield from self.status(None)))
        raise Failed(f"no one child named {name!r}; the children are: {known or 'none'}")

    def list_subagents(self):
        rows = yield from self.host("rlm.list_subagents", {}, "Vec<HostSubagent>", "subagents")
        return roster(rows)

    def interrupt(self, target):
        payload = {"target": getattr(target, "rlm_child_id", target)}
        return (yield from self.host("rlm.interrupt", payload, "HostInterruptReply"))

    def delete_subagent(self, target):
        payload = {"target": _selector(target, "rlm_child_id")}
        row = yield from self.host("rlm.delete_subagent", payload, "HostSubagent", "subagent")
        return dataclasses.replace(row, status=ROSTER.get(row.status, row.status))

    def merge_worktree(self, target, check):
        payload = {"target": _selector(target, "rlm_child_id"), **({} if check is None else {"check": check})}
        return (yield from self.host("rlm.merge_worktree", payload, "HostWorktreeMerge"))

    def discard_worktree(self, target, force):
        payload = {"target": _selector(target, "rlm_child_id"), "force": bool(force)}
        return (yield from self.host("rlm.discard_worktree", payload, "HostWorktreeDiscard"))

    def revoke(self, target, grace_s, reason):
        payload = {"target": _selector(target, "rlm_child_id"), "grace_ms": int(grace_s * 1000), "reason": reason}
        return (yield from self.host("rlm.revoke", payload, "HostRevokeReply"))

    def extend(self, target, by_s):
        payload = {"target": _selector(target, "rlm_child_id"), "by_ms": int(by_s * 1000)}
        return (yield from self.host("rlm.extend", payload, "HostExtendReply"))

    def find_models(self, query, limit):
        """The kernel's `find_models`: the host's cut row, when it held matches back, is printed."""
        for name, value, kind in (("query", query, str), ("limit", limit, int)):
            if not isinstance(value, kind) or isinstance(value, bool):
                raise TypeError(f"{name} must be {kind.__name__}, got {type(value).__name__}")
        reply = yield from self.call("_yi/host", {"sessionId": self.sid, "verb": "rlm.find_models",
                                                  "payload": {"query": query, "limit": limit}})
        if reply.get("cut"):
            print(reply["cut"])
        return decode("Vec<HostModel>", reply.get("models"))

    def service(self, name, brief, restart, kwargs):
        if not isinstance(restart, int) or isinstance(restart, bool) or restart < 0:
            raise ValueError("restart is how many respawns are allowed in ten minutes: 0 or more")
        unknown = sorted(set(kwargs) - (set(_wire.RLM_RUN_KWARGS) - {"name", "isolation"}))
        if unknown:
            raise TypeError(f"Session.service() got {', '.join(unknown)}; a service takes rlm.run's keywords "
                            "less name and isolation")
        if "schema" in kwargs:
            kwargs = {**kwargs, "schema": json_schema(kwargs["schema"])}
        payload = {"name": name, "prompt": brief, "restart": restart, "kwargs": kwargs}
        return (yield from self.host("rlm.service", payload, "HostSpawnReply"))

    def mail(self, target, message, followup, options):
        payload = _mail(target, message, followup=bool(followup), **options)
        return (yield from self.host("agent_message.send", payload, "HostReceipts"))

    def request(self, target, message, timeout):
        payload = _mail(target, message, timeout_ms=_ms(timeout))
        return (yield from self.host("agent_message.request", payload, "HostRequestReply"))

    def receive(self, timeout):
        reply = yield from self.host("rlm.receive", {"timeout_ms": _ms(timeout)}, "HostReceiveReply")
        return Received(reply.envelopes, reply.timeout_ms, reply.clamped)

    def list_agents(self):
        return (yield from self.host("agent_message.list_agents", {}, "Vec<HostAgent>", "agents"))

    def tree(self, verb, name, fields, kind, field=None):
        """One `tree.*` verb on the tree `name`; an unset field is not sent, as the kernel's `Tree` does."""
        payload = {"tree": name, **{key: value for key, value in fields.items() if value is not None}}
        return (yield from self.host(f"tree.{verb}", payload, kind, field))

    def tree_fork(self, name, new, at, carry):
        fields = {"from": name, "name": new, "at": at, "carry": carry}
        payload = {key: value for key, value in fields.items() if value is not None}
        return (yield from self.host("tree.fork", payload, "HostTreeFork"))

    def memory(self, verb, fields, kind):
        payload = {key: value for key, value in fields.items() if value is not None}
        return (yield from self.host(f"memory.{verb}", payload, kind))

    def job(self, verb, job, kind, field, **fields):
        """One watch or heartbeat verb on one of this session's jobs, by id or the `Job` a read returned."""
        payload = {"id": _selector(job, "id"), **fields}
        return (yield from self.host(verb, payload, kind, field))

    def arm_watch(self, probe, options):
        """The kernel's `rlm.watch`: a duration is seconds or a string such as `"90s"`."""
        if not isinstance(probe, str) or not probe.strip():
            raise ValueError("probe must be a non-empty command string")
        payload = {"probe": probe}
        for key in ("every", "timeout", "stall"):
            value = options.get(key)
            if value is not None:
                payload.update({key: value} if isinstance(value, str) else {f"{key}Ms": _ms(value)})
        for key, wire in (("success", "success"), ("fail", "fail"), ("fail_probe", "failProbe"),
                          ("progress", "progress"), ("label", "label"),
                          ("delivery_mode", "deliveryMode")):
            if options.get(key) is not None:
                payload[wire] = options[key]
        return (yield from self.host("rlm_watch.create", payload, "Job", "watcher"))

    def subscribe(self, address, create, options):
        """The kernel's `rlm.subscribe`: `create` is `{label, note}`; a client's subscription carries
        no `intent`, which only the person's own words set."""
        if not isinstance(create, dict) or not isinstance(create.get("label"), str):
            raise TypeError("create must be a dict with a label")
        payload = {"address": address, "label": create["label"], "prompt": create.get("note") or create["label"]}
        for key in ("filter", "batch"):
            if options.get(key) is not None:
                payload[key] = options[key]
        for key, wire in (("window", "windowMs"), ("min_interval", "minIntervalMs")):
            if options.get(key) is not None:
                payload[wire] = _ms(options[key])
        retention = options.get("retention")
        if retention is not None:
            kept = {"count": retention.get("count"),
                    "ageMs": _ms(retention["age"]) if retention.get("age") is not None else None}
            payload["retention"] = {key: value for key, value in kept.items() if value is not None}
        return (yield from self.host("rlm_heartbeat.create", payload, "HostHeartbeat"))

    def heartbeat(self, command):
        """`/heartbeat`'s grammar over `_yi/heartbeat`: a schedule and instruction to set one,
        or `status`, `pause`, `resume`, `clear` or `halt`; an empty command asks for status, as the
        host reads it; the reply is the confirmation text."""
        if not isinstance(command, str):
            raise TypeError(f"command= takes a str; got {command!r}")
        reply = yield from self.call("_yi/heartbeat", {"sessionId": self.sid, "command": command})
        return reply.get("text") or ""

    def tree_check(self, name, cmd, wait_s):
        """`Tree.check`: with no `cmd`, the project's configured gate is the command asked about."""
        payload = {key: value for key, value in {"tree": name, "cmd": cmd, "wait_s": wait_s}.items() if value is not None}
        return (yield from self.host("tree.check", payload, "HostTreeCheck"))

    def goal_create(self, objective, token_budget, check, check_timeout_ms):
        payload = {"objective": objective, "token_budget": token_budget, "check": check,
                   "check_timeout_ms": check_timeout_ms}
        payload = {key: value for key, value in payload.items() if value is not None}
        return (yield from self.host("goal.create", payload, "Goal"))

    def goal_update(self, status):
        return (yield from self.host("goal.update", {"status": status}, "Goal"))

    def hosted(self, params):
        """The ask one of this program's `_yi/host` requests in flight brought, as a `bash` call, or
        one of its `_yi/kernel_execute` cells brought, as an `ipython` call; else None. Yi names the
        request as `_yi/host:<id>` and puts the command in the patch; a cell's ask carries the token
        this program sent it with as `_meta.yi.cell` and its code in the patch."""
        subject = (params.get("subject") or {}).get("toolCall") or {}
        diff = next((c for c in subject.get("content") or () if c.get("type") == "diff"), {})
        patch = (diff.get("patch") or {}).get("text")
        asker = str(subject.get("toolCallId") or "")
        rules = tuple(o.get("name", "") for o in params.get("options") or () if o.get("kind") == "allow_always")
        said = (params.get("title", ""), params.get("description", ""), rules, None, patch)
        if patch is not None and asker.startswith("_yi/host:") and asker[len("_yi/host:"):] in self.hosting:
            return ToolCall("bash", {"command": patch}, "", *said)
        cell = ((params.get("_meta") or {}).get("yi") or {}).get("cell")
        if cell is not None and cell in (*self.cells.values(), *self.cell_calls.values()):
            return ToolCall("ipython", {"code": patch or ""}, asker, *said)
        return None

    def plan_op(self, op, args, plan, request_id, expected_revision, artifacts=None):
        """The kernel's `plan_op`: a minted `request_id` unless one is given; `artifacts` are the
        `{media_type, text}` blobs the op's args name by digest."""
        payload = {"request_id": request_id or str(uuid.uuid4()), "plan": plan,
                   "expected_revision": expected_revision, "op": op, "args": args, "artifacts": artifacts}
        payload = {key: value for key, value in payload.items() if value is not None}
        return (yield from self.host("plan.op", payload, "HostPlanReply"))

    def lend(self, rid, params):
        """A `_yi/tool_call`: the pipe runs the lent function off the reader and sends its reply."""
        lent = {t.name: t for t in self.options.get("tools") or ()}.get(params.get("name"))
        args = params.get("arguments") if isinstance(params.get("arguments"), dict) else {}
        if lent is None:
            yield ("send", tool_reply(rid, False, LookupError(f"this program lends no tool {params.get('name')!r}")))
        else:
            yield ("lend", lent, args, lambda ok, value: tool_reply(rid, ok, value))

    def pump(self):
        frame = yield ("read",)
        if frame is None:
            self.dead = True
            self.cells.clear()
            self.cell_calls.clear()
            return
        if not isinstance(frame, dict):
            return
        method, rid = frame.get("method"), frame.get("id")
        turns = [t for t in (self.turn, *self.queued) if t is not None]
        turn = next((t for t in turns if rid is not None and rid == t.prompt_id), None)
        if method is None and rid is not None:
            if rid in self.forget:
                self.forget.discard(rid)
            elif turn:
                if "error" in frame:
                    turn.done, turn.stop = True, "_yi/error"
                    turn.error = (frame.get("error") or {}).get("message") or turn.error
                else:
                    turn.replied(frame.get("result") or {})
            else:
                call, token = (frame.get("result") or {}).get("callId"), self.cells.pop(rid, None)
                if call is not None and token is not None:
                    self.cell_calls[call] = token
                self.replies[rid] = frame
        elif method == "session/request_permission" and rid is not None:
            yield from self.permission(rid, frame.get("params") or {})
        elif method == "_yi/tool_call" and rid is not None:
            yield from self.lend(rid, frame.get("params") or {})
        elif rid is not None and not self.attached:
            yield ("send", json.dumps({"jsonrpc": "2.0", "id": rid,
                                       "error": {"code": -32601, "message": f"{method}: not served by yi-sdk"}}))
        elif method == "session/update" and (frame.get("params") or {}).get("sessionId") == self.sid:
            update = frame["params"].get("update") or {}
            if update.get("sessionUpdate") == "tool_call_update" and update.get("status") in ("completed", "failed", "cancelled"):
                self.cell_calls.pop(update.get("toolCallId"), None)
            for turn in turns:
                turn.feed(update)
            to = ((frame["params"].get("_meta") or {}).get("yi") or {}).get("replayTo")
            for feed in self.feeds:
                feed.take(update, to)
            self.watch.take(update)
            self.watch.done = False
            if not self.tailing:
                self.watch.items.clear()

    def permission(self, rid, params):
        """Fail closed: with no callable, every ask is refused and recorded, and so is an ask the
        request does not tie to a call this session started. A callback that raises refuses too.
        Attached, only an ask from this program's own running turn is its to answer; the rest,
        the person's, a child's or one held from before, get nothing, and so does a None."""
        hosted = self.hosted(params)
        if hosted is not None:
            yield from self.host_ask(rid, hosted)
            return
        turn = self.running() if self.attached else self.running() or TurnState(self.options, self.sid, self.children)
        # Incident: Yi writes a prompt's reply after submitting its run, so the run's ask can come first;
        # an unqueued prompt's run is the one asking, so read on until its first update.
        while (turn is not None and turn.prompt_id is not None and not turn.mine and not turn.done and not self.dead
               and turn.answer is None and not (turn.replied_to and turn.queued)):
            yield from self.pump()
        own = turn is not None and turn.mine and not turn.done and turn.answer is None and not self.closing
        if self.attached and not own:
            return
        subject = (params.get("subject") or {}).get("toolCall")
        is_child = (((params.get("_meta") or {}).get("yi") or {}).get("asker") or {}).get("childId")
        # Invariant: Yi emits PermissionRequested around the ask; through the daemon it can land after it.
        while not ((subject and subject.get("toolCallId") in turn.calls) or is_child or not turn.mine or self.dead
                   or turn.done or turn.answer is not None or any(t == params.get("title") for _, t in turn.requested)):
            yield from self.pump()
        call, why = turn.call_of(params)
        if self.attached and why is not None:
            return
        approve, raised = self.options.get("approve", None if self.attached else "auto"), None
        if why is not None:
            option, reason = "reject_once", why
        elif self.closing:
            option, reason = "reject_once", "the session was closing, so the ask was refused"
        elif callable(approve):
            ok, choice = yield ("call", approve, call)
            raised = None if ok else choice
            if self.attached and (raised is not None or choice is None):
                if raised is not None:
                    raise raised
                return
            option = "reject_once" if raised else verdict(choice)
            reason = f"the approve callback raised {type(raised).__name__}" if raised else "the approve callback refused it"
        else:
            option, reason = "reject_once", "no approve callback was given, so the ask was refused"
        if option == "reject_once":
            turn.denied.append(Denied(call, reason))
        yield from self.reply(rid, {"outcome": {"outcome": "selected", "optionId": option}})
        if raised is not None:
            raise raised

    def host_ask(self, rid, call):
        """An ask about a command this program's `_yi/host` request carries, or about a cell it sent,
        goes to `approve` as a `bash` or `ipython` call; with no callable it is refused."""
        approve = self.options.get("approve", None if self.attached else "auto")
        option, raised = "reject_once", None
        if callable(approve) and not self.closing:
            ok, choice = yield ("call", approve, call)
            option, raised = ("reject_once", choice) if not ok else (verdict(choice), None)
        yield from self.reply(rid, {"outcome": {"outcome": "selected", "optionId": option}})
        if raised is not None:
            raise raised

    def hello(self):
        init = yield from self.call("initialize", {"protocolVersion": 2, "info": {"name": "yi-sdk", "version": VERSION}})
        if init.get("protocolVersion") != 2:
            raise Failed(f"yi acp speaks ACP protocol version {init.get('protocolVersion')!r}; yi-sdk speaks 2")
        self.info = init.get("info") or {}

    def listed(self):
        return (yield from self.call("session/list", {})).get("sessions") or []

    def listing(self):
        """A daemon's sessions: live ones and those its ledger remembers."""
        rows = yield from self.listed()
        meta = lambda row: (row.get("_meta") or {}).get("yi") or {}
        return [SessionInfo(r.get("sessionId", ""), r.get("title"), r.get("cwd", ""), meta(r).get("lastState"),
                            bool(meta(r).get("attached")), meta(r).get("unseen") or 0,
                            meta(r).get("pinnedMs") is not None) for r in rows]

    def meta(self, launch=None):
        """The standing opt-in to each run's end record, and the tools this program lends, on every open."""
        lent = [t.declaration for t in self.options.get("tools") or ()]
        yi = {**({"turns": True} if self.records else {}), **({"tools": lent} if lent else {}),
              **({"launch": launch} if launch else {})}
        return {"_meta": {"yi": yi}} if yi else {}

    def launch(self):
        """A daemon session's launch words as `session/new` carries them: each only for that session."""
        words = {}
        for word, wire in LAUNCH.items():
            value = self.options.get(word)
            if word in (*NARROWING, "allow"):
                value = many(word, value) or None
            elif word == "deadline_s" and value is not None:
                value = int(value)
            if value not in (None, False, ""):
                words[wire] = value
        return words

    def open(self, sid=None, last=False):
        if self.options.get("name") is not None and (sid is not None or last):
            raise ValueError("name= names a new session; a session reopened by id, name or last=True keeps its own")
        named = sid is not None and not SESSION_ID.fullmatch(str(sid))
        sid = sid if named or sid is None else str(sid).lower()
        if self.attached and sid is not None:
            if self.cwd:
                raise ValueError("cwd= names where a new session opens; a session joined by id keeps its own")
            if isinstance(self.options.get("approve"), str):
                raise NotYet(JOINED_NOT_YET["mode"])
            for word in ("model", "thinking"):
                if self.options.get(word) is not None:
                    raise NotYet(JOINED_NOT_YET[word])
        yield from self.hello()
        if named:
            rows = yield from self.listing()
            found = [row.id for row in rows if row.name == sid]
            if len(found) != 1:
                listed = [f"{row.id} {row.name!r}" for row in rows if len(found) == 0 or row.id in found]
                cut = [f"[… {NAMES_SHOWN} of {len(listed)} sessions shown (NAMES_SHOWN, {NAMES_SHOWN}); `yi sessions` "
                       "in that directory, or `Daemon.sessions()`, lists every one]"] if len(listed) > NAMES_SHOWN else []
                raise Failed(f"{len(found)} listed sessions are named {sid!r}; open one by id: "
                             + "; ".join(listed[:NAMES_SHOWN] + cut))
            sid = found[0]
        if self.attached:
            yield from self.join(sid)
            return self.sid
        if last:
            listed = yield from self.listed()
            if not listed:
                raise Failed(f"no stored session in {self.cwd}")
            sid = max(listed, key=lambda s: ((s.get("_meta") or {}).get("yi") or {}).get("createdAt") or 0)["sessionId"]
        if sid:
            yield from self.call("session/resume", {"sessionId": sid, "cwd": self.cwd, **self.meta()})
            self.sid = sid
        else:
            self.sid = (yield from self.call("session/new", {"cwd": self.cwd, "mcpServers": [], **self.meta()}))["sessionId"]
        return self.sid

    def join(self, sid):
        """Resume names the session alone, so the daemon routes it to the worker that holds it. A
        session this connection creates takes the words given; they outlast `close()`."""
        if sid:
            yield from self.call("session/resume", {"sessionId": sid, **self.meta()})
            self.sid = sid
            return
        launch = self.launch()
        try:
            new = yield from self.call("session/new", {"cwd": self.cwd or os.getcwd(), "mcpServers": [],
                                                       **self.meta(launch)})
        except Failed as refused:
            raise (WallRefused if any(mark in str(refused) for mark in WALL_REFUSALS) else Failed)(str(refused))
        self.sid, self.created = new["sessionId"], True
        # Invariant: a daemon that ignored the launch words never hands back a session run wider than asked.
        if launch and not ((new.get("_meta") or {}).get("yi") or {}).get("launched"):
            words = ", ".join(w for w in LAUNCH if LAUNCH[w] in launch)
            said = (f"{words}: this yi ({self.info.get('version') or 'version unknown'}) opened session {self.sid} "
                    "without them: it ignores `_meta.yi.launch` and is too old for these words on a daemon session")
            try:
                yield from self.call("session/delete", {"sessionId": self.sid})
            except Failed as kept:
                # Invariant: never "deleted" for a session still on disk; it holds no prompt, so no title
                # finds it by name, and a daemon client's `last=True` opens a new session, not it.
                raise Failed(f"{said}; deleting it failed ({kept}), so it still exists WITHOUT the words: remove "
                             f"it with `yi sessions rm {self.sid}` run in {self.cwd or os.getcwd()} against the "
                             "daemon's session directory, or `session/delete` it from another client") from None
            raise Failed(f"{said}; the session was deleted")
        approve = self.options.get("approve")
        for config, value in (("mode", "ask" if callable(approve) else approve),
                              ("model", self.options.get("model")), ("thought_level", self.options.get("thinking"))):
            if value is not None:
                params = {"sessionId": self.sid, "configId": config, "type": "id", "value": str(value)}
                yield from self.call("session/set_config_option", params)

    def tail(self):
        """The next event of any run on the session, or None once the stream closed."""
        while not self.watch.items:
            if self.dead:
                if self.attached:
                    raise Failed(DROPPED)
                return None
            yield from self.pump()
        return self.watch.items.pop(0)

    def pending(self):
        """The asks no client has answered; a private session answers each as it comes, so has none."""
        if not self.attached:
            return ()
        rows = (yield from self.call("_yi/pending", {"sessionId": self.sid})).get("requests") or []
        return tuple(self.watch.call_of(row, consume=False)[0] for row in rows)

    def running(self):
        """The turn whose run is in flight or next: the first not yet ended, in the order sent."""
        turns = [t for t in (self.turn, *self.queued) if t is not None]
        return next((t for t in turns if not t.done), self.turn)

    def start(self, text, schema=None, check=None):
        sent, commands = None if schema is None else json_schema(schema), checks(check)
        if commands and self.attached:
            raise NotYet(CHECK_ATTACHED)
        for ahead in (self.turn, *self.queued):
            if ahead and ahead.answer is None:
                yield from self.finish(ahead)
        self.queued = []
        turn = self.turn = TurnState(self.options, self.sid, self.children, schema)
        turn.shared_ends, turn.sent_schema, turn.binary = self.attached, sent, self.info.get("version")
        turn.check, turn.prompt_id = commands, (yield from self.prompt(text, sent, commands))
        while commands and not (turn.replied_to or turn.done or self.dead):
            yield from self.pump()
        if commands and turn.stop == "_yi/error":
            raise Failed(f"session/prompt: {turn.error}", turn.end())
        return turn

    def queue(self, text):
        """A prompt held for its own run after every one ahead (`_yi/queue`); a refusal, past
        `QUEUE_CAP` waiting prompts, raises here, before any handle exists."""
        turn = TurnState(self.options, self.sid, self.children)
        turn.shared_ends, turn.binary, turn.unqueue = self.attached, self.info.get("version"), True
        self.queued = [t for t in self.queued if not t.done] + [turn]
        params = {"sessionId": self.sid, "prompt": [{"type": "text", "text": text}]}
        turn.prompt_id = yield from self.send("_yi/queue", params)
        while not turn.replied_to and not turn.done and not self.dead:
            yield from self.pump()
        if turn.stop == "_yi/error" or (self.dead and not turn.replied_to):
            self.queued.remove(turn)
            raise (Busy if turn.error and "QUEUE_CAP" in turn.error else Failed)(f"_yi/queue: {turn.error or DROPPED}")
        return turn

    def entries(self, since):
        """`events(since=)`: a resume replays the entries after `since` (0: from the first) into a
        feed every later commit joins; an id the session does not hold is refused by name."""
        meta = (self.meta().get("_meta") or {}).get("yi") or {}
        yi = {**meta, "replayUpdates": False, **({} if since == 0 else {"replayAfter": str(since)})}
        feed = Entries(since, self.attached)
        self.feeds.append(feed)
        try:
            resume = {"sessionId": self.sid, **({} if self.attached else {"cwd": self.cwd}), "replayFrom": 0,
                      "_meta": {"yi": yi}}
            feed.rid = yield from self.send("session/resume", resume)
            yield from self.answer("session/resume", feed.rid)
            # Invariant: a daemon session's replay is this client's alone, tagged with this resume's id.
            if self.attached and not feed.mine:
                raise Failed(f"events(since=): this daemon ({self.info.get('version') or 'version unknown'}) did "
                             "not send the replay to this client alone: it, or the session's worker, is too old to "
                             "route `_meta.yi.replayTo`, so the replay may have reached every client attached to "
                             "the session")
            # Invariant: a yi that ignores `replayAfter` replays from the first entry, the cursor's own included.
            if since != 0 and any(isinstance(row, dict) and row.get("id") == str(since) for row in feed.replay):
                raise Failed(f"events(since=): this yi ({self.info.get('version') or 'version unknown'}) replayed "
                             f"from the first entry, not after {since}: it ignores `_meta.yi.replayAfter` and is "
                             "too old for a cursor")
        except Failed:
            self.feeds.remove(feed)
            raise
        feed.settle()
        return feed

    def unfeed(self, feed):
        if feed in self.feeds:
            self.feeds.remove(feed)

    def stored(self, feed):
        """The feed's next entry, or None once the stream closed."""
        while not feed.out:
            if self.dead:
                return None
            yield from self.pump()
        return feed.next()

    def prompt(self, text, schema=None, check=None):
        params = {"sessionId": self.sid, "prompt": [{"type": "text", "text": text}]}
        yi = {**({"schema": schema} if schema is not None else {}), **({"check": check} if check else {})}
        if yi:
            params["_meta"] = {"yi": yi}
        return (yield from self.send("session/prompt", params))

    def stats(self):
        stats = decode("SessionStats", (yield from self.call("_yi/stats", {"sessionId": self.sid})))
        return dataclasses.replace(stats, unknown_usage=bool(stats.unknown_usage))

    def waiting(self, turn):
        """What a turn still waits for, for a timeout's message."""
        if not turn.replied_to:
            return "its prompt's reply"
        if turn.mine:
            return "its run's end record"
        if turn.ahead_cancelled:
            return ("its prompt, queued behind a cancelled run: a prompt sent with start() stays queued until "
                    "something starts the session's next run (one sent with queue() is dropped by the cancel)")
        return "its prompt, queued behind another run"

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
                if self.attached:
                    raise Failed(DROPPED)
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
        turn.record = turn.shared_text = None
        turn.prompt_id = yield from self.prompt(str(reply), turn.sent_schema)
        return True

    def finish(self, turn):
        while (yield from self.next(turn)) is not None:
            pass
        return turn.answer

    def live(self, verb, turn):
        """A joined session's own verbs act on whatever run is in flight; a turn's act only on its
        run, so a turn whose prompt still waits behind another run sends nothing."""
        if turn is None and self.attached and not self.created:
            return
        turn = turn or self.running()
        while turn is not None and not turn.replied_to and turn.answer is None and not self.dead:
            yield from self.pump()
        if turn is None or turn.answer is not None:
            raise Failed(f"{verb}(): the turn has ended, so nothing was sent")
        if turn.queued and not turn.mine:
            raise Failed(f"{verb}(): this turn's prompt is still queued behind another run, so nothing was "
                         "sent: it would reach that run")

    def steer(self, text, turn=None):
        yield from self.live("steer", turn)
        yield from self.send("_yi/steer", {"sessionId": self.sid, "text": text}, forget=True)

    def cancel(self, turn=None):
        """A queued turn not yet started is dropped alone (`_yi/unqueue`); any other cancel cancels
        the run in flight, and Yi drops every prompt queued behind it."""
        if turn is not None and turn.unqueue and turn.replied_to and not turn.mine and turn.answer is None:
            try:
                yield from self.call("_yi/unqueue", {"sessionId": self.sid, "messageId": turn.msg_id})
                return
            except Failed:
                while not (turn.mine or turn.done or self.dead):
                    yield from self.pump()
        yield from self.live("cancel", turn)
        yield from self.send("session/cancel", {"sessionId": self.sid}, forget=True)

    def close(self):
        """Attached, closing only detaches: the session, its worker and any run go on."""
        self.closing = True
        self.cells.clear()
        self.cell_calls.clear()
        if self.attached:
            return
        held = [t for t in (self.turn, *self.queued) if t and t.answer is None]
        if held and not self.dead:
            yield from self.send("session/cancel", {"sessionId": self.sid}, forget=True)
            for turn in held:
                yield from self.finish(turn)
        if self.sid and not self.dead:
            try:
                yield from self.call("session/close", {"sessionId": self.sid})
            except Failed:
                pass
