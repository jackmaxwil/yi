"""The same surface as `yi_sdk`, with `await`: the protocol core is shared, only the pipes differ.

    import yi_sdk.aio as yi
    print(await yi.ask("What does this repository do?"))
"""
import asyncio, collections, inspect, json, threading, time, weakref

from . import (ALLOW, ALWAYS, DENY, TAIL, AgentEvent, Answer, Ask, AskOption, Busy, CheckRelease, ChildUpdate, Denied, EntriesCut,
               Failed, NotYet, OutsideOnly, SessionInfo, SessionStats, Stored, Text, Tool, ToolCall, ToolEnd, ToolStart, WallRefused, kill_group,
               kill_tree, refused, socket_path, timed_out, tool, with_tail)
from . import Memory as _BlockingMemory
from . import _inside, _own
from . import Yi as _BlockingYi
from ._core import Core, argv
from ._wire import Entry
from . import plan as _plan
from .plan import Plan, PlanError, Reader, Refused, SpecDrift, Stale, Todo, Writer, cmd, contract, example, schema

__all__ = ["ALLOW", "ALWAYS", "DENY", "AgentEvent", "Answer", "Ask", "AskOption", "Busy", "CheckRelease", "ChildUpdate", "Daemon",
           "Denied", "EntriesCut", "Entry", "Failed", "NotYet", "OutsideOnly", "Session", "SessionInfo", "SessionStats", "Stored", "Text", "Tool",
           "ToolCall", "ToolEnd", "ToolStart", "Turn", "WallRefused", "Yi", "ask", "connect", "run", "session", "tool", "Plan",
           "PlanError", "Reader", "Refused", "SpecDrift", "Stale", "Todo", "Writer", "cmd", "contract", "example",
           "schema"]


def _settle(loop, done, lent, args):
    raised = None
    try:
        outcome = (True, lent.invoke(args))
    except BaseException as error:
        outcome, raised = (False, error), None if isinstance(error, Exception) else error
    try:
        loop.call_soon_threadsafe(lambda: done.done() or done.set_result(outcome))
    except RuntimeError:
        # Invariant: the loop closed while the tool ran, so Yi's timeout already failed its call.
        pass
    if raised is not None:
        raise raised


