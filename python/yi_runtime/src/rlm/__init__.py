"""Yi's kernel-side runtime shim (module name `rlm`).

A mail call (``send``, ``followup``, ``interrupt``, ``revoke``) returns a task already
running on the kernel loop, so an un-awaited ``rlm.send(...)`` goes out the moment the cell
next yields. Every other call returns a coroutine: ``await rlm.status()`` gets its value, and
one the cell never starts runs once after the cell, which prints its value with a note.
"""

from __future__ import annotations

import asyncio
import contextvars
import functools
import inspect
import json
import os
import sys
import pathlib
import threading
import time
import re
import shlex
import types
import uuid
from dataclasses import dataclass
from pathlib import Path
from typing import Any

try:
    from ipykernel.comm import Comm
except Exception:  # pragma: no cover - depends on ipykernel version
    Comm = None  # type: ignore[assignment]

try:
    from IPython import get_ipython
except Exception:  # pragma: no cover - only available in kernels
    get_ipython = None  # type: ignore[assignment]

HOST_COMM_TARGET = "host.request"

_PUBLIC: list[str] = []
_UNSETTLED: list[Any] = []
_CALL: list[type] = []
_MAIL: list[Any] = []
# Mail verbs whose effect is the point run at once; a spawn or a wait waits for its await.
_EAGER = frozenset({"send", "followup", "interrupt", "revoke"})
# The host's refusal of a wait repeated at an `asks` or `settled` state nothing has moved.
_REPEATED = ("is asking you", "stop waiting")
# A helper's own read: the host counts a question it quotes as shown only to the model.
_QUIET = contextvars.ContextVar("rlm_quiet", default=False)
# The host's refusal of a target that names no child, raised as NoSuchChild.
_NO_SUCH_CHILD = "No RLM child matches"


# The host's refusal of a letter past mail.hopLimit, raised as HopLimit.
_HOP_LIMIT = "hop limit:"
# The host's refusal of a spawn or a fork for want of room or a lane, raised as NoRoom.
_NO_ROOM = ("the host has no room", "no free lane:")
PLACE = re.compile(r'File "(?P<quoted>[^"\n<][^"\n]*)", line (?P<at>\d+)|(?<![\w/.-])(?P<path>[\w./-]*[\w-]\.[A-Za-z]\w*):(?P<line>\d+)(?![\w.])')


class HopLimit(RuntimeError):
    """A letter to another session would pass ``mail.hopLimit``; the message names the chain.

        try:
            await rlm.send("history://ops-root", "is the gate green?", kind="request")
        except rlm.HopLimit as stopped:
            print(stopped)
    """


class NoRoom(RuntimeError):
    """The host admitted no new child or tree: load, memory, disk, or every lane held.
    ``rlm.map`` waits on this for one of its own to finish; a lone call can try again later."""


class NoSuchChild(RuntimeError, KeyError):
    """No child answers to that name; ``except KeyError`` and ``except RuntimeError`` both catch it."""

    __str__ = RuntimeError.__str__


def _ms(timeout: Any) -> int:
    """Seconds as the host's milliseconds; a negative or non-numeric timeout is refused, not replaced."""
    if not isinstance(timeout, (int, float)) or not 0 <= timeout < float("inf"):
        raise ValueError(f"timeout must be a number of seconds, 0 or more; got {timeout!r}")
    return int(timeout * 1000)


def _call_type() -> type:
    """The task class a mail call returns, built on whatever ``asyncio.Task`` is at first use
    (the kernel's ``nest_asyncio`` replaces it)."""
    if not _CALL:

        class RLMCall(asyncio.Task):  # type: ignore[misc, valid-type]
            """A mail call already running. Awaiting it, gathering or waiting on it, or reading
            its result takes it, and only a call nobody took is named after the cell."""

            taken = False

            def __await__(self):  # type: ignore[override]
                self.taken = True
                return super().__await__()

            __iter__ = __await__

            def add_done_callback(self, fn: Any, *, context: Any = None) -> None:
                self.taken = True
                super().add_done_callback(fn, context=context)

            def result(self) -> Any:
                self.taken = True
                return super().result()

        _CALL.append(RLMCall)
    return _CALL[0]


def _unsettled(call: Any, owned: set[Any]) -> bool:
    if isinstance(call, asyncio.Task):
        return not call.taken
    return inspect.getcoroutinestate(call) == inspect.CORO_CREATED and call not in owned


def _settle(*_: Any) -> None:
    """IPython's post_run_cell hook: finish each rlm call the cell never took and name it.

    A mail task still running is waited for; a coroutine never started runs once here.
    Invariant: an interrupt while one runs cancels it and every call after it, never leaving
    them to run on unreported.
    """
    pending, _UNSETTLED[:] = _UNSETTLED[:], []
    loop = asyncio.get_event_loop()
    owned = {task.get_coro() for task in asyncio.all_tasks(loop)}
    calls = [call for call in pending if _unsettled(call, owned)]
    for at, call in enumerate(calls):
        eager = isinstance(call, asyncio.Task)
        name = (call.get_coro() if eager else call).__qualname__
        label = f"{name}()" if "." in name else f"rlm.{name}()"
        calls[at] = task = asyncio.ensure_future(call, loop=loop)
        try:
            said = f"returned {loop.run_until_complete(task)!r}"
        except Exception as error:
            said = f"raised {type(error).__name__}: {error}"
        except BaseException:
            for rest in calls[at:]:
                if isinstance(rest, asyncio.Task):
                    rest.cancel()
                else:
                    rest.close()
            raise
        got, ran = ("a task", "as the cell went on") if eager else ("a coroutine object", "once after the cell")
        print(
            f"{label} was not awaited, so the cell got {got}, not its value; it ran {ran} and "
            f"{said}. Put `await` before the call to use it in the cell."
        )


def _handed_out(fn: Any) -> Any:
    """A mail verb's call is a task scheduled on the running loop; any other call is its
    coroutine. In a kernel either is recorded for ``_settle``."""

    @functools.wraps(fn)
    def call(*args: Any, **kwargs: Any) -> Any:
        made = fn(*args, **kwargs)
        try:
            loop = asyncio.get_running_loop()
        except RuntimeError:
            loop = None
        if loop is not None and fn.__name__ in _EAGER:
            made = _call_type()(made, loop=loop)
            _MAIL[:] = [*(task for task in _MAIL if not task.done()), made]
        elif loop is not None:
            made = _after_mail(made)
        shell = get_ipython() if get_ipython is not None else None
        if shell is not None:
            if _settle not in shell.events.callbacks["post_run_cell"]:
                shell.events.register("post_run_cell", _settle)
            _UNSETTLED.append(made)
        return made

    return getattr(inspect, "markcoroutinefunction", lambda marked: marked)(call)


def _after_mail(coro: Any) -> Any:
    """``coro`` behind the mail calls made before it, which a first await would overtake."""

    async def behind() -> Any:
        if any(not task.done() for task in _MAIL):
            await asyncio.sleep(0)
        return await coro

    made = behind()
    made.__qualname__ = coro.__qualname__
    return made


async def _watch(timeout: float, cursor: int | None) -> "Reply | None":
    """``wait`` for a helper watching one child. The host refuses a wait repeated at an
    ``asks`` or ``settled`` state; the helper pauses on it and gets None, since it waits on
    its own child, not on that state."""
    # A budget's remainder is a clock difference that can land a hair under zero; wait refuses it.
    timeout = max(0.0, timeout)
    quiet = _QUIET.set(True)
    try:
        return await wait(timeout=timeout, cursor=cursor)
    except RuntimeError as error:
        if not any(mark in str(error) for mark in _REPEATED):
            raise
    finally:
        _QUIET.reset(quiet)
    await asyncio.sleep(max(0.0, min(0.5, timeout)))
    return None


async def _await_child(name: str, target: str, schema: Any, timeout: float) -> dict[str, Any]:
    """The one child wait: ``RLMSpawnHandle.result`` and ``rlm.result(timeout=)`` both run it."""
    loop = asyncio.get_running_loop()
    deadline = loop.time() + timeout
    # Invariant: a bare wait resumes from the model's last bare wait, which may already
    # have seen this child finish; cursor 0 reads the family as it stands now.
    cursor, state, note = 0, None, None
    while True:
        # Float rounding can put `(now + timeout) - now` an ulp past `timeout`.
        remaining = min(timeout, deadline - loop.time())
        if remaining <= 0:
            break
        reply = await _watch(remaining, cursor)
        if reply is None:
            continue
        next_cursor = reply.get("cursor")
        if isinstance(next_cursor, int):
            cursor = next_cursor
        try:
            state, note = await _digest_child(reply, name)
        except NoSuchChild as error:
            if name != target:
                raise RuntimeError(
                    f"child {name} ({target}) is no longer registered with "
                    "the parent; rlm.delete_subagent reaps a child and its answer with it"
                ) from error
            poll = {"target": target, **({"schema": schema} if schema is not None else {})}
            try:
                return _answer(await host_request("rlm.result", poll))
            except RuntimeError as poll_error:
                if "still running" not in str(poll_error):
                    raise
        if state == "stuck":
            raise RuntimeError(
                f"child {name} is stuck ({note or 'no progress in its records'}); "
                "rlm.send it a nudge, rlm.interrupt it, or call result() again to keep waiting"
            )
        if state in ("finished", "failed", "needs_you"):
            try:
                return await result(target, schema=schema)
            except RuntimeError as error:
                # Another run can start between the wait and the read; it is waited on.
                if "still running" not in str(error):
                    raise
                if isinstance(note, str) and note.startswith("asks "):
                    raise RuntimeError(
                        f"child {name} {note}; answer it with rlm.send({name!r}, "
                        "text, reply_to=<that id>), then call result() again"
                    ) from error
    raise TimeoutError(f"child {name} did not finish within {timeout}s")


