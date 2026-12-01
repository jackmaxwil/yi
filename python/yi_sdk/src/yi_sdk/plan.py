"""Plans as programs from outside Yi: the kernel's `yi.Plan`, `Todo`, `contract`, `cmd`, `schema`,
`example`, `Writer` and `Reader`, each op one `plan.op` request over `_yi/host`.

Every check a todo carries is asked about through `approve` when the op that sets it is sent, and
`done` runs that judged string. A client changes only a plan a client opened; the person's and the
model's it reads. The kernel's scheduler (`plan.run`) is not here: a program steps its own todos.

    plan = session.plan("ship it")
    build = plan.todo("build", accept=contract(cmd("make -s check", critical=True)))
    build.start(); build.done()
"""
import hashlib
import json
import re
import uuid
from dataclasses import dataclass

KEY = re.compile(r"^[a-z0-9][a-z0-9_-]*$")
MANIFEST_FORMAT = 1
JSON_TYPE = "application/json"
NOTE_MAX_BYTES = 1024


def canonical(value):
    """The one JSON spelling Rust and Python hash alike (sorted keys, no spaces)."""
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def freeze(text, media_type):
    """An artifact reference for `text` and the blob that rides the op to the plan's store."""
    data = text.encode("utf-8")
    ref = {"digest": "sha256:" + hashlib.sha256(data).hexdigest(), "media_type": media_type, "length": len(data)}
    return ref, {"media_type": media_type, "text": text}


def _manifest(command, timeout_ms, cwd, protected, env):
    if not isinstance(command, str) or not command.strip():
        raise ValueError("a checker needs one shell command")
    return canonical({"manifest": MANIFEST_FORMAT, "command": command,
                      "cwd": "snapshot_subdir" if cwd else "snapshot_root", "cwd_subdir": cwd or None,
                      "protected": list(protected), "timeout_ms": timeout_ms, "env": list(env),
                      "reads_outside_snapshot": False})


def _value(source):
    if isinstance(source, str):
        raise ValueError(f"{source!r}: a client passes the value itself; a local:// url is read by a kernel cell")
    return canonical(source), JSON_TYPE


@dataclass(frozen=True)
class Item:
    """One contract line; build it with `cmd`, `schema` or `example`."""

    kind: str
    sources: tuple
    critical: bool
    weight: int
    timeout_ms: int = None
    id: str = None


def cmd(command, *, critical=False, weight=1, timeout=60.0, cwd=None, protected=(), env=(), id=None):
    """A shell command that must exit 0 in a snapshot of the workspace; asked about when it is set."""
    timeout_ms = int(timeout * 1000)
    return Item("cmd", ((_manifest(command, timeout_ms, cwd, protected, env), JSON_TYPE),), critical, weight,
                timeout_ms, id)


def schema(source, *, critical=False, weight=1, id=None):
    """The todo's output must satisfy a JSON schema, given as a dict."""
    return Item("schema", (_value(source),), critical, weight, None, id)


def example(cases, runner, *, critical=False, weight=1, timeout=60.0, id=None):
    """Each case's `input` goes to `runner` on stdin and must print its `expected`."""
    timeout_ms = int(timeout * 1000)
    manifest = _manifest(runner, timeout_ms, None, (), ())
    return Item("example", (_value(cases), (manifest, JSON_TYPE)), critical, weight, timeout_ms, id)


@dataclass(frozen=True)
class Contract:
    """What `contract(...)` returns; `plan.todo(accept=...)` renders it."""

    items: tuple
    threshold: int = 1000
    min_coverage: int = 1000

    def render(self, contract_class):
        """The wire contract and the blobs it names."""
        blobs, items = [], []
        for index, item in enumerate(self.items, 1):
            refs = []
            for source in item.sources:
                ref, blob = freeze(*source)
                refs.append(ref)
                blobs.append(blob)
            decider = {"cmd": {"cmd": {"checker": refs[0], "timeout_ms": item.timeout_ms}},
                       "schema": {"schema": {"schema": refs[0]}},
                       "example": {"example": {"cases": refs[0], "runner": refs[-1], "timeout_ms": item.timeout_ms}}}
            items.append({"id": item.id or f"{item.kind}{index}", "critical": item.critical, "weight": item.weight,
                          "decider": decider[item.kind]})
        wire = {"class": contract_class, "items": items, "threshold": self.threshold, "min_coverage": self.min_coverage}
        return wire, blobs


