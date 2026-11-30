"""yi-sdk: drive the Yi coding agent from Python over a private `yi acp` child.

    import yi_sdk as yi
    print(yi.ask("What does this repository do?"))
"""
import json, os, shutil, subprocess, weakref

from ._core import (ALLOW, ALWAYS, DENY, QUEUE, Answer, Ask, ChildUpdate, Core, Denied, Failed, NotYet,
                    Text, ToolCall, ToolEnd, ToolStart, argv)
from ._wire import AgentEvent

__all__ = ["ALLOW", "ALWAYS", "DENY", "AgentEvent", "Answer", "Ask", "ChildUpdate", "Denied", "Failed",
           "NotYet", "Session", "Text", "ToolCall", "ToolEnd", "ToolStart", "Turn", "Yi", "ask", "run", "session"]


def _kill(proc):
    if proc.poll() is None:
        proc.kill()
        proc.wait()


class Pipe:
    """The blocking twin's effects over one child process; the child is killed on every exit path."""

    def __init__(self, args, env, cwd):
        self.proc = subprocess.Popen(args, cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.DEVNULL, text=True, encoding="utf-8", bufsize=1)
        self.reaper = weakref.finalize(self, _kill, self.proc)

    def run(self, gen):
        value = None
        while True:
            try:
                effect = gen.send(value)
            except StopIteration as stop:
                return stop.value
            value = self.do(effect)

    def do(self, effect):
        if effect[0] == "send":
            try:
                self.proc.stdin.write(effect[1] + "\n")
                self.proc.stdin.flush()
                return True
            except (BrokenPipeError, OSError, ValueError):
                return False
        if effect[0] == "read":
            while line := self.proc.stdout.readline():
                try:
                    return json.loads(line)
                except ValueError:
                    continue
            return None
        return effect[1](effect[2])

    def close(self):
        try:
            self.proc.stdin.close()
            self.proc.wait(timeout=10)
        except (OSError, ValueError, subprocess.TimeoutExpired):
            pass
        self.reaper()
        self.proc.stdout.close()


class Yi:
    """The one client object: a hermetic home directory or a specific binary. The module-level
    functions use a default one. The binary is `bin=`, then `YI_BIN`, then `yi` on PATH."""

    def __init__(self, home=None, bin=None):
        self.home, self.bin = home, bin

    def binary(self):
        found = self.bin or os.environ.get("YI_BIN") or shutil.which("yi")
        if not found:
            raise FileNotFoundError("no yi binary: pass Yi(bin=...), set YI_BIN, or put yi on PATH")
        return os.fspath(found)

    def env(self):
        return {**os.environ, **({"HOME": os.fspath(self.home)} if self.home is not None else {})}

    def session(self, id=None, *, last=False, **options):
        return Session(self, id, last, options)

    def run(self, prompt, **options):
        s = self.session(**options)
        try:
            turn = s.start(prompt)
        except BaseException:
            s.close()
            raise
        turn._owner = s
        return turn

    def ask(self, prompt, **options):
        return self.run(prompt, **options).result()


class Session:
    """A root session in its own `yi acp` process: new, or a stored one by id (`last=True` for the
    newest in this directory). A context manager; `close()` reaps the child."""

    def __init__(self, yi, id, last, options):
        self._core = Core(options)
        self._pipe = Pipe(argv(yi.binary(), options), yi.env(), self._core.cwd)
        try:
            self._pipe.run(self._core.open(id, last))
        except BaseException:
            self._pipe.close()
            raise

    @property
    def id(self):
        return self._core.sid

    def start(self, text):
        return Turn(self, self._pipe.run(self._core.start(text)))

    def prompt(self, text):
        return self.start(text).result()

    def queue(self, text):
        raise NotYet(QUEUE)

    def steer(self, text):
        self._pipe.run(self._core.steer(text))

    def cancel(self):
        self._pipe.run(self._core.cancel())

    def close(self):
        try:
            self._pipe.run(self._core.close())
        finally:
            self._pipe.close()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


class Turn:
    """One prompt's run: iterate it for events, steer or cancel it, take its `result()`."""

    def __init__(self, session, state):
        self._session, self._state, self._owner = session, state, None

    def __iter__(self):
        try:
            while (item := self._session._pipe.run(self._session._core.next(self._state))) is not None:
                yield item
        finally:
            if self._state.answer is not None and self._owner:
                self._owner.close()
                self._owner = None

    @property
    def text(self):
        return (event.delta for event in self if isinstance(event, Text))

    def steer(self, text):
        self._session.steer(text)

    def cancel(self):
        self._session.cancel()

    def result(self):
        """The Answer, after the turn ends; every ending makes one and nothing is raised after it."""
        try:
            for _ in self:
                pass
        finally:
            if self._owner:
                self._owner.close()
                self._owner = None
        return self._state.answer


_DEFAULT = Yi()


def _client(options):
    home, binary = options.pop("home", None), options.pop("bin", None)
    return _DEFAULT if home is None and binary is None else Yi(home=home, bin=binary)


def ask(prompt, **options):
    """One question, one Answer: `run(prompt).result()` with the session closed after."""
    return _client(options).ask(prompt, **options)


def run(prompt, **options):
    """The same turn as `ask`, returned while it runs; its session closes when the turn ends."""
    return _client(options).run(prompt, **options)


def session(id=None, *, last=False, **options):
    """A root that stays: a new session, or a stored one by id, or the newest here with `last=True`."""
    return _client(options).session(id, last=last, **options)


from . import aio, testing  # noqa: E402  (both read names defined above)