def _merge_digest(reply: dict[str, Any], states: dict, notes: dict) -> tuple[dict, dict]:
    if "counts" not in reply:
        return reply.get("states") or {}, reply.get("notes") or {}
    states, notes = states.copy(), notes.copy()
    for child, cause in (reply.get("causes") or {}).items():
        notes.pop(child, None)
        if cause == "reaped":
            states.pop(child, None)
    states.update(reply.get("states") or {})
    notes.update(reply.get("notes") or {})
    return states, notes


async def _digest_child(reply: dict[str, Any], name: str) -> tuple[Any, Any]:
    states = reply.get("states")
    if not isinstance(states, dict):
        raise RuntimeError("rlm.wait returned an invalid state map")
    causes = reply.get("causes")
    digest_name = name
    if isinstance(causes, dict) and causes.get(digest_name) == "reaped":
        raise NoSuchChild(name)
    if digest_name not in states:
        if "counts" not in reply:
            raise NoSuchChild(name)
        current = await status(name)
        return current.get("state"), current.get("note")
    notes = reply.get("notes")
    note = notes.get(digest_name) if isinstance(notes, dict) else None
    return states[digest_name], note


class Reply(dict):
    """A reply that reads by key or by attribute: ``r["changed"]`` or ``r.changed``."""

    def __init__(self, data: dict[str, Any], call: str, example: str) -> None:
        super().__init__(data)
        self._call, self._example = call, example

    def _misuse(self, how: str) -> TypeError:
        keys = ", ".join(self.keys())
        return TypeError(f"{self._call} returns a dict ({keys}), which cannot be {how}; read it by key, e.g. {self._example}")

    def __getattr__(self, name: str) -> Any:
        if name.startswith("_"):
            raise AttributeError(name)
        try:
            return self[name]
        except KeyError:
            raise AttributeError(f"{self._call}'s reply has no {name!r}; its keys are {', '.join(self.keys())}") from None

    def __getitem__(self, key: Any) -> Any:
        if isinstance(key, int):
            raise self._misuse("indexed by position")
        return super().__getitem__(key)

    def __iter__(self) -> Any:
        raise self._misuse("unpacked or iterated (use .keys() or .items())")


class Answer(dict):
    """A child's reply, whose JSON answer's fields read directly too: ``r["findings"]`` for
    ``r["json"]["findings"]``. The reply's own keys win, and ``in`` tests those alone, so
    ``"failed" in item`` still means that ``rlm.map``'s item failed."""

    def _said(self) -> dict[str, Any]:
        said = dict.get(self, "json")
        return said if isinstance(said, dict) else {}

    def __missing__(self, key: Any) -> Any:
        said = self._said()
        if key in said:
            return said[key]
        raise KeyError(f"{key!r}: the reply has {', '.join(self)}; its json has {', '.join(str(name) for name in said) or 'no fields'}")

    def get(self, key: Any, default: Any = None) -> Any:
        return self[key] if key in self or key in self._said() else default


_SHADOWED: set[str] = set()


def _answer(reply: dict[str, Any]) -> Answer:
    answer = Answer(reply)
    for key, own in answer._said().items():
        if key in answer and answer[key] != own and key not in _SHADOWED:
            _SHADOWED.add(key)
            print(f"[the answer's own {key!r} is r['json'][{key!r}]; r[{key!r}] is the reply's]")
    return answer


def _public(fn: Any) -> Any:
    """One function of the ``rlm`` surface: listed in ``__all__``, its call recorded."""
    _PUBLIC.append(fn.__name__)
    return _handed_out(fn) if inspect.iscoroutinefunction(fn) else fn


def _quiet(payload: dict[str, Any]) -> dict[str, Any]:
    return {**payload, "quiet": True} if _QUIET.get() else payload


def _check_schema(schema: dict[str, Any] | None) -> None:
    if schema is not None and not isinstance(schema, dict):
        raise TypeError(f"schema must be a dict or None, got {type(schema).__name__}")


@dataclass(frozen=True)
class RLMSpawnHandle:
    rlm_child_id: str
    name: str
    session_dir: Path
    model: str
    next: str = ""

    @property
    def state(self) -> str:
        """This child's state now, asked of the host: ``(await rlm.status(name)).state``."""
        async def quietly() -> Reply:
            _QUIET.set(True)
            return await status.__wrapped__(self.name)

        read = quietly()
        try:
            loop = asyncio.get_running_loop()
        except RuntimeError:
            return asyncio.run(read).state
        if not hasattr(loop, "_nest_patched"):
            read.close()
            raise AttributeError(
                f"handle.state cannot block this loop; read (await rlm.status({self.name!r})).state"
            )
        return loop.run_until_complete(read).state

    @property
    def tree(self) -> "Tree":
        """This child's tree, by name: ``await h.tree.diff()``, ``await h.tree.check(cmd)``."""
        return Tree(self.name)

    def __repr__(self) -> str:
        head = (
            f"RLMSpawnHandle(name={self.name!r}, model={self.model!r}, "
            f"session_dir={str(self.session_dir)!r})"
        )
        return f"{head}\n{self.next}" if self.next else head

    @_handed_out
    async def result(
        self,
        *,
        schema: dict[str, Any] | None = None,
        # Under the kernel cell's 600 s wall clock (D176): a 900 s wait could never
        # elapse, the cell was aborted first and the child's answer never came back.
        timeout: float = 540.0,
    ) -> dict[str, Any]:
        """Wait for this child to finish and return its answer as data.

        The reply carries ``text`` and, when the child answered with JSON,
        ``json``, whose fields also read directly: ``r["findings"]``. A ``schema`` is checked host-side and a mismatch raises,
        so a malformed result never reaches the parent's transcript as if
        it had passed. The wait is ``rlm.wait`` with this call's own cursor,
        so the host blocks instead of the kernel polling, and no other waiter
        can steal this child's update. The deadline is wall clock, and a
        child no longer registered with the parent (``delete_subagent``
        reaps it) raises immediately instead of waiting to the deadline, and
        so does a child the host reports ``stuck``.
        """
        _check_schema(schema)
        return await _await_child(self.name, self.rlm_child_id, schema, timeout)

    @_handed_out
    async def send(self, message: str, followup: bool = False, **options: Any) -> dict[str, Any]:
        return await send.__wrapped__(self.name, message, followup, **options)


@dataclass(frozen=True)
class RLMModel:
    provider: str
    id: str
    name: str
    selector: str
    cost: dict | None = None


@dataclass(frozen=True)
class RLMSubagent:
    rlm_child_id: str
    active_session_id: str | None
    session_id: str | None
    session_name: str
    session_dir: Path
    status: str

    @property
    def name(self) -> str:
        return self.session_name


def _install_control_comm_handlers() -> None:
    """Let comm replies arrive on the control channel during an execute_request."""
    if get_ipython is None:
        return
    shell = get_ipython()
    kernel = getattr(shell, "kernel", None)
    if kernel is None:
        return
    comm_manager = getattr(kernel, "comm_manager", None)
    control_handlers = getattr(kernel, "control_handlers", None)
    if comm_manager is None or not isinstance(control_handlers, dict):
        # Without these every host reply is lost and the awaiting cell hangs; say so instead.
        raise RuntimeError(
            "this kernel's ipykernel has no kernel.comm_manager / kernel.control_handlers; "
            "Yi's host requests need ipykernel 7 (a YI_KERNEL_PYTHON interpreter must provide it)"
        )
    control_handlers.setdefault("comm_msg", comm_manager.comm_msg)
    control_handlers.setdefault("comm_close", comm_manager.comm_close)


def _spawn_handle_from_payload(payload: Any) -> RLMSpawnHandle:
    if not isinstance(payload, dict):
        raise RuntimeError("rlm.run returned an invalid spawn handle")
    child_id = payload.get("rlm_child_id")
    name = payload.get("name")
    session_dir = payload.get("session_dir")
    model = payload.get("model")
    if not all(isinstance(value, str) and value for value in (child_id, name, session_dir, model)):
        raise RuntimeError("rlm.run returned an invalid spawn handle")
    following = payload.get("next")
    return RLMSpawnHandle(
        rlm_child_id=child_id,
        name=name,
        session_dir=Path(session_dir),
        model=model,
        next=following if isinstance(following, str) else "",
    )


@_public
async def host_request(request_type: str, payload: dict[str, Any] | None = None) -> dict[str, Any]:
    """Send a typed request to the Yi host and await its reply.

    This is the kernel side of the generic host bridge: Python skills call
    ``await host_request("<type>", {...})`` and the TypeScript host dispatches
    on the type. Raises RuntimeError when the host reports an error or when no
    handler for the type is registered in this session.
    """
    if not isinstance(request_type, str) or not request_type:
        raise TypeError("request_type must be a non-empty str")
    if payload is not None and not isinstance(payload, dict):
        raise TypeError(f"payload must be a dict or None, got {type(payload).__name__}")
    if Comm is None:
        raise RuntimeError("Jupyter comm support is unavailable in this kernel")
    _install_control_comm_handlers()

    loop = asyncio.get_running_loop()
    future: asyncio.Future[dict[str, Any]] = loop.create_future()
    comm = Comm(target_name=HOST_COMM_TARGET, primary=False)

    def _on_msg(msg: dict[str, Any]) -> None:
        content = msg.get("content", {})
        reply = content.get("data", {}) if isinstance(content, dict) else {}
        if not isinstance(reply, dict):
            return

        status = reply.get("status")
        if status == "ok":
            def _resolve_result() -> None:
                if not future.done():
                    future.set_result({k: v for k, v in reply.items() if k != "status"})
                    comm.close()

            loop.call_soon_threadsafe(_resolve_result)
            return
        if status == "error":
            message = reply.get("error") or f"host request {request_type} failed"
            def _resolve_error() -> None:
                if not future.done():
                    text = str(message)
                    refused = (NoSuchChild if text.startswith(_NO_SUCH_CHILD)
                               else HopLimit if text.startswith(_HOP_LIMIT)
                               else NoRoom if text.startswith(_NO_ROOM) else RuntimeError)
                    future.set_exception(refused(str(message)))
                    comm.close()

            loop.call_soon_threadsafe(_resolve_error)
            return

        unexpected = f"host request {request_type} returned unexpected status: {status!r}"
        def _resolve_unexpected() -> None:
            if not future.done():
                future.set_exception(RuntimeError(unexpected))
                comm.close()

        loop.call_soon_threadsafe(_resolve_unexpected)

    comm.on_msg(_on_msg)
    # request_type goes last so a payload "type" key cannot reroute the request.
    comm.open(data={**(payload or {}), "type": request_type})
    try:
        return await future
    finally:
        if not future.done():
            future.cancel()
        comm.close()