def contract(*items, threshold=1000, min_coverage=1000):
    """Group items into the contract a todo is verified against at `done`."""
    if not items or not all(isinstance(item, Item) for item in items):
        raise TypeError("contract takes one or more items built by cmd, schema or example")
    return Contract(tuple(items), threshold, min_coverage)


def _pruned(value):
    if isinstance(value, dict):
        kept = {key: _pruned(item) for key, item in value.items()}
        return {key: item for key, item in kept.items() if item not in (None, [], {}, ())}
    if isinstance(value, list):
        return [_pruned(item) for item in value]
    return value


@dataclass(frozen=True)
class Role:
    """A spawn spec plus a wall; build one with `Writer` or `Reader`."""

    role: str
    contract_class: str
    isolation: str = None
    model: str = None
    effort: str = None
    tools: tuple = ()
    deny_write: tuple = ()
    deny_read: tuple = ()
    deny_url: tuple = ()
    context: tuple = ()
    note: str = None
    accept: Contract = None
    budget: int = None

    def note_blobs(self):
        """The wire delegation, and the blob of a note over the cap."""
        wall = {"deny_write": list(self.deny_write), "deny_read": list(self.deny_read), "deny_url": list(self.deny_url)}
        spec = {"role": self.role, "model": self.model, "effort": self.effort, "tools": list(self.tools),
                "isolation": self.isolation, "wall": wall, "budget": self.budget}
        wire = _pruned({"spec": spec, "accept": {"stated": "the todo's contract decides"},
                        "context": list(self.context), "note": self.note})
        data = (self.note or "").encode()
        if len(data) <= NOTE_MAX_BYTES:
            return wire, []
        cut = NOTE_MAX_BYTES - 64
        while cut > 0 and data[cut] & 0xC0 == 0x80:
            cut -= 1
        ref, blob = freeze(self.note, "text/markdown")
        wire["note"] = data[:cut].decode() + "... (the whole note is linked below)"
        wire["note_ref"] = ref
        return wire, [blob]


def Writer(accept, *, isolation="worktree", deny_write=(), model=None, effort=None, tools=(), context=(), note=None,
           budget=None):
    """A child that changes files, in its own worktree unless told otherwise; a string `accept` is
    one critical command: `Writer(accept="make -s check", budget=200_000)`. `budget` is the child's
    token lease, 1 to 1,250,000, which a client's plan must name and the kernel's need not."""
    if isinstance(accept, str):
        accept = contract(cmd(accept, critical=True))
    return Role("writer", "writer", isolation=isolation, model=model, effort=effort, tools=tuple(tools),
                deny_write=tuple(deny_write), context=tuple(context), note=note, accept=accept, budget=budget)


def Reader(*, partition=(), deny_read=(), model=None, effort=None, tools=(), note=None, budget=None):
    """A child that reads and answers; it may write nothing. `budget` is as `Writer`'s."""
    return Role("reader", "reader", model=model, effort=effort, tools=tuple(tools), deny_write=(".",),
                deny_read=tuple(deny_read), context=tuple(partition), note=note, budget=budget)


class PlanError(RuntimeError):
    """The host refused an op; `code` and `kind` say which refusal."""

    def __init__(self, message, refusal=None):
        super().__init__(message)
        self.refusal = refusal or {}
        self.code = self.refusal.get("code", "")
        self.kind = self.refusal.get("kind", self.code)


class Refused(PlanError):
    """`done`'s contract did not pass (`verdict`), or a gate refused a command the op set."""

    @property
    def verdict(self):
        return self.refusal.get("verdict") or {}


class Stale(PlanError):
    """`done` verified an attempt the todo has since moved past; start again."""


class SpecDrift(PlanError):
    """A redeclared todo differs from the one the plan holds; nothing was written."""

    def __init__(self, key, diff):
        super().__init__(f"todo {key!r} is already declared differently: {', '.join(sorted(diff))}")
        self.key, self.diff = key, diff


