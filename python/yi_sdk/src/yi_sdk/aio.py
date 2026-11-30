"""The same surface as `yi_sdk`, with `await`: the protocol core is shared, only the pipes differ.

    import yi_sdk.aio as yi
    print(await yi.ask("What does this repository do?"))
"""
import asyncio, inspect, json

from . import _client
from ._core import QUEUE, Core, NotYet, Text, argv

__all__ = ["Session", "Turn", "ask", "run", "session"]


class Pipe:
    """The async twin's effects; a callback may return an awaitable, which is awaited."""

    def __init__(self, proc):
        self.proc = proc

    @classmethod
    async def spawn(cls, args, env, cwd):
        proc = await asyncio.create_subprocess_exec(*args, cwd=cwd, env=env, stdin=asyncio.subprocess.PIPE,
                                                    stdout=asyncio.subprocess.PIPE,
                                                    stderr=asyncio.subprocess.DEVNULL, limit=1 << 24)
        return cls(proc)

    async def run(self, gen):
        value = None
        while True:
            try:
                effect = gen.send(value)
            except StopIteration as stop:
                return stop.value
            value = await self.do(effect)

    async def do(self, effect):
        if effect[0] == "send":
            try:
                self.proc.stdin.write((effect[1] + "\n").encode())
                await self.proc.stdin.drain()
                return True
            except (BrokenPipeError, ConnectionResetError, OSError):
                return False
        if effect[0] == "read":
            while line := await self.proc.stdout.readline():
                try:
                    return json.loads(line)
                except ValueError:
                    continue
            return None
        value = effect[1](effect[2])
        return await value if inspect.isawaitable(value) else value

    async def close(self):
        try:
            self.proc.stdin.close()
            await asyncio.wait_for(self.proc.wait(), 10)
        except (OSError, asyncio.TimeoutError):
            pass
        finally:
            if self.proc.returncode is None:
                self.proc.kill()
                await self.proc.wait()


class Session:
    """`await session(...)` or `async with session(...) as s`."""

    def __init__(self, yi, id, last, options):
        self._yi, self._args, self._core, self._pipe = yi, (id, last), Core(options), None
        self._argv = argv(yi.binary(), options)

    async def _open(self):
        self._pipe = await Pipe.spawn(self._argv, self._yi.env(), self._core.cwd)
        try:
            await self._pipe.run(self._core.open(*self._args))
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
    def id(self):
        return self._core.sid

    async def start(self, text):
        return Turn(self, await self._pipe.run(self._core.start(text)))

    async def prompt(self, text):
        return await (await self.start(text)).result()

    async def queue(self, text):
        raise NotYet(QUEUE)

    async def steer(self, text):
        await self._pipe.run(self._core.steer(text))

    async def cancel(self):
        await self._pipe.run(self._core.cancel())

    async def close(self):
        try:
            await self._pipe.run(self._core.close())
        finally:
            await self._pipe.close()


class Turn:
    def __init__(self, session, state):
        self._session, self._state, self._owner = session, state, None

    async def __aiter__(self):
        while (item := await self._session._pipe.run(self._session._core.next(self._state))) is not None:
            yield item
        if self._owner:
            await self._owner.close()
            self._owner = None

    @property
    async def text(self):
        async for event in self:
            if isinstance(event, Text):
                yield event.delta

    async def steer(self, text):
        await self._session.steer(text)

    async def cancel(self):
        await self._session.cancel()

    async def result(self):
        try:
            async for _ in self:
                pass
        finally:
            if self._owner:
                await self._owner.close()
                self._owner = None
        return self._state.answer


def session(id=None, *, last=False, **options):
    yi = _client(options)
    return Session(yi, id, last, options)


async def run(prompt, **options):
    s = await session(**options)
    try:
        turn = await s.start(prompt)
    except BaseException:
        await s.close()
        raise
    turn._owner = s
    return turn


async def ask(prompt, **options):
    """`(await run(prompt)).result()`, the session closed after."""
    return await (await run(prompt, **options)).result()