def _host_request_blocking(
    request_type: str, payload: dict[str, Any] | None = None, timeout: float = 600.0
) -> dict[str, Any]:
    """``host_request`` for synchronous callers; the reply lands on the control thread."""
    if Comm is None:
        raise RuntimeError("Jupyter comm support is unavailable in this kernel")
    _install_control_comm_handlers()
    done = threading.Event()
    reply: dict[str, Any] = {}

    def _on_msg(msg: dict[str, Any]) -> None:
        content = msg.get("content", {})
        data = content.get("data", {}) if isinstance(content, dict) else {}
        if isinstance(data, dict) and not done.is_set():
            reply.update(data)
            done.set()

    comm = Comm(target_name=HOST_COMM_TARGET, primary=False)
    comm.on_msg(_on_msg)
    comm.open(data={**(payload or {}), "type": request_type})
    try:
        if not done.wait(timeout):
            raise RuntimeError(f"host request {request_type} timed out after {timeout:.0f}s")
    finally:
        comm.close()
    if reply.get("status") == "ok":
        return {key: value for key, value in reply.items() if key != "status"}
    raise RuntimeError(str(reply.get("error") or f"host request {request_type} failed"))


# The host's per-value cap (its `mail.context_value` lever, passed in the kernel env); the
# kernel sends one char past it so the host's clamp, the one place that writes the marker, fires.
CONTEXT_VALUE_CAP = 4096


def _context_value_cap() -> int:
    raw = os.environ.get("RLM_CONTEXT_VALUE_CAP", "")
    return int(raw) if raw.isdigit() else CONTEXT_VALUE_CAP


def _resolve_context(kwargs: dict[str, Any]) -> dict[str, Any]:
    """Serialize the named kernel variables here; the host cannot read them.

    A host-side read would be an execute_request queued behind the very cell
    awaiting this spawn, so the scope is resolved in the namespace that owns
    it. A name that is not bound raises before any host round trip.
    """
    keys = kwargs.pop("context_keys", None)
    if keys is None:
        return kwargs
    if isinstance(keys, str) or not all(isinstance(key, str) for key in keys):
        raise TypeError("context_keys must be a list of variable names")
    namespace = get_ipython().user_ns if get_ipython is not None else {}
    context: dict[str, str] = {}
    context_chars: dict[str, int] = {}
    for key in keys:
        if key not in namespace:
            raise KeyError(f"context_keys names {key!r}, which is not bound in this kernel")
        try:
            text = json.dumps(namespace[key], default=repr)
        except Exception:
            text = repr(namespace[key])
        context_chars[key] = len(text)
        context[key] = text[: _context_value_cap() + 1]
    kwargs["context"] = context
    kwargs["context_chars"] = context_chars
    return kwargs


@_public
async def run(prompt: str, **kwargs: Any) -> RLMSpawnHandle:
    """Spawn a recursive Yi child and return once its task is admitted.

    ``description`` is the child in three to six words: its row, and its name when ``name`` is absent.
    ``model`` selects a child with an exact ``provider/model`` selector.
    ``thinking`` sets the child reasoning level (e.g. 'off', 'low', 'medium', 'high');
    defaults to the parent level; levels invalid for the resolved model fail the spawn.
    ``fork`` seeds the child with this session's history: 'none' (default), 'all'
    (inherits the parent model, so ``model``/``thinking`` are refused with it), or a
    positive turn count for the last N turns.
    ``carry=['.env']`` copies gitignored files into a worktree child, which starts without them.
    ``tree=f`` gives a child a ``Tree`` from ``t.fork()``, uncommitted files and all: merge it back
    with ``t.merge(h.tree)``, never ``merge_worktree``, which would commit those files as its own.
    ``isolation='worktree'`` gives the child its own checkout; hand it back with
    ``merge_worktree`` or ``discard_worktree``. ``isolation='container:<image>'`` is the
    same checkout and hand-back, with the child's bash run in a container of that image
    that mounts the checkout at the same path; its kernel stays on this machine.
    ``deny_write`` (and ``deny_read``) are lists of paths the child may not touch —
    the wall that keeps an implementer out of the standard it is measured against.
    ``deny_url`` is the same wall in URL space: a list of literal prefixes the
    child's ``fetch`` refuses, so ``["kernel://"]`` walls a whole scheme.
    ``context_keys`` is the child's whole view of this kernel: those variables are
    serialized into its brief and nothing else of this namespace reaches it.
    ``check`` makes a ``role="root"`` child a protocol child (a reader refuses it) — it owes a ``{"value": …, "discoveries":
    […]}`` answer, and ``result`` withholds that answer while the check is red.
    ``host="build-box"`` (with ``role="root"``) runs the whole child on that machine as
    ``ssh build-box yi acp ...``, at this session's checkout path, with that machine's own model
    login; ``tokens``, ``deadline_s`` and this session's scope hold there, and ``fork``, ``tree``,
    ``carry`` and ``check`` are refused with it. ``host="local"`` is this machine.
    ``deadline_s`` and ``tokens`` are the child's lease, drawn from this session's own: an
    ask past what is left here is refused with both numbers, never clamped. With no
    ``deadline_s`` the child inherits this session's remaining deadline less 30 s kept for
    cleanup, and an inherited window under 60 s is refused. An explicit ``deadline_s`` may be
    shorter. With no parent deadline and no ``deadline_s`` the child has no deadline. A
    ``tokens`` cap stops the child after the reply that crosses it, reading ``failed`` with
    ``class: "lease_spent"``. ``parent_close`` is ``"terminate"`` (default, 30 s stop grace) or
    ``"request_cancel"``; stop grace is not a work deadline and work is kept either way.
    A bare call makes a question-child (``role="reader"``, the default; ``role="root"`` is a
    full child with this session's prompt and tools): a short reader prompt instead of this session's,
    ``tools`` from ``["read", "grep"]`` (both by default, ``[]`` for one request), at most
    ``turns`` requests (60, at most 200, for any role; the last is told to answer, and a tool call in it is refused), writes walled off, and no kernel. It stands
    outside the child cap; its finish reaches you like any child's unless ``result`` took it.
    ``role="worker"`` is the same brief for a child that changes files: a short worker prompt, the
    permission mode and the project's AGENTS.md and CLAUDE.md, ``tools`` defaulting to
    ``["read", "grep", "edit", "write"]`` and taking any tool the worker role allows (``bash``,
    ``get_context``), its writes behind the same wall, permissions and
    rules as a root child's; it holds a child slot, may take ``isolation``, and refuses ``fork``
    and ``check``. ``role="supervisor"`` reads an area, plans it and delegates, and never edits: a
    short supervisor prompt, ``read``, ``grep`` and ``plan``, one level of children under it run as
    its plan's rows, and one JSON answer (``outcome``, ``evidence``, ``warnings``, ``not_done``); it
    holds a child slot and refuses ``fork``, ``isolation``, ``check`` and ``tools``. ``partition`` is
    a list of URLs (``local://path#L1-40`` for those lines as they are now, ``#L1-40@TAG`` to refuse a changed
    file, ``history://…``, ``plan://…``) resolved now and
    inlined into its brief as numbered, fenced lines, for any role; a kernel value rides
    ``context_keys``. ``schema`` names the answer's shape in the brief of any child on this machine; a
    last reply that misses it gets one repair turn, and it is refused beside ``check``. For a
    reader with ``tools=[]`` or ``turns=1`` the provider is asked for it (the capped last turn
    still carries a reader's tools, so it gets the schema only in its question): strictly where the schema closes every
    object, as guidance otherwise.
    """
    if not isinstance(prompt, str):
        raise TypeError(f"prompt must be str, got {type(prompt).__name__}")
    kwargs = _resolve_context(kwargs)
    if "tree" in kwargs:
        kwargs["tree"] = str(kwargs["tree"])
    partition = kwargs.get("partition")
    if not partition:
        return _spawn_handle_from_payload(await host_request("rlm.run", {"prompt": prompt, "kwargs": kwargs}))
    # Runs gathered together all register before any sends: each tells the host how many share
    # its partition, so the first reader writes the cache entry the others read (D314).
    shape = [kwargs.get(name) for name in ("role", "model", "tools", "schema")]
    key = json.dumps([partition, shape], default=str)
    live, peak = _SENDING.get(key, (0, 0))
    _SENDING[key] = (live + 1, max(peak, live + 1))
    try:
        await asyncio.sleep(0)
        if _SENDING[key][1] > 1:
            kwargs["readers"] = _SENDING[key][1]
        payload = await host_request("rlm.run", {"prompt": prompt, "kwargs": kwargs})
    finally:
        live, peak = _SENDING[key]
        if live > 1:
            _SENDING[key] = (live - 1, peak)
        else:
            del _SENDING[key]
    return _spawn_handle_from_payload(payload)


# Per partition and reader shape: runs still sending, and the most that were at once.
_SENDING: dict[str, tuple[int, int]] = {}