def _send(core, op, args, plan=None, artifacts=None, expected_revision=None, request_id=None):
    reply = yield from core.plan_op(op, args, plan, request_id, expected_revision, artifacts)
    if not reply.ok:
        refusal = reply.refusal or {}
        kinds = {"refused": Refused, "denied": Refused, "stale": Stale}
        raise kinds.get(refusal.get("kind") or refusal.get("code"), PlanError)(
            refusal.get("message", "plan.op refused"), refusal)
    return reply


class Todo:
    """One todo of a plan; every method is one host op the step table may refuse."""

    def __init__(self, plan, label):
        self.plan, self.label = plan, label

    def __repr__(self):
        return f"Todo({self.key!r}, {self._doc.get('state')!r})"

    @property
    def key(self):
        head = self.label.split(": ", 1)[0]
        return head if KEY.match(head) else self.label

    @property
    def _doc(self):
        for todo in self.plan._doc.get("todos", []):
            if todo.get("label") == self.label:
                return todo
        raise KeyError(f"no todo {self.label!r} in plan {self.plan.id}")

    @property
    def attempt(self):
        return self._doc.get("attempt", 1)

    @property
    def child(self):
        """The agent running this todo, or None for an inline or idle one."""
        by = self._doc.get("by")
        return by if by and self._doc.get("delegation") else None

    def _op(self, op, artifacts=None, **args):
        def step():
            yield from self.plan._step(op, {"label": self.label, **_pruned(args)}, artifacts)
            return self
        return self.plan._run(step())

    def state(self):
        """Refresh the plan and return this todo's state name."""
        def step():
            yield from self.plan._refreshed()
            return self._doc["state"]
        return self.plan._run(step())

    def start(self):
        """Step your own todo to running; the engine starts a delegated one itself."""
        return self._op("start")

    def submit(self, artifact):
        """Record this attempt's product in the plan's store and return its url."""
        ref, blob = freeze(artifact if isinstance(artifact, str) else canonical(artifact), JSON_TYPE)
        url = f"plan://{self.plan.id}/artifacts/{ref['digest'].removeprefix('sha256:')}"

        def step():
            yield from self.plan._step("submit", {"label": self.label, "attempt": self.attempt, "output": url}, [blob])
            return url
        return self.plan._run(step())

    def done(self, output=None):
        """Ask the host to verify and complete: it runs the checks judged when they were set."""
        return self._op("done", output=output or self._doc.get("submitted"))

    def fail(self, cause):
        return self._op("fail", cause=cause)

    def block(self, on, note):
        """Park the todo on `"user"`, `{"child": name}`, `{"external": {"probe": cmd}}`,
        `{"channel": {"address": ...}}` or `{"watch": {...}}`; a wait that polls counts against the
        session's eight standing jobs and ticks at most once a minute."""
        return self._op("block", on=on, note=note)

    def unblock(self):
        return self._op("unblock")

    def retry(self, delegate=None):
        """Open a new attempt after a failure, optionally with another delegate."""
        if delegate is None:
            return self._op("retry")
        wire, blobs = delegate.note_blobs()
        return self._op("retry", blobs, delegation=wire)

    def decompose(self, todos):
        """Open a sub-plan under this todo; each dict takes `plan.todo`'s arguments."""
        def step():
            specs, blobs, among = [], [], {}
            for spec in todos:
                wire, more = self.plan._spec(**spec, among=among)
                among[spec["key"]] = wire["label"]
                specs.append(wire)
                blobs.extend(more)
            yield from self.plan._step("decompose", {"label": self.label, "todos": specs}, blobs)
            reply = yield from _send(self.plan._core, "view", {"full": True}, plan=self._doc["subplan"])
            return Plan(self.plan._run, self.plan._core, reply.plan)
        return self.plan._run(step())

    def result(self, schema=None, timeout=540.0):
        """This todo's child's answer (`rlm.result`), waited for up to `timeout`."""
        if self.child is None:
            raise PlanError(f"todo {self.key!r} has no child; only a running delegated todo does")
        return self.plan._run(self.plan._core.result(self.child, schema, timeout))

    def cancel(self):
        """Stop this todo: a pending one is dropped, a running one failed, which stops its child."""
        def step():
            yield from self.plan._refreshed()
            op, args = ("drop", {}) if self._doc["state"] != "running" else ("fail", {"cause": "cancelled"})
            yield from self.plan._step(op, {"label": self.label, **args})
            return self
        return self.plan._run(step())