class Pipe:
    """The async twin's effects; a callback may return an awaitable, which is awaited. Lines of any
    length are read, and a finalizer kills a child's process group, or drops a daemon's socket, if
    nothing closed it."""

    def __init__(self, reader, writer, proc=None):
        self.r, self.w, self.proc, self.tail = reader, writer, proc, collections.deque(maxlen=TAIL)
        self.reaper = weakref.finalize(self, kill_group, proc) if proc else weakref.finalize(self, writer.transport.abort)
        self.drain = asyncio.ensure_future(self.keep_tail()) if proc else None
        self.lent = set()

    @classmethod
    async def spawn(cls, args, env, cwd):
        proc = await asyncio.create_subprocess_exec(*args, cwd=cwd, env=env, stdin=asyncio.subprocess.PIPE,
                                                    stdout=asyncio.subprocess.PIPE,
                                                    stderr=asyncio.subprocess.PIPE, start_new_session=True)
        return cls(proc.stdout, proc.stdin, proc)

    @classmethod
    async def connect(cls, path):
        _inside.outside("client")
        try:
            return cls(*await asyncio.open_unix_connection(path))
        except OSError as error:
            raise refused(path, error) from None

    async def keep_tail(self):
        while line := await self.proc.stderr.readline():
            self.tail.append(line.decode("utf-8", "replace"))

    async def run(self, gen, deadline=None):
        value = None
        while True:
            try:
                effect = gen.send(value)
            except StopIteration as stop:
                return stop.value
            try:
                value = await self.do(effect, deadline)
            except (KeyboardInterrupt, asyncio.CancelledError):
                self.reaper()
                raise

    async def line(self):
        buf, out = b"", self.r
        while True:
            try:
                return buf + await out.readuntil(b"\n")
            except asyncio.IncompleteReadError as short:
                return buf + short.partial
            except asyncio.LimitOverrunError as long:
                buf += await out.readexactly(long.consumed)

    async def lend(self, lent, args, reply):
        """A lent tool's call as its own task: an async function is awaited, a sync one runs on a
        daemon thread, since `asyncio.run` joins its executor's threads at exit, a slow tool's too."""
        try:
            if inspect.iscoroutinefunction(lent.fn):
                line = reply(True, await lent.invoke(args))
            else:
                loop, done = asyncio.get_running_loop(), asyncio.get_running_loop().create_future()
                threading.Thread(target=_settle, args=(loop, done, lent, args), daemon=True).start()
                line = reply(*await done)
        except BaseException as error:
            # Invariant: a cancelled or exiting call is answered before it goes on, so Yi never waits it out.
            await asyncio.shield(self.do(("send", reply(False, error))))
            if not isinstance(error, Exception):
                raise
            return
        await self.do(("send", line))

    async def do(self, effect, deadline=None):
        if effect[0] == "lend":
            task = asyncio.ensure_future(self.lend(*effect[1:]))
            self.lent.add(task)
            task.add_done_callback(self.lent.discard)
            return None
        if effect[0] == "send":
            try:
                self.w.write((effect[1] + "\n").encode())
                await self.w.drain()
                return True
            except (BrokenPipeError, ConnectionResetError, OSError):
                return False
        if effect[0] == "read":
            read = self.line if deadline is None else lambda: asyncio.wait_for(self.line(), deadline - time.monotonic())
            while line := await read():
                try:
                    return json.loads(line)
                except ValueError:
                    continue
            return None
        try:
            value = effect[1](effect[2])
            return True, (await value if inspect.isawaitable(value) else value)
        except Exception as error:
            return False, error

    async def close(self):
        if self.proc is None:
            self.w.close()
            self.reaper()
            return
        try:
            self.proc.stdin.close()
            await asyncio.wait_for(self.proc.wait(), 10)
        except (OSError, asyncio.TimeoutError):
            pass
        finally:
            if self.proc.returncode is None:
                self.reaper()
                await self.proc.wait()
            self.drain.cancel()


class Yi(_BlockingYi):
    """The async client object: the same home and binary rules, verbs with `await`."""

    def session(self, id=None, *, last=False, **options):
        return Session(self, id, last, options)

    async def run(self, prompt, *, schema=None, check=None, **options):
        s = await self.session(**options)
        try:
            turn = await s.start(prompt, schema=schema, check=check)
        except BaseException:
            await s.close()
            raise
        turn._owner = s
        return turn

    async def ask(self, prompt, *, schema=None, check=None, timeout=None, **options):
        turn = await self.run(prompt, schema=schema, check=check, **options)
        try:
            return await turn.result(timeout=timeout)
        except TimeoutError:
            await turn._release()
            raise

    def pipe(self, core):
        return Pipe.spawn(argv(self.binary(), core.options), self.env(), core.cwd)

    def kill(self):
        raise NotYet("Yi.kill() is the blocking client's; an async session ends with `await session.kill()`")


class Daemon:
    """The async client of a running `yi serve`; made by [connect]."""

    attached = True

    def __init__(self, socket):
        self.socket = socket

    def pipe(self, core):
        return Pipe.connect(self.socket)

    async def sessions(self):
        core, pipe = Core({}, attached=True), await Pipe.connect(self.socket)
        try:
            await pipe.run(core.hello())
            return await pipe.run(core.listing())
        finally:
            await pipe.close()

    def session(self, id=None, **options):
        return Session(self, id, False, options)


async def connect(socket=None):
    """`yi_sdk.connect` with `await`: raises [Failed] when nothing listens, and never starts a daemon."""
    _inside.outside("connect")
    path = socket_path(socket)
    await (await Pipe.connect(path)).close()
    return Daemon(path)