@_public
async def ask(
    question: str,
    partition: "list[str] | tuple[str, ...]" = (),
    *,
    schema: dict[str, Any] | None = None,
    timeout: float = 540.0,
    remember: bool = False,
    **kwargs: Any,
) -> dict[str, Any]:
    """Ask one question-child and return its answer; it is reaped once it has ended. One still
    working at ``timeout`` is kept, and the TimeoutError names the call that reads its answer.

        answer = await rlm.ask("Can this function panic? Quote the line.", [url], schema=PANIC)

    Over many partitions use ``rlm.map``: a gather that raises for one loses the others' answers.

    ``schema`` goes to the child too: its question names it and the provider is asked for that
    shape where it can enforce one; the answer is checked against it here either way. Its fields
    read directly, ``answer["quotes"]``, and as ``answer["json"]["quotes"]``.
    A reader may ``read`` and ``grep`` past its partition; ``tools=[]`` holds it to what it was
    given. ``await yi.verify_quotes(answer["quotes"], within=[url])`` keeps the ``{url, line, text}``
    quotes that are on the line they name.
    ``kwargs`` are ``run``'s (``tools``, ``turns``, ``model``, ``thinking``, ``context_keys``).
    ``remember=True`` (only with ``tools=[]``) keys the answer by the brief the host assembles, the
    partition as it reads now included, with the model, schema and turns: the same ask in this
    session returns the kept answer and spawns nothing, and a changed file is a new ask. Only an
    answer that passed ``schema`` is kept; one too large to keep prints the host's row saying so.
    """
    if remember and kwargs.get("tools") != []:
        raise ValueError(
            "remember=True needs tools=[]: a child that can read or grep can look past its brief, "
            "so its brief does not key its answer"
        )
    if schema is not None:
        kwargs["schema"] = schema
    urls = [partition] if isinstance(partition, str) else list(partition)
    digest = None
    if remember:
        kwargs = _resolve_context(kwargs)
        sent = {"role": "reader", "partition": urls, **kwargs}
        recalled = await host_request("rlm.recall", {"prompt": question, "kwargs": sent})
        if "answer" in recalled:
            return _answer(recalled["answer"])
        digest = recalled["digest"]
    handle = await run(question, role="reader", partition=urls, **kwargs)
    kept_working = False
    try:
        answer = await handle.result(schema=schema, timeout=timeout)
    except TimeoutError as late:
        kept_working = True
        again = ", schema=<the same schema>" if schema is not None else ""
        raise TimeoutError(
            f"{late}; it is still working: await rlm.result({handle.name!r}{again}, timeout=540) reads its answer, "
            f"await rlm.delete_subagent({handle.name!r}) drops it"
        ) from None
    finally:
        if not kept_working:
            await delete_subagent(handle)
    if digest is not None:
        kept = await host_request("rlm.remember", {"digest": digest, "answer": answer})
        if kept.get("note"):
            print(kept["note"])
    return answer


@_public
async def map(what: Any, over: Any, **kwargs: Any) -> list[Any]:
    """One brief, or one async function, over every item of ``over``; the answers in ``over``'s order.

        found = await rlm.map("Which lines here can panic? Quote each.", shards, tools=[], schema=QUOTED)
        trees = await rlm.map(attempt, over=changes, base=fork)       # attempt(change, base=fork)

    A brief is asked of each item as ``rlm.ask(what, item, **kwargs)``, the item being that
    reader's partition. An item that fails is ``{"failed": why}`` in its place, never a raise
    that loses the rest. When the host has no room for one more, that item waits for another of
    this call's to finish and tries again; you never choose a width.
    """
    items = list(over)
    answers: list[Any] = [None] * len(items)
    busy: set[Any] = set()

    async def one(at: int, item: Any) -> None:
        me = asyncio.current_task()
        while True:
            busy.add(me)
            try:
                call = what(item, **kwargs) if callable(what) else ask(what, [item] if isinstance(item, str) else list(item), **kwargs)
                answers[at] = await call
                return
            except NoRoom as refused:
                busy.discard(me)
                if not busy:
                    answers[at] = {"failed": str(refused)}
                    return
                await asyncio.wait(busy, return_when=asyncio.FIRST_COMPLETED)
            except Exception as error:
                answers[at] = {"failed": f"{type(error).__name__}: {error}"}
                return
            finally:
                busy.discard(me)

    await asyncio.gather(*(one(at, item) for at, item in enumerate(items)))
    return answers


class Rounds:
    """A loop the host bounds. ``spent`` is true once the cap, not the work, ended it."""

    def __init__(self, cap: int) -> None:
        self.cap, self.done, self.spent = cap, 0, False

    def __iter__(self) -> Any:
        for number in range(1, self.cap + 1):
            self.done = number
            yield number
        self.spent = True
        print(f"[… stopped after {self.cap} of {self.cap} rounds: rounds cap {self.cap}; what is left is in the result, and the same call again goes on from it]")


@_public
def rounds() -> Rounds:
    """``for _ in rlm.rounds():`` repeats until you ``break``, and at most as often as the host allows.

    Break when a round changes nothing. A loop the cap ended says so in a row, and its ``spent``
    reads true: ``turn = rlm.rounds()``, loop over ``turn``, then read ``turn.spent``.
    """
    from yi.shapes import SCATTER_MAX_ROUNDS  # the one cap, which the plan.scatter_rounds lever pins

    return Rounds(SCATTER_MAX_ROUNDS)


@_public
def places(output: str) -> list[dict[str, Any]]:
    """Each ``path:line`` a check printed, once, with the line that says what failed there.

        rows = rlm.places(c.output)        # [{"path": "src/lib.rs", "line": 9, "text": "error[E0308]: mismatched types"}]

    Reads a compiler's ``--> path:line:col``, a test runner's ``path:line: Error`` and a Python
    ``File "path", line N``. Output with no place in it gives no rows.
    """
    lines, rows, seen = output.splitlines(), [], set()
    for at, text in enumerate(lines):
        for found in PLACE.finditer(text):
            where = (found["quoted"] or found["path"], int(found["at"] or found["line"]))
            if where in seen:
                continue
            seen.add(where)
            said = text.strip()
            if said.startswith("-->"):
                said = next((line.strip() for line in reversed(lines[:at]) if line.strip()), said)
            elif found["quoted"] and at + 1 < len(lines):
                said = lines[at + 1].strip()
            rows.append({"path": where[0], "line": where[1], "text": said})
    return rows


@_public
async def service(name: str, brief: str, restart: int = 3, **kwargs: Any) -> RLMSpawnHandle:
    """Start a service: a child whose ``name`` is its address for as long as this session lives.

    It idles between turns and ``send`` or ``request`` wakes it. A run that crashes (a provider
    error, a dead kernel) is respawned under the same name with its transcript and inbox kept
    and a fresh lease, at most ``restart`` times in ten minutes (the host refuses more than ten
    and counts them in memory, so a restarted host starts the count over); past that, or when
    the parent has no lease left to draw, it reads ``failed`` and the notice says why. Each
    incarnation is billed for its own turns only. The same ``name``
    and ``brief`` again attach to the running service; ``delete_subagent``, ``revoke`` and the
    parent's close end it for good. ``status()`` shows ``service`` and ``incarnation``; a
    message carries the incarnation it was addressed to. ``kwargs`` are ``run``'s, less
    ``name`` and ``isolation``.
    """
    if not isinstance(restart, int) or restart < 0:
        raise ValueError("restart is how many respawns are allowed in ten minutes: 0 or more")
    kwargs = _resolve_context(kwargs)
    payload = {"name": name, "prompt": brief, "restart": restart, "kwargs": kwargs}
    return _spawn_handle_from_payload(await host_request("rlm.service", payload))


def _model_from_payload(payload: Any) -> RLMModel:
    if not isinstance(payload, dict):
        raise RuntimeError("rlm.find_models returned an invalid model entry")
    provider = payload.get("provider")
    model_id = payload.get("id")
    name = payload.get("name")
    selector = payload.get("selector")
    if not all(isinstance(value, str) and value for value in (provider, model_id, name, selector)):
        raise RuntimeError("rlm.find_models returned an invalid model entry")
    cost = payload.get("cost")
    if cost is not None and not isinstance(cost, dict):
        raise RuntimeError("rlm.find_models returned an invalid model cost")
    return RLMModel(provider=provider, id=model_id, name=name, selector=selector, cost=cost)


@_public
async def find_models(query: str = "", limit: int = 8) -> list[RLMModel]:
    """Search a bounded list of models backed by active user credentials, in registry order.

    Each model's ``cost`` is ``{input, output}`` in USD per million tokens, ``None`` when unknown.
    A search that matched more than ``limit`` prints the host's row saying how many it held back
    and the call that lists them all; the list returned is at most the ``limit`` asked for.
    """
    if not isinstance(query, str):
        raise TypeError(f"query must be str, got {type(query).__name__}")
    if not isinstance(limit, int):
        raise TypeError(f"limit must be int, got {type(limit).__name__}")
    payload = await host_request("rlm.find_models", {"query": query, "limit": limit})
    models = payload.get("models")
    if not isinstance(models, list):
        raise RuntimeError("rlm.find_models returned an invalid models list")
    found = [_model_from_payload(model) for model in models]
    cut = payload.get("cut")
    if isinstance(cut, str) and cut:
        print(cut)
    return found


# The host's exit words, read as the roster words ``status()`` and ``wait`` use.
_ROSTER_STATES = {"running": "running", "completed": "finished", "error": "failed"}