class Plan:
    """A plan in the host's store, opened by `Session.plan`, joined by `Session.attach_plan` or
    `Session.resume_plan`. Every method is one or more `plan.op` requests."""

    def __init__(self, run, core, doc):
        self._run, self._core, self._doc = run, core, doc or {}

    def __repr__(self):
        return f"Plan({self.id!r}, revision={self.revision})"

    @property
    def id(self):
        return self._doc["plan"]

    @property
    def goal(self):
        return self._doc["goal"]

    @property
    def revision(self):
        return self._doc.get("touched", 0)

    @property
    def todos(self):
        return [Todo(self, todo["label"]) for todo in self._doc.get("todos", [])]

    def __getitem__(self, name):
        for todo in self.todos:
            if name in (todo.key, todo.label, todo.label.split(": ", 1)[-1]):
                return todo
        raise KeyError(f"no todo {name!r} in plan {self.id}")

    def ready(self):
        """The todos the host says may start now, as of the last reply."""
        return [Todo(self, label) for label in self._doc.get("ready", [])]

    @classmethod
    def _opened(cls, run, core, op, args, plan=None, request_id=None):
        reply = yield from _send(core, op, args, plan=plan, request_id=request_id)
        return cls(run, core, reply.plan)

    def _step(self, op, args, artifacts=None, expected_revision=None):
        reply = yield from _send(self._core, op, args, self.id, artifacts, expected_revision)
        if (reply.plan or {}).get("plan") == self.id:
            self._doc = reply.plan
        return reply

    def _refreshed(self):
        reply = yield from _send(self._core, "view", {"full": True}, plan=self.id)
        self._doc = reply.plan
        return self

    def refresh(self):
        """Read the plan again; handles stay valid."""
        return self._run(self._refreshed())

    def _spec(self, key, label=None, *, after=(), delegate=None, accept=None, among=None):
        if not isinstance(key, str) or not KEY.match(key):
            raise ValueError(f"key {key!r} must match {KEY.pattern}")
        # A sub-plan's todos name each other before any of them exists: `among` is that batch.
        edges = [item.label if isinstance(item, Todo) else (among or {}).get(item) or self[item].label
                 for item in after]
        if accept is None and delegate is not None:
            accept = delegate.accept
        lanes = delegate is not None and (delegate.isolation == "worktree"
                                          or str(delegate.isolation or "").startswith("container:"))
        if accept is None and lanes:
            raise TypeError("a worktree Writer needs accept=")
        wire_contract, blobs = (None, [])
        if accept is not None:
            wire_contract, blobs = accept.render(delegate.contract_class if delegate else "inline")
        delegation, noted = delegate.note_blobs() if delegate else (None, [])
        wire = {"label": f"{key}: {label}" if label else key, "after": edges, "delegation": delegation,
                "contract": wire_contract}
        return _pruned(wire), blobs + noted

    def todo(self, key, label=None, **spec):
        """Declare a todo once: `after`, `delegate` and `accept` say what it is. The same declaration
        again returns the handle; a changed one raises `SpecDrift`. Each command it sets is asked about."""
        def step():
            wire, blobs = self._spec(key, label, **spec)
            yield from self._refreshed()
            held = next((todo for todo in self.todos if todo.key == key), None)
            if held is not None:
                stored = _pruned(held._doc)
                fields = ("label", "after", "delegation", "contract")
                diff = {name: (stored.get(name), wire.get(name)) for name in fields if stored.get(name) != wire.get(name)}
                if diff:
                    raise SpecDrift(key, diff)
                return held
            yield from self._step("append", {"todos": [wire]}, blobs, self.revision)
            return Todo(self, wire["label"])
        return self._run(step())

    def supersede(self, reason):
        """Close this generation of todos and open the next; declare the new ones after."""
        def step():
            yield from self._step("supersede", {"reason": reason, "todos": []})
            return self
        return self._run(step())


def opened(run, core, goal, request_id=None):
    return Plan._opened(run, core, "init", {"goal": goal, "todos": []}, request_id=request_id or str(uuid.uuid4()))


def attached(run, core, plan_id=None):
    return Plan._opened(run, core, "view", {"full": True}, plan=plan_id)


def resumed(run, core, plan_id):
    return Plan._opened(run, core, "repair", {}, plan=plan_id)
