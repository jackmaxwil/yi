"""The same surface as `yi_sdk`, with `await`: the protocol core is shared, only the pipes differ.

    import yi_sdk.aio as yi
    print(await yi.ask("What does this repository do?"))
"""
import asyncio, collections, inspect, json, time, weakref

from . import (ALLOW, ALWAYS, DENY, TAIL, AgentEvent, Answer, Ask, AskOption, ChildUpdate, Denied, Failed,
               NotYet, SessionInfo, SessionStats, Text, ToolCall, ToolEnd, ToolStart, kill_group, refused, socket_path,
               timed_out, with_tail)
from . import Yi as _BlockingYi
from ._core import Core, argv

__all__ = ["ALLOW", "ALWAYS", "DENY", "AgentEvent", "Answer", "Ask", "AskOption", "ChildUpdate", "Daemon",
           "Denied", "Failed", "NotYet", "Session", "SessionInfo", "SessionStats", "Text", "ToolCall", "ToolEnd",
           "ToolStart", "Turn", "Yi", "ask", "connect", "run", "session"]


class Pipe:
    """The async twin's effects; a callback may return an awaitable, which is awaited. Lines of any
    length are read, and a finalizer kills a child's process group, or drops a daemon's socket, if
    nothing closed it."""

    def __init__(self, reader, writer, proc=None):
        self.r, self.w, self.proc, self.tail = reader, writer, proc, collections.deque(maxlen=TAIL)
        self.reaper = weakref.finalize(self, kill_group, proc) if proc else weakref.finalize(self, writer.transport.abort)
        self.drain = asyncio.ensure_future(self.keep_tail()) if proc else None

    @classmethod
    async def spawn(cls, args, env, cwd):
        proc = await asyncio.create_subprocess_exec(*args, cwd=cwd, env=env, stdin=asyncio.subprocess.PIPE,
                                                    stdout=asyncio.subprocess.PIPE,
                                                    stderr=asyncio.subprocess.PIPE, start_new_session=True)
        return cls(proc.stdout, proc.stdin, proc)

    @classmethod
    async def connect(cls, path):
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

    async def do(self, effect, deadline=None):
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

    async def run(self, prompt, *, schema=None, **options):
        s = await self.session(**options)
        try:
            turn = await s.start(prompt, schema=schema)
        except BaseException:
            await s.close()
            raise
        turn._owner = s
        return turn

    async def ask(self, prompt, *, schema=None, timeout=None, **options):
        turn = await self.run(prompt, schema=schema, **options)
        try:
            return await turn.result(timeout=timeout)
        except TimeoutError:
            await turn._release()
            raise

    def pipe(self, core):
        return Pipe.spawn(argv(self.binary(), core.options), self.env(), core.cwd)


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
    path = socket_path(socket)
    await (await Pipe.connect(path)).close()
    return Daemon(path)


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

    async def start(self, text, *, schema=None):
        return Turn(self, await self.pipe.run(self._core.start(text, schema)))

    async def prompt(self, text, *, schema=None, timeout=None):
        return await (await self.start(text, schema=schema)).result(timeout=timeout)

    async def stats(self):
        return await self.pipe.run(self._core.stats())

    async def steer(self, text):
        await self.pipe.run(self._core.steer(text))

    async def cancel(self):
        await self.pipe.run(self._core.cancel())

    async def events(self):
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
    home, binary = options.pop("home", None), options.pop("bin", None)
    return Yi(home=home, bin=binary)


def session(id=None, *, last=False, **options):
    return _client(options).session(id, last=last, **options)


async def run(prompt, *, schema=None, **options):
    return await _client(options).run(prompt, schema=schema, **options)


async def ask(prompt, *, schema=None, timeout=None, **options):
    """`(await run(prompt)).result()`, the session closed after."""
    return await _client(options).ask(prompt, schema=schema, timeout=timeout, **options)