def _subagent_from_payload(payload: Any, operation: str = "rlm.list_subagents") -> RLMSubagent:
    if not isinstance(payload, dict):
        raise RuntimeError(f"{operation} returned an invalid subagent entry")
    child_id = payload.get("rlm_child_id")
    active_session_id = payload.get("active_session_id")
    session_id = payload.get("session_id")
    session_name = payload.get("session_name")
    session_dir = payload.get("session_dir")
    status = payload.get("status")
    if not isinstance(child_id, str) or not child_id:
        raise RuntimeError(f"{operation} entry is missing rlm_child_id")
    if active_session_id is not None and not isinstance(active_session_id, str):
        raise RuntimeError(f"{operation} entry has invalid active_session_id")
    if session_id is not None and not isinstance(session_id, str):
        raise RuntimeError(f"{operation} entry has invalid session_id")
    if not isinstance(session_name, str) or not session_name:
        raise RuntimeError(f"{operation} entry is missing session_name")
    if not isinstance(session_dir, str) or not session_dir:
        raise RuntimeError(f"{operation} entry is missing session_dir")
    status = _ROSTER_STATES.get(status, status)
    if status not in _ROSTER_STATES.values():
        raise RuntimeError(f"{operation} entry has invalid status")
    return RLMSubagent(
        rlm_child_id=child_id,
        active_session_id=active_session_id,
        session_id=session_id,
        session_name=session_name,
        session_dir=Path(session_dir),
        status=status,
    )


@_public
async def list_subagents() -> list[RLMSubagent]:
    """List direct RLM children retained by the current parent session.

    Each entry's ``status`` is a ``status()`` state: ``running``, ``finished`` or ``failed``.
    """
    payload = await host_request("rlm.list_subagents")
    entries = payload.get("subagents")
    if not isinstance(entries, list):
        raise RuntimeError("rlm.list_subagents returned an invalid subagents registry")
    return [_subagent_from_payload(entry) for entry in entries]


@_public
async def delete_subagent(target: str | RLMSubagent | RLMSpawnHandle) -> RLMSubagent:
    """Delete one running or retained direct child from the current parent session."""
    if isinstance(target, (RLMSubagent, RLMSpawnHandle)):
        selector = target.rlm_child_id
    elif isinstance(target, str):
        selector = target.strip()
        if not selector:
            raise ValueError("target must not be empty")
    else:
        raise TypeError(
            f"target must be str, RLMSubagent or RLMSpawnHandle, got {type(target).__name__}"
        )
    payload = await host_request("rlm.delete_subagent", {"target": selector})
    return _subagent_from_payload(payload.get("subagent"), "rlm.delete_subagent")


def _mail(target: "str | RLMSubagent", message: str, **options: Any) -> dict[str, Any]:
    if not isinstance(message, str) or not message:
        raise ValueError("message must be a non-empty str")
    selector = target if isinstance(target, str) else target.session_name
    sent = {key: value for key, value in options.items() if value is not None}
    return {"target": selector, "message": message, **sent}


@_public
async def send(
    target: "str | RLMSubagent",
    message: str,
    followup: bool = False,
    *,
    reply_to: str | None = None,
    kind: str | None = None,
    ref: str | None = None,
    conversation: str | None = None,
    deadline_ms: int | None = None,
    tokens: int | None = None,
    deadline_s: int | None = None,
) -> dict[str, Any]:
    """Send one agent message; ``followup=True`` also starts the target's turn.

    A follow-up reaches a child however its run ended, and one you deleted or that ran before this
    Yi was restarted: it is built again from its transcript with the role, tools, walls and model it
    had, in its own checkout if it had one. ``tokens`` and ``deadline_s`` give it new limits, which a
    child that used its limits up needs; they are drawn from this session's own.

    ``target`` is an agent name, ``"parent"``, or ``"all"``. A broadcast returns
    one receipt per target rather than failing whole on the first bad one. Each
    receipt is ``{target, id, state, presented}``: ``state`` says what the host did
    once the message was in the target's inbox, ``queued`` (a running turn will take
    it), ``woken`` (a turn was started on it) or ``inboxed`` (it waits in the
    store; nothing is running to read it), and ``presented`` says when the target's
    model reads it. ``reply_to=<id>`` answers a request: the waiting call returns it
    (``answered``), and a request already answered refuses it. A plain send to a
    child with exactly one question open to you, once you were shown it, is that
    question's answer; before that it stays mail and its receipt carries a ``hint``.
    ``kind`` is ``inform`` (the default), ``progress``, ``failure`` or ``cancel``.
    A body over 16 KiB is refused, never trimmed: ``put`` it and pass
    ``ref="family://<name>"``.

    A root also mails another session by its address, ``"history://<id or name>"``, in any
    repository: the receipt is ``stored``, the letter becomes a todo there, and its reply comes
    back to you the same way. A letter's ``ref`` is a file path or a ``history://`` address,
    since ``family://`` names the reader's own board; a long chain raises ``HopLimit``.
    """
    options = {"reply_to": reply_to, "kind": kind, "ref": ref}
    options.update(conversation=conversation, deadline_ms=deadline_ms, tokens=tokens, deadline_s=deadline_s)
    return await host_request("agent_message.send", _mail(target, message, followup=bool(followup), **options))


@_public
async def request(target: "str | RLMSubagent", message: str, timeout: float = 300.0) -> dict[str, Any]:
    """Send a request and wait for its reply; an idle target is started on it.

    Returns ``{reply, envelope, receipts}``: the reply's text, its whole envelope
    and the request's receipt. Only the target's own
    ``send(sender, text, reply_to=<id>)`` resolves it. RuntimeError when no reply
    came within ``timeout`` seconds; a late reply still lands in your history.
    """
    return await host_request("agent_message.request", _mail(target, message, timeout_ms=_ms(timeout)))


