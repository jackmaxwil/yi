"""The same surface as `yi_sdk`, with `await`: the protocol core is shared, only the pipes differ.

    import yi_sdk.aio as yi
    print(await yi.ask("What does this repository do?"))
"""
import asyncio, collections, inspect, json, weakref

from . import (ALLOW, ALWAYS, DENY, TAIL, AgentEvent, Answer, Ask, AskOption, ChildUpdate, Denied, Failed,
               NotYet, Text, ToolCall, ToolEnd, ToolStart, kill_group, with_tail)
from . import Yi as _BlockingYi
from ._core import QUEUE, Core, argv

__all__ = ["ALLOW", "ALWAYS", "DENY", "AgentEvent", "Answer", "Ask", "AskOption", "ChildUpdate", "Denied",
           "Failed", "NotYet", "Session", "Text", "ToolCall", "ToolEnd", "ToolStart", "Turn", "Yi", "ask", "run",
           "session"]


class Pipe:
    """The async twin's effects; a callback may return an awaitable, which is awaited. Lines of any
    length are read, and a finalizer kills the child's process group if nothing closed it."""

    def __init__(self, proc):
        self.proc, self.tail = proc, collections.deque(maxlen=TAIL)
        self.reaper = weakref.finalize(self, kill_group, proc)
        self.drain = asyncio.ensure_future(self.keep_tail())

    @classmethod
    async def spawn(cls, args, env, cwd):
        proc = await asyncio.create_subprocess_exec(*args, cwd=cwd, env=env, stdin=asyncio.subprocess.PIPE,
                                                    stdout=asyncio.subprocess.PIPE,
                                                    stderr=asyncio.subprocess.PIPE, start_new_session=True)
        return cls(proc)

    async def keep_tail(self):
        while line := await self.proc.stderr.readline():
            self.tail.append(line.decode("utf-8", "replace"))

    async def run(self, gen):
        value = None
        while True:
            try:
                effect = gen.send(value)
            except StopIteration as stop:
                return stop.value
            try:
                value = await self.do(effect)
            except (KeyboardInterrupt, asyncio.CancelledError):
                self.reaper()
                raise

    async def line(self):
        buf, out = b"", self.proc.stdout
        while True:
            try:
                return buf + await out.readuntil(b"\n")
            except asyncio.IncompleteReadError as short:
                return buf + short.partial
            except asyncio.LimitOverrunError as long:
                buf += await out.readexactly(long.consumed)

    async def do(self, effect):
        if effect[0] == "send":
            try:
                self.proc.stdin.write((effect[1] + "\n").encode())
                await self.proc.stdin.drain()
                return True
            except (BrokenPipeError, ConnectionResetError, OSError):
                return False
        if effect[0] == "read":
            while line := await self.line():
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

    async def run(self, prompt, **options):
        s = await self.session(**options)
        try:
            turn = await s.start(prompt)
        except BaseException:
            await s.close()
            raise
        turn._owner = s
        return turn

    async def ask(self, prompt, **options):
        return await (await self.run(prompt, **options)).result()


class Session:
    """`await session(...)` or `async with session(...) as s`."""

    def __init__(self, yi, id, last, options):
        self._yi, self._args, self._core, self._pipe = yi, (id, last), Core(options), None
        self._argv = argv(yi.binary(), options)

    async def _open(self):
        self._pipe = await Pipe.spawn(self._argv, self._yi.env(), self._core.cwd)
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

    async def start(self, text):
        return Turn(self, await self.pipe.run(self._core.start(text)))

    async def prompt(self, text):
        return await (await self.start(text)).result()

    async def queue(self, text):
        raise NotYet(QUEUE)

    async def steer(self, text):
        await self.pipe.run(self._core.steer(text))

    async def cancel(self):
        await self.pipe.run(self._core.cancel())

    async def close(self):
        try:
            await self.pipe.run(self._core.close())
        finally:
            await self.pipe.close()


class Turn:
    def __init__(self, session, state):
        self._session, self._state, self._owner = session, state, None

    async def __aiter__(self):
        try:
            while (item := await self._session.pipe.run(self._session._core.next(self._state))) is not None:
                yield item
        finally:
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

    async def result(self):
        try:
            async for _ in self:
                pass
        finally:
            if self._owner:
                owner, self._owner = self._owner, None
                await owner.close()
        return self._state.answer


def _client(options):
    home, binary = options.pop("home", None), options.pop("bin", None)
    return Yi(home=home, bin=binary)


def session(id=None, *, last=False, **options):
    return _client(options).session(id, last=last, **options)


async def run(prompt, **options):
    return await _client(options).run(prompt, **options)


async def ask(prompt, **options):
    """`(await run(prompt)).result()`, the session closed after."""
    return await _client(options).ask(prompt, **options)