class Tree:
    """`yi_sdk.Tree`, each verb awaited."""

    def __init__(self, session, name="self", next="", base=None):
        self._session, self.name, self.next, self.base = session, name, next, base

    def __str__(self):
        return self.name

    async def __aenter__(self):
        return self

    async def __aexit__(self, *_):
        await self.discard()

    async def _ask(self, verb, kind, field=None, **fields):
        return await self._session.pipe.run(self._session._core.tree(verb, self.name, fields, kind, field))

    async def fork(self, name=None, *, at=None, carry=None):
        reply = await self._session.pipe.run(self._session._core.tree_fork(self.name, name, at, carry))
        return Tree(self._session, reply.name, reply.next, reply.base)

    async def head(self):
        return await self._ask("head", "String", "tree")

    async def log(self, limit=20):
        return await self._ask("log", "Vec<String>", "rows", limit=limit)

    async def diff(self, against=None, path=None, offset=None):
        return await self._ask("diff", "HostTreeDiff", against=against, path=path, offset=offset)

    async def merge(self, *others):
        return await self._ask("merge", "HostTreeMerge", others=[str(getattr(o, "name", o)) for o in others])

    async def rewind(self, to, paths=None):
        await self._ask("rewind", "HostDone", to=to, paths=paths)

    async def discard(self):
        return await self._ask("discard", "HostTreeDiscard")

    async def check(self, cmd=None, wait_s=None):
        return await self._session.pipe.run(self._session._core.tree_check(self.name, cmd, wait_s))


class Memory(_BlockingMemory):
    """`yi_sdk.Memory`, each verb awaited: the blocking class's calls, run on the async pipe."""