@_public
async def subscribe(
    address: str,
    create: dict[str, Any],
    *,
    filter: str | None = None,
    batch: int | None = None,
    window: float | None = None,
    min_interval: float | None = None,
    retention: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Make a todo from what arrives at ``address``; returns ``{job}``.

    ``address`` is ``clock://<schedule>``, ``channel://<name>`` or a source URI:
    ``exec://<command>?every=30s`` (its exit, ``{ok, exit, output}``, when it changes),
    ``file://<path>`` (its ``{exists, size, mtimeMs}``), or ``<scheme>://…`` for an
    installed ``yi-adapter-<scheme>``. ``create`` is ``{label, note, intent?}``: a match
    appends one todo and wakes you with the messages as data, never as a prompt.
    ``filter`` is ``key=value`` terms joined by ``&`` (``key=a|b`` matches any of them), or
    a substring. A message whose data names a ``thread`` joins the open todo of that thread
    instead of making a new one. At most ``batch`` messages (20) ride one todo, at most one a
    ``window``/``min_interval`` (60 s).
    ``retention`` (``{count}`` or ``{age}`` seconds; 256 messages) is set by the first
    subscription to a source. To wait instead, block a todo ``on`` the address.
    """
    if not isinstance(create, dict) or not isinstance(create.get("label"), str):
        raise TypeError("create must be a dict with a label")
    payload: dict[str, Any] = {
        "address": address,
        "label": create["label"],
        "prompt": create.get("note") or create["label"],
    }
    if "intent" in create:
        payload["intent"] = create["intent"]
    for key, value in (("filter", filter), ("batch", batch)):
        if value is not None:
            payload[key] = value
    for key, seconds in (("windowMs", window), ("minIntervalMs", min_interval)):
        if seconds is not None:
            payload[key] = _ms(seconds)
    if retention is not None:
        kept = {"count": retention.get("count")}
        if retention.get("age") is not None:
            kept["ageMs"] = _ms(retention["age"])
        payload["retention"] = {key: value for key, value in kept.items() if value is not None}
    return await host_request("rlm_heartbeat.create", payload)


@_public
async def subscriptions() -> list[dict[str, Any]]:
    """This session's subscriptions and heartbeats, each ``{id, status, ...}`` as the host stores it."""
    return (await host_request("rlm_heartbeat.list", {})).get("jobs") or []


@_public
async def resume(job: str) -> dict[str, Any]:
    """Resume a paused subscription by ``id``: the remedy a paused adapter's notice names."""
    return await host_request("rlm_heartbeat.update", {"id": job, "status": "resume"})


@_public
async def unsubscribe(job: str) -> dict[str, Any]:
    """Cancel a subscription by ``id``; it stops ticking."""
    return await host_request("rlm_heartbeat.delete", {"id": job})



def _duration(payload: dict[str, Any], key: str, value: float | str) -> None:
    if isinstance(value, str):
        payload[key] = value
    else:
        payload[f"{key}Ms"] = _ms(value)


@_public
async def watch(
    probe: str,
    *,
    every: float | str | None = None,
    success: str | None = None,
    fail: str | None = None,
    fail_probe: str | None = None,
    progress: str | None = None,
    stall: float | str | None = None,
    timeout: float | str | None = None,
    todo: str | None = None,
    label: str | None = None,
    delivery_mode: str | None = None,
) -> dict[str, Any]:
    """Arm a durable multi-hour watcher; returns the created watcher job dict.

    ``every``, ``stall`` and ``timeout`` take seconds or duration strings: a whole number of
    ``ms``, or an amount in ``s``, ``m`` or ``h``, decimals allowed (``"60s"``, ``"1.5m"``, ``"2h"``). Probes poll with zero LLM tokens across disconnects and sleep,
    retrying transient errors and waking the session on success, failure or stall.
    """
    if not isinstance(probe, str) or not probe.strip():
        raise ValueError("probe must be a non-empty command string")
    payload: dict[str, Any] = {"probe": probe}
    if every is not None:
        _duration(payload, "every", every)
    if timeout is not None:
        _duration(payload, "timeout", timeout)
    if stall is not None:
        _duration(payload, "stall", stall)
    for key, value in (
        ("success", success),
        ("fail", fail),
        ("failProbe", fail_probe),
        ("progress", progress),
        ("todo", todo),
        ("label", label),
        ("deliveryMode", delivery_mode),
    ):
        if value is not None:
            payload[key] = value
    reply = await host_request("rlm_watch.create", payload)
    return reply.get("watcher") or reply


@_public
async def watchers() -> list[dict[str, Any]]:
    """List this session's durable watchers as stored by the host."""
    return (await host_request("rlm_watch.list", {})).get("watchers") or []


@_public
async def watcher(job: str) -> dict[str, Any]:
    """Return one durable watcher by ``id``, including its latest probe state and output."""
    reply = await host_request("rlm_watch.show", {"id": job})
    return reply.get("watcher") or reply


@_public
async def check_watcher(job: str) -> dict[str, Any]:
    """Run one immediate probe on watcher ``job`` and return ``{watcher, summary}``."""
    return await host_request("rlm_watch.check", {"id": job})


@_public
async def cancel_watcher(job: str) -> dict[str, Any]:
    """Cancel durable watcher ``job`` by ``id``; it stops polling."""
    return await host_request("rlm_watch.cancel", {"id": job})

@_public
async def receive(timeout: float = 300.0) -> list[dict[str, Any]]:
    """Block until mail for you arrives; returns every envelope not yet shown to you.

    Envelopes come in send order, each ``{id, from, to, kind, conversation, inReplyTo,
    seq, sentAt, body, ref}``; answer a ``request`` with ``send(env["from"], text,
    reply_to=env["id"])``. What this returns is never presented to you again. An empty
    list means ``timeout`` seconds passed; the host clamps it to 1 to 300 seconds. An
    envelope reads by key or attribute::

        for env in await rlm.receive(60):
            print(env["from"], env.body)
    """
    payload = await host_request("rlm.receive", {"timeout_ms": _ms(timeout)})
    envelopes = payload.get("envelopes")
    if not isinstance(envelopes, list):
        raise RuntimeError("rlm.receive returned an invalid envelope list")
    example = 'for env in await rlm.receive(60): print(env["from"], env.body)'
    return [Reply(env, "rlm.receive", example) if isinstance(env, dict) else env for env in envelopes]


@_public
async def followup(target: "str | RLMSubagent", message: str) -> dict[str, Any]:
    """Send and start the target's turn if it is idle (delivered at a boundary if not)."""
    return await send.__wrapped__(target, message, followup=True)


@_public
async def status(name: str | None = None) -> "list[Reply] | Reply":
    """Every child's state as its own records show it (D165).

    Each entry is ``{name, state, note, tools, tokens, cost, idle_s, worktree}`` (``cost`` the
    USD its turns' usage records sum to) with ``state``
    one of ``queued`` (admitted, not yet started), ``running``, ``finished``, ``failed``
    (its run ended badly, ``note`` ending in the call that carries it on; or it sent you a
    ``failure`` of its own while still running),
    ``needs_you`` (it waits on your answer, ``note`` reading ``asks <id>: <question>``:
    reply with ``send(name, text, reply_to=id)``; or it blocked a todo on you),
    ``stuck`` (a repeat break, a length re-drive at rung two or more, a let-go
    intercept, or 16 idle minutes; ``note`` names which) and ``repossession_pending``
    (``revoke`` took its lease back but the stop, settle or record failed; everything it
    held is kept and the host retries). An entry reads by key or attribute. With
    ``name`` (a plan child's todo label names it too) it returns that one child's entry,
    and an unknown name raises NoSuchChild (a KeyError) naming the children there are::

        for m in await rlm.status():
            print(m["name"], m.state)
        if (await rlm.status("counter")).tools >= 1: ...
    """
    payload = await host_request("rlm.status", _quiet({} if name is None else {"name": name}))
    members = payload.get("members")
    if not isinstance(members, list):
        raise RuntimeError("rlm.status returned an invalid member list")
    example = 'for m in await rlm.status(): print(m["name"], m.state)'
    entries = [Reply(member, "rlm.status", example) for member in members if isinstance(member, dict)]
    if name is None:
        return entries
    named = [entry for entry in entries if entry.get("name") == name]
    named = named or [entry for entry in entries if str(entry.get("name")).endswith(f"/{name}")]
    if len(named) == 1:
        return named[0]
    roster = (await host_request("rlm.status", {"quiet": True})).get("members") or []
    known = ", ".join(repr(member.get("name")) for member in roster if isinstance(member, dict))
    raise NoSuchChild(f"no one child named {name!r}; the children are: {known or 'none'}")


@_public
async def list_agents() -> list[dict[str, Any]]:
    """The family this agent can address by name."""
    payload = await host_request("agent_message.list_agents", {})
    agents = payload.get("agents")
    if not isinstance(agents, list):
        raise RuntimeError("agent_message.list_agents returned an invalid roster")
    return agents


@_public
async def wait(timeout: float = 300.0, cursor: int | None = None) -> dict[str, Any]:
    """Block until a child reports or finishes; returns what moved since ``cursor``.

    The reply carries ``cursor`` (pass it back on the next call and no other
    waiter can steal your updates), ``changed`` (the names that moved), ``causes`` (why each moved, by name:
    ``mail``, ``finished``, ``asked``, ``reaped`` and the like), ``counts`` (the whole
    roster's totals by state), and ``states`` and ``notes`` for the members named by
    ``causes``: ``running``, ``finished``, ``failed``, ``needs_you`` or ``stuck``.
    With no cursor the host keeps your last one: the first call
    answers at once with the family as it stands, each later one blocks until a child moves.
    ``state`` says why it returned: ``moved``, ``timeout``, ``asks`` (a child waits on
    your answer, cause ``asks``) or ``settled`` (nothing in the family is live, with
    ``finished`` naming the movers that finished). ``asks`` and ``settled`` return at once, once:
    same state with nothing moved raises RuntimeError naming it, so answer the question, or
    stop waiting on a family with nothing running. The host clamps the timeout and says so
    in the reply (``clamped``). The reply reads by key or attribute::

        r = await rlm.wait(300)
        print(r["state"], r.changed, r.states)
    """
    payload: dict[str, Any] = {"timeout_ms": _ms(timeout)}
    if cursor is not None:
        payload["cursor"] = cursor
    reply = await host_request("rlm.wait", _quiet(payload))
    return Reply(reply, "rlm.wait", 'r = await rlm.wait(300); print(r["state"], r.changed)')


@_public
async def plan_op(
    op: str,
    args: dict[str, Any] | None = None,
    *,
    plan: str | None = None,
    request_id: str | None = None,
    expected_revision: int | None = None,
    artifacts: list[dict[str, str]] | None = None,
) -> dict[str, Any]:
    """Run one op against the host's plan engine and return its reply.

    The same parser and the same engine the JSON plan tool uses; the host
    fixes the actor from the registry this kernel is wired to, so a child
    kernel gets its parent's plan read-only whatever it asks for. ``plan``
    names a plan other than the session's and ``expected_revision`` refuses
    the op if the plan moved under you. Pass your own ``request_id`` to retry
    as the same request; without one each call is minted a new id and is a
    new request. Read ``ok`` in the reply: a refusal is data, not an
    exception; ``plan`` is the plan as it stands. ``artifacts`` are
    ``{media_type, text}`` blobs stored in the plan before the op applies,
    which the op's args then name by sha256 (``help(yi)`` builds them).

        reply = await plan_op("view", {"full": True})
    """
    payload: dict[str, Any] = {
        "request_id": request_id or str(uuid.uuid4()),
        "plan": plan,
        "expected_revision": expected_revision,
        "op": op,
        "args": args,
        "artifacts": artifacts or None,
    }
    return await host_request("plan.op", {k: v for k, v in payload.items() if v is not None})


@_public
async def interrupt(target: "str | RLMSubagent") -> dict[str, Any]:
    """End a child's run and keep its record (``delete_subagent`` reaps instead)."""
    return await host_request("rlm.interrupt", {"target": _worktree_target(target)})


@_public
async def revoke(
    target: "str | RLMSubagent", *, grace_s: float = 30, reason: str = ""
) -> dict[str, Any]:
    """Take a running child's lease back: it is sent a ``cancel`` and has ``grace_s`` to stop.

    A child still running when the grace ends is repossessed: its run is stopped, its
    worktree's work is kept on its branch, the record lands in this session's history and
    ``wait`` stops listing it. One that stops in time keeps its record for ``result``.
    """
    payload = {"target": _worktree_target(target), "grace_ms": int(grace_s * 1000), "reason": reason}
    return await host_request("rlm.revoke", payload)


@_public
async def extend(target: "str | RLMSubagent", *, by_s: float) -> dict[str, Any]:
    """Extend a live local child's work deadline by ``by_s`` seconds.

    The extension is bounded by this session's own remaining clock less the cleanup reserve.
    A child with no deadline, a child that has ended or passed its deadline, and a remote child
    are refused.
    """
    if by_s <= 0:
        raise ValueError("by_s must be positive")
    payload = {"target": _worktree_target(target), "by_ms": int(by_s * 1000)}
    return await host_request("rlm.extend", payload)


@_public
async def result(
    target: "str | RLMSubagent",
    *,
    schema: dict[str, Any] | None = None,
    timeout: float | None = None,
) -> dict[str, Any]:
    """A finished child's answer as data, checked against ``schema`` host-side.

    ``timeout`` waits that many seconds for a child that is still running, by the same wait
    ``RLMSpawnHandle.result`` runs (a ``stuck`` child raises); omitted, a running child raises.
    """
    _check_schema(schema)
    payload: dict[str, Any] = {"target": _worktree_target(target)}
    if schema is not None:
        payload["schema"] = schema
    if timeout is None:
        return _answer(await host_request("rlm.result", payload))
    name = target.name if isinstance(target, RLMSubagent) else payload["target"]
    return await _await_child(name, payload["target"], schema, timeout)


def _worktree_target(target: "str | RLMSubagent") -> str:
    if isinstance(target, RLMSubagent):
        return target.rlm_child_id
    if isinstance(target, str):
        selector = target.strip()
        if not selector:
            raise ValueError("target must not be empty")
        return selector
    raise TypeError(f"target must be str or RLMSubagent, got {type(target).__name__}")


@_public
async def merge_worktree(target: "str | RLMSubagent", *, check: str | None = None) -> dict[str, Any]:
    """Commit an isolated child's work on its branch and merge it into this checkout.

    The child must have finished. The worktree is removed once merged, which is
    also what releases the child for ``delete_subagent``. ``check`` is a shell command
    run in the child's checkout first: red, it answers ``merged: False`` with its
    ``{exit, tail}`` and keeps the work on its branch.
    """
    payload = {"target": _worktree_target(target)}
    if check is not None:
        payload["check"] = check
    return await host_request("rlm.merge_worktree", payload)


@_public
async def discard_worktree(target: "str | RLMSubagent", force: bool = False) -> dict[str, Any]:
    """Throw an isolated child's worktree and branch away without merging.

    A tree cut with uncommitted files is discarded freely while it holds only those files;
    `force=True` drops changes the child made on top of them."""
    return await host_request("rlm.discard_worktree", {"target": _worktree_target(target), "force": force})


_KERNEL_SCHEME = "kernel://"
_OWNER_AGENT = "main"


def _kernel_local_name(url: str) -> str | None:
    """The variable this URL names in this kernel's own namespace, or None.

    Only the plan owner's kernel resolves locally: a child kernel (its session
    dir is a ``sub-`` directory) forwards every ``kernel://`` URL to the host,
    because an elided owner means the plan owner's namespace, not its own.
    """
    if not url.startswith(_KERNEL_SCHEME):
        return None
    session_dir = os.environ.get("RLM_SESSION_DIR", "")
    basename = os.path.basename(os.path.normpath(session_dir)) if session_dir else ""
    if basename.startswith("sub-"):
        return None
    rest = url[len(_KERNEL_SCHEME):]
    owner, slash, variable = rest.partition("/")
    if not slash:
        owner, variable = _OWNER_AGENT, owner
    if owner != _OWNER_AGENT or not variable.isidentifier():
        return None
    return variable


class Page(str):
    """One page of a paged ``fetch``: the text, and where the next page starts (None at the end)."""

    next_offset: int | None = None


@_public
async def fetch(
    url: str, *, as_text: bool = False, offset: int | None = None, limit: int | None = None
) -> Any:
    """Read one addressable URL; a URL names a noun, so a fetch never writes.

    ``kernel://<var>`` and ``kernel://main/<var>`` in the plan owner's kernel
    read this namespace directly and return the live object, with no host
    round trip. Every other URL — ``local://``, ``plan://``, ``history://``,
    ``checkpoint://``, ``mcp://``, another agent's ``kernel://`` — is resolved
    by the host and returns text. Batch reads with ``asyncio.gather``.

    ``offset`` and ``limit`` page a read: bytes of ``local://``, entries of
    ``history://``, chars of another agent's ``kernel://`` repr. A paged read
    returns a ``Page``, a str whose ``next_offset`` continues it until None.
    """
    if not isinstance(url, str) or not url:
        raise TypeError("url must be a non-empty str")
    name = _kernel_local_name(url)
    if name is not None:
        shell = get_ipython() if get_ipython is not None else None
        if shell is None:
            raise RuntimeError(f"{url} reads this kernel's namespace, but no IPython shell is active")
        namespace = shell.user_ns
        if name not in namespace:
            raise KeyError(f"{url} names {name!r}, which is not bound in this kernel")
        return namespace[name]
    # D164: another member's kernel:// returns the object itself (its kernel dills it into
    # the family dir); text on request, or when the host has no family dir to dill into.
    paged = {key: value for key, value in (("offset", offset), ("limit", limit)) if value is not None}
    want_object = url.startswith("kernel://") and not as_text and not paged
    reply = await host_request("fetch", {"url": url, "object": want_object, **paged})
    path = reply.get("path")
    if want_object and isinstance(path, str):
        with open(path, "rb") as handle:
            return _serializer().load(handle)
    text = reply.get("text")
    if not isinstance(text, str):
        raise RuntimeError(f"fetch of {url} returned no text")
    if paged:
        text = Page(text)
        text.next_offset = reply.get("next_offset")
    return text


def _serializer() -> Any:
    try:
        import dill

        return dill
    except ImportError:
        import pickle

        return pickle


FAMILY_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$")


def _family_dir() -> pathlib.Path:
    raw = os.environ.get("RLM_FAMILY_DIR", "")
    if not raw:
        raise RuntimeError("no family directory: RLM_FAMILY_DIR is unset in this kernel")
    return pathlib.Path(raw)


def _member_name() -> str:
    session_dir = os.environ.get("RLM_SESSION_DIR", "")
    base = os.path.basename(session_dir.rstrip("/"))
    return base if base.startswith("sub-") else "main"


@_public
def put(name: str, obj: Any) -> dict[str, Any]:
    """Publish one object on the family blackboard (D164) and return its sidecar.

    The object is dilled to ``<family>/<name>.dill`` with a ``<name>.json`` sidecar
    ``{name, owner, at, bytes, type, serializer}``; any member reads it back with
    ``get(name)`` and the host serves the sidecar at ``family://<name>``. A large
    result comes home this way, never through the transcript. A reader or worker has no
    kernel and sees only the sidecar at ``family://``; give it a computed value through
    ``context_keys``.
    """
    if not isinstance(name, str) or not FAMILY_NAME.match(name):
        raise ValueError("a blackboard name is a plain file-safe token, e.g. 'shard_auth'")
    directory = _family_dir()
    try:
        directory.mkdir(parents=True, exist_ok=True)
        return _put(directory, name, obj)
    except PermissionError as error:
        raise PermissionError(
            f"rlm.put({name!r}) cannot write the family board here ({error.strerror or error}): "
            "this kernel is contained. Write the value as JSON to a file in the workspace and pass "
            "local://<path> to the member that needs it; it reads it with rlm.fetch."
        ) from error


def _put(directory: Path, name: str, obj: Any) -> dict[str, Any]:
    serializer = _serializer()
    target = directory / f"{name}.dill"
    # Invariant: both files are staged before either is renamed, so a put that fails while
    # writing leaves `get`, `ls` and family:// all on the previous pair.
    staged: list[tuple[Path, Path]] = []
    try:
        staged.append((_stage(target, lambda handle: serializer.dump(obj, handle)), target))
        sidecar = {
            "name": name,
            "owner": _member_name(),
            "at": time.time(),
            "bytes": staged[0][0].stat().st_size,
            "type": type(obj).__name__,
            "serializer": serializer.__name__,
        }
        encoded = json.dumps(sidecar).encode()
        sidecar_path = directory / f"{name}.json"
        staged.append((_stage(sidecar_path, lambda handle: handle.write(encoded)), sidecar_path))
        for tmp, path in staged:
            os.replace(tmp, path)
    except BaseException:
        for tmp, _ in staged:
            tmp.unlink(missing_ok=True)
        raise
    return sidecar


def _stage(path: Path, write: Any) -> Path:
    """Write a per-process tmp beside ``path`` for the caller to rename over it."""
    tmp = path.with_name(f"{path.name}.tmp-{os.getpid()}")
    # Incident: a family member could plant a symlink at this predictable name, and open(..., "wb")
    # wrote through it to a file outside the board; O_EXCL|O_NOFOLLOW refuses any planted entry.
    tmp.unlink(missing_ok=True)
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    try:
        with os.fdopen(fd, "wb") as handle:
            write(handle)
    except BaseException:
        tmp.unlink(missing_ok=True)
        raise
    return tmp


@_public
def get(name: str) -> Any:
    """Read one blackboard object back; ``KeyError`` names a missing entry."""
    if not isinstance(name, str) or not FAMILY_NAME.match(name):
        raise ValueError("a blackboard name is a plain file-safe token, e.g. 'shard_auth'")
    target = _family_dir() / f"{name}.dill"
    if not target.exists():
        raise KeyError(f"no blackboard entry {name!r}; rlm.ls() lists what members put")
    with open(target, "rb") as handle:
        return _serializer().load(handle)


@_public
def ls() -> list[dict[str, Any]]:
    """Every blackboard sidecar, oldest first."""
    directory = _family_dir()
    if not directory.is_dir():
        return []
    entries = []
    for sidecar in directory.glob("*.json"):
        try:
            entries.append(json.loads(sidecar.read_text()))
        except (OSError, ValueError):
            continue
    entries.sort(key=lambda entry: entry.get("at", 0))
    return entries


class BashHandle:
    """One backgrounded shell command; this handle owns the host-side job.

    ``await h`` waits for exit and returns the final report (``command``,
    ``output``, ``exit_code``, ``killed``); ``await h.kill()`` stops the job
    first and returns the same report. Both release the host-side job, so a
    handle needs no manual cleanup. ``await h`` has no deadline of its own —
    it polls in short host round trips, so wrap ``h.wait()`` in
    ``asyncio.wait_for`` (or ``asyncio.timeout``) when one is needed.
    """

    def __init__(self, command: str, tree: str | None = None) -> None:
        if not isinstance(command, str) or not command.strip():
            raise ValueError("command must be a non-empty str")
        self._command = command
        self._payload: dict[str, Any] = {"command": command, **({"tree": tree} if tree else {})}
        self._cursor = 0
        self._report: dict[str, Any] | None = None
        try:
            loop = asyncio.get_running_loop()
        except RuntimeError:
            self._spawn: asyncio.Future[dict[str, Any]] | None = None
        else:
            self._spawn = asyncio.ensure_future(host_request("exec.spawn", self._payload), loop=loop)

    async def _id(self) -> int:
        if self._spawn is None:
            self._spawn = asyncio.ensure_future(host_request("exec.spawn", self._payload))
        reply = await asyncio.shield(self._spawn)
        job = reply.get("job_id")
        if not isinstance(job, int):
            raise RuntimeError("exec.spawn returned an invalid job_id")
        return job

    @_handed_out
    async def tail(self) -> str:
        """New output since the last ``tail``; a released job's output lives on its report."""
        if self._report is not None:
            return ""
        chunk = await host_request("exec.tail", {"job_id": await self._id(), "cursor": self._cursor})
        next_cursor = chunk.get("next")
        if isinstance(next_cursor, int):
            self._cursor = next_cursor
        text = chunk.get("text")
        text = text if isinstance(text, str) else ""
        dropped = chunk.get("dropped")
        if isinstance(dropped, int) and dropped > 0:
            return f"[... {dropped} bytes trimmed from the front ...]\n{text}"
        return text

    @_handed_out
    async def poll(self) -> dict[str, Any]:
        """A snapshot — ``running``, ``exit_code``, ``killed`` — that never waits."""
        if self._report is not None:
            return {
                "running": False,
                "exit_code": self._report.get("exit_code"),
                "killed": self._report.get("killed", False),
            }
        return await host_request("exec.poll", {"job_id": await self._id()})

    @_handed_out
    async def kill(self) -> dict[str, Any]:
        """Stop the job if it still runs, release it, and return the final report."""
        if self._report is None:
            await host_request("exec.kill", {"job_id": await self._id()})
        return await self.wait(poll=0.05)

    @_handed_out
    async def wait(self, poll: float = 0.5) -> dict[str, Any]:
        """Wait for exit, release the host-side job, and return the final report."""
        while self._report is None:
            status = await self.poll()
            if self._report is not None:
                break
            if not status.get("running"):
                self._report = await host_request("exec.release", {"job_id": await self._id()})
                break
            await asyncio.sleep(poll)
        return self._report

    def __await__(self):
        return self.wait().__await__()

    def __repr__(self) -> str:
        if self._report is None:
            return f"BashHandle(command={self._command!r}, live)"
        return (
            f"BashHandle(command={self._command!r}, released, "
            f"exit_code={self._report.get('exit_code')!r}, killed={self._report.get('killed')!r})"
        )

    def __del__(self) -> None:
        spawn = getattr(self, "_spawn", None)
        if getattr(self, "_report", None) is not None or spawn is None:
            return

        async def _reap() -> None:
            try:
                job = (await asyncio.shield(spawn)).get("job_id")
                if isinstance(job, int):
                    await host_request("exec.kill", {"job_id": job})
                    await host_request("exec.release", {"job_id": job})
            except Exception:
                pass

        try:
            asyncio.get_running_loop().create_task(_reap())
        except RuntimeError:
            pass


class Tree:
    """A named set of files you can fork, diff, check, merge and throw away, committed or not.

    ``rlm.tree()`` is this session's own. ``f = await t.fork("fix")`` copies its files, uncommitted
    ones included, cheaply. ``rlm.run(brief, tree=f)`` gives a child that tree, and ``h.tree`` reads
    any worktree child's. A name is a label, never a path.
    """

    def __init__(self, name: str = "self", next: str = "", base: str | None = None) -> None:
        self.name, self.next, self.base = name, next, base

    async def __aenter__(self) -> "Tree":
        return self

    async def __aexit__(self, *_: Any) -> None:
        """``async with await t.fork() as f:`` discards ``f`` when the block ends, however it ends."""
        await self.discard()

    def __str__(self) -> str:
        return self.name

    def __repr__(self) -> str:
        head = f"Tree({self.name!r})"
        return f"{head}\n{self.next}" if self.next else head

    async def _ask(self, verb: str, **fields: Any) -> dict[str, Any]:
        sent = {key: value for key, value in fields.items() if value is not None}
        return await host_request(f"tree.{verb}", {"tree": self.name, **sent})

    @_handed_out
    async def fork(self, name: str | None = None, *, at: str | None = None, carry: list[str] | None = None) -> "Tree":
        """A new tree from this one, or from ``at``, a tree id from ``t.head()``, cut clean."""
        reply = await host_request("tree.fork", {k: v for k, v in {"from": self.name, "name": name, "at": at, "carry": carry}.items() if v is not None})
        return Tree(reply["name"], reply.get("next", ""), reply.get("base"))

    @_handed_out
    async def head(self) -> str:
        """A tree id naming these files now. Give it to ``fork(at=)``, ``rewind`` or ``diff(against=)``."""
        return (await self._ask("head"))["tree"]

    @_handed_out
    async def log(self, limit: int = 20) -> list[str]:
        """This tree's commits, newest first, one a row."""
        return (await self._ask("log", limit=limit))["rows"]

    @_handed_out
    async def diff(self, against: str | None = None, path: str | None = None) -> Reply:
        """Files changed since the cut, plus ``would_conflict``: the paths a merge into this session
        would stop on, or None if the trial itself failed. ``path`` gives one file's patch."""
        return Reply(await self._ask("diff", against=against, path=path), "t.diff()", "d.files")

    @_handed_out
    async def check(self, cmd: str | None = None, wait_s: float | None = None) -> Reply:
        """``cmd`` on these files in a warm directory: ``state`` is green, red, abstain or running.
        Running means call again with the same ``cmd``; it reads the same run. A red reply has
        ``rows``, each failure's ``path``, ``line`` and ``text``. No ``cmd`` runs the project's
        gate, the command and budget its config names under ``check``."""
        reply = await self._ask("check", cmd=cmd, wait_s=wait_s)
        if reply.get("state") == "red":
            found = places(str(reply.get("output", "")))
            reply["rows"] = found or [{"path": None, "line": None, "text": str(reply.get("output", "")).strip()[-600:]}]
        return Reply(reply, "t.check()", "c.state")

    async def _settled(self, cmd: str | None) -> Reply:
        reply = await self.check(cmd)
        while reply.state == "running":
            reply = await self.check(cmd)
        return reply

    @_handed_out
    async def both(self, cmd: str, paths: list[str]) -> Reply:
        """``cmd`` where only ``paths`` of this tree's change exist, and on this tree. ``proven``
        when the first is red and the second green: the tests in ``paths`` fail without the rest
        of the change and pass with it. ``before`` and ``after`` are the two states."""
        head = await self.head()
        async with await self.fork() as probe:
            await probe.rewind(probe.base)
            await probe.rewind(head, paths)
            before = await probe._settled(cmd)
        after = await self._settled(cmd)
        reply = {"proven": (before.state, after.state) == ("red", "green"), "before": before.state, "after": after.state}
        for state, name in ((before, "before"), (after, "after")):
            if state.state == "abstain":
                reply["why"] = f"{name} could not be judged: {state.get('why')}"
        if after.state == "red":
            reply["rows"] = after.rows
        return Reply(reply, "t.both()", "b.proven")

    @_handed_out
    async def absent(self, names: list[str], skip: list[str] | tuple[str, ...] = (), fold: bool = False) -> Reply:
        """Green when no tracked line of this tree holds any of ``names`` as a whole word; red
        with ``rows``, each place one is still named. ``skip`` is paths left out; ``fold``
        ignores case, for a search and never for a proof."""
        words = " ".join(f"-e {shlex.quote(name)}" for name in names)
        outside = " ".join(shlex.quote(f":!{path}") for path in skip)
        return await self._settled(f"git grep -nIFw{'i' if fold else ''} {words} -- . {outside}; found=$?; [ $found -eq 1 ]")

    @_handed_out
    async def merge(self, *others: Any) -> Reply:
        """Other trees' files into this one, no commit. ``summary`` says how many; one that
        conflicted moved nothing and is named in ``conflicts``."""
        names = [str(getattr(other, "name", other)) for other in others]
        return Reply(await self._ask("merge", others=names), "t.merge()", "m.summary")

    @_handed_out
    async def rewind(self, to: str, paths: list[str] | None = None) -> None:
        """These files back to ``to``, a tree id. ``paths`` limits it. Commits stay where they are."""
        await self._ask("rewind", to=to, paths=paths)

    @_handed_out
    async def discard(self) -> dict[str, Any]:
        """Stop what runs in a free tree and remove it. A child's goes through ``rlm.discard_worktree``."""
        return await self._ask("discard")

    def bash(self, command: str) -> "BashHandle":
        """``bash(command)`` in a free tree: contained, loopback only."""
        return BashHandle(command, tree=self.name)


@_public
def tree(name: "str | Tree" = "self") -> Tree:
    """A tree by name, ``self`` being this session's own. A ``Tree`` is handed back as it is. See ``Tree``."""
    return name if isinstance(name, Tree) else Tree(name)


@_public
def bash(command: str) -> BashHandle:
    """Start a shell command host-side and return its handle without waiting.

    The latency-hiding tool of first resort: ``h = bash("cargo build")``
    overlaps the build with everything else this cell does, then ``await
    h.tail()`` peeks, ``await h.poll()`` checks, ``await h.kill()`` stops,
    and ``await h`` collects. The job runs on the host under its broker —
    never as a kernel-side child process.
    """
    return BashHandle(command)


class _CallableModule(types.ModuleType):
    def __call__(self, prompt: str, **kwargs: Any) -> Any:
        return run(prompt, **kwargs)


sys.modules[__name__].__class__ = _CallableModule

__all__ = [
    *_PUBLIC,
    "BashHandle",
    "NoSuchChild",
    "HopLimit",
    "RLMModel",
    "RLMSpawnHandle",
    "RLMSubagent",
    "McpToolError",
    "McpIntegration",
    "NotEnabled",
]


_LAZY_MCP = {"McpIntegration", "McpToolError", "NotEnabled"}


def __getattr__(name: str) -> Any:
    if name in _LAZY_MCP:
        from . import mcp_base

        return getattr(mcp_base, name)
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