class Session:
    """`await session(...)` or `async with session(...) as s`."""

    def __init__(self, yi, id, last, options):
        self._yi, self._args, self._pipe = yi, (id, last), None
        self._core = Core(options, getattr(yi, "attached", False))
        if not self._core.attached:
            yi.binary()

    async def _open(self):
        self._pipe = await self._yi.pipe(self._core)
        try:
            await self._pipe.run(self._core.open(*self._args))
        except Failed as error:
            await self._pipe.close()
            raise with_tail(error, self._pipe.tail) from None
        except BaseException:
            await self._pipe.close()
            raise
        return self

    def __await__(self):
        return self._open().__await__()

    async def __aenter__(self):
        return await self._open()

    async def __aexit__(self, *exc):
        await self.close()

    @property
    def pipe(self):
        if self._pipe is None:
            raise Failed("this session was never opened: `await` it or use `async with`")
        return self._pipe

    @property
    def id(self):
        return self._core.sid

    @property
    def version(self):
        return self._core.info.get("version")

    async def start(self, text, *, schema=None, check=None):
        return Turn(self, await self.pipe.run(self._core.start(text, schema, check)))

    async def prompt(self, text, *, schema=None, check=None, timeout=None):
        return await (await self.start(text, schema=schema, check=check)).result(timeout=timeout)

    async def queue(self, text):
        return Turn(self, await self.pipe.run(self._core.queue(text)))

    async def stats(self):
        return await self.pipe.run(self._core.stats())

    async def run(self, prompt, **kwargs):
        return await self.pipe.run(self._core.child_run(prompt, kwargs))

    async def wait(self, timeout=300.0, cursor=None):
        return await self.pipe.run(self._core.wait(timeout, cursor))

    async def result(self, target, *, schema=None, timeout=None):
        return await self.pipe.run(self._core.result(target, schema, timeout))

    async def status(self, name=None):
        return await self.pipe.run(self._core.status(name))

    async def list_subagents(self):
        return await self.pipe.run(self._core.list_subagents())

    async def interrupt(self, target):
        return await self.pipe.run(self._core.interrupt(target))

    async def delete_subagent(self, target):
        return await self.pipe.run(self._core.delete_subagent(target))

    async def merge_worktree(self, target, *, check=None):
        return await self.pipe.run(self._core.merge_worktree(target, check))

    async def discard_worktree(self, target, force=False):
        return await self.pipe.run(self._core.discard_worktree(target, force))

    async def revoke(self, target, *, grace_s=30, reason=""):
        return await self.pipe.run(self._core.revoke(target, grace_s, reason))

    async def extend(self, target, *, by_s):
        return await self.pipe.run(self._core.extend(target, by_s))

    async def find_models(self, query="", limit=8):
        return await self.pipe.run(self._core.find_models(query, limit))

    async def service(self, name, brief, restart=3, **kwargs):
        return await self.pipe.run(self._core.service(name, brief, restart, kwargs))

    async def send(self, target, message, followup=False, *, reply_to=None, kind=None, ref=None,
                   conversation=None, deadline_ms=None):
        options = {"reply_to": reply_to, "kind": kind, "ref": ref, "conversation": conversation,
                   "deadline_ms": deadline_ms}
        return await self.pipe.run(self._core.mail(target, message, followup, options))

    async def request(self, target, message, timeout=300.0):
        return await self.pipe.run(self._core.request(target, message, timeout))

    async def receive(self, timeout=300.0):
        return await self.pipe.run(self._core.receive(timeout))

    async def list_agents(self):
        return await self.pipe.run(self._core.list_agents())

    def tree(self, name="self"):
        return _own(self, name) if isinstance(name, Tree) else Tree(self, str(name))

    @property
    def memory(self):
        return Memory(self.pipe.run, self._core)

    async def watchers(self):
        return await self.pipe.run(self._core.host("rlm_watch.list", {}, "Vec<Job>", "watchers"))

    async def watcher(self, job):
        return await self.pipe.run(self._core.job("rlm_watch.show", job, "Job", "watcher"))

    async def cancel_watcher(self, job):
        return await self.pipe.run(self._core.job("rlm_watch.cancel", job, "HostWatchCancelled", None))

    async def subscriptions(self):
        return await self.pipe.run(self._core.host("rlm_heartbeat.list", {}, "Vec<Job>", "jobs"))

    async def watch(self, probe, *, every=None, success=None, fail=None, fail_probe=None, progress=None,
                    stall=None, timeout=None, label=None, delivery_mode=None):
        options = {"every": every, "success": success, "fail": fail, "fail_probe": fail_probe,
                   "progress": progress, "stall": stall, "timeout": timeout,
                   "label": label, "delivery_mode": delivery_mode}
        return await self.pipe.run(self._core.arm_watch(probe, options))

    async def check_watcher(self, job):
        return await self.pipe.run(self._core.job("rlm_watch.check", job, "HostWatchCheck", None))

    async def subscribe(self, address, create, *, filter=None, batch=None, window=None, min_interval=None,
                        retention=None):
        options = {"filter": filter, "batch": batch, "window": window, "min_interval": min_interval,
                   "retention": retention}
        return await self.pipe.run(self._core.subscribe(address, create, options))

    async def heartbeat(self, command):
        return await self.pipe.run(self._core.heartbeat(command))

    async def pause(self, job):
        return await self.pipe.run(self._core.job("rlm_heartbeat.update", job, "Job", "job", status="pause"))

    async def resume(self, job):
        return await self.pipe.run(self._core.job("rlm_heartbeat.update", job, "HostHeartbeat", None, status="resume"))

    async def unsubscribe(self, job):
        return await self.pipe.run(self._core.job("rlm_heartbeat.delete", job, "HostHeartbeatDeleted", None))

    async def goal(self):
        return await self.pipe.run(self._core.host("goal.get", {}, "Goal"))

    async def goal_create(self, objective, *, token_budget, check=None, check_timeout_ms=None):
        return await self.pipe.run(self._core.goal_create(objective, token_budget, check, check_timeout_ms))

    async def goal_update(self, status):
        return await self.pipe.run(self._core.goal_update(status))

    async def plan_op(self, op, args=None, *, plan=None, request_id=None, expected_revision=None, artifacts=None):
        return await self.pipe.run(self._core.plan_op(op, args, plan, request_id, expected_revision, artifacts))

    async def plan(self, goal, request_id=None):
        """`yi_sdk.Session.plan`; each method of the plan it returns is awaited."""
        return await self.pipe.run(_plan.opened(self.pipe.run, self._core, goal, request_id))

    async def attach_plan(self, plan_id=None):
        return await self.pipe.run(_plan.attached(self.pipe.run, self._core, plan_id))

    async def resume_plan(self, plan_id):
        return await self.pipe.run(_plan.resumed(self.pipe.run, self._core, plan_id))

    async def compact_status(self):
        return await self.pipe.run(self._core.host("compact.status", {}, "HostCompactStatus"))

    async def steer(self, text):
        await self.pipe.run(self._core.steer(text))

    async def cancel(self):
        await self.pipe.run(self._core.cancel())

    async def events(self, since=None):
        if since is not None:
            feed = await self.pipe.run(self._core.entries(since))
            try:
                while (item := await self.pipe.run(self._core.stored(feed))) is not None:
                    yield item
            finally:
                self._core.unfeed(feed)
            return
        self._core.tailing = True
        try:
            while (item := await self.pipe.run(self._core.tail())) is not None:
                yield item
        finally:
            self._core.tailing = False

    async def pending(self):
        return await self.pipe.run(self._core.pending())

    async def close(self):
        try:
            await self.pipe.run(self._core.close())
        finally:
            await self.pipe.close()

    async def kill(self):
        proc = self.pipe.proc
        try:
            if proc is not None and proc.returncode is None:
                # The listing and the grace wait block, so they run off the event loop.
                await asyncio.to_thread(kill_tree, proc.pid, lambda: proc.returncode is None, proc.stdin.close)
        finally:
            self.pipe.reaper()
            # A killed session is over even while a process outside its tree still holds the pipe's other end.
            self.pipe.r.feed_eof()
        await self.pipe.close()

    @property
    def exit_code(self):
        return None if self.pipe.proc is None else self.pipe.proc.returncode


class Cell(Session):
    """A kernel cell's own session inside Yi: nothing to open or close, every verb on the host channel."""

    attached = True

    def __init__(self, ask):
        super().__init__(self, None, False, {})
        self._pipe = _inside.Channel(ask)

    async def _open(self):
        return self


class Turn:
    def __init__(self, session, state):
        self._session, self._state, self._owner = session, state, None

    def __aiter__(self):
        return self._events(None)

    async def _events(self, deadline):
        try:
            while (item := await self._session.pipe.run(self._session._core.next(self._state), deadline)) is not None:
                yield item
        except TimeoutError:
            raise
        except BaseException:
            await self._release()
            raise
        await self._release()

    async def _release(self):
        if self._owner:
            owner, self._owner = self._owner, None
            await owner.close()

    @property
    async def text(self):
        async for event in self:
            if isinstance(event, Text):
                yield event.delta

    async def queue(self, text):
        return await self._session.queue(text)

    async def steer(self, text):
        await self._session.pipe.run(self._session._core.steer(text, self._state))

    async def cancel(self):
        await self._session.pipe.run(self._session._core.cancel(self._state))

    async def result(self, *, timeout=None):
        deadline = None if timeout is None else time.monotonic() + timeout
        try:
            async for _ in self._events(deadline):
                pass
        except TimeoutError:
            raise timed_out(timeout, self._session._core, self._state) from None
        return self._state.answer


def _client(options):
    return Yi(home=options.pop("home", None), bin=options.pop("bin", None), env=options.pop("env", None))


def session(id=None, *, last=False, **options):
    """Outside Yi, a private `yi acp`; in a cell of Yi's kernel, that cell's own session."""
    if (ask := _inside.channel()) is None:
        return _client(options).session(id, last=last, **options)
    _inside.bare(id, last, options)
    return Cell(ask)


async def run(prompt, *, schema=None, check=None, **options):
    _inside.outside("run")
    return await _client(options).run(prompt, schema=schema, check=check, **options)


async def ask(prompt, *, schema=None, check=None, timeout=None, **options):
    """`(await run(prompt)).result()`, the session closed after."""
    _inside.outside("ask")
    return await _client(options).ask(prompt, schema=schema, check=check, timeout=timeout, **options)
