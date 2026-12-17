"""yi-sdk: drive the Yi coding agent from Python over a private `yi acp` child, or join a running
`yi serve` with `connect()`.

    import yi_sdk as yi
    print(yi.ask("What does this repository do?"))
"""
import collections, json, os, queue, shutil, signal, socket as sockets, subprocess, threading, time, warnings, weakref

from ._core import (ALLOW, ALWAYS, DENY, WALL_REFUSALS, Answer, Ask, AskOption, Busy, ChildUpdate, Core, Denied, EntriesCut,
                    Failed, NotYet, SessionInfo, Stored, Text, Tool, ToolCall, ToolEnd, ToolStart, WallRefused, argv, tool)
from . import _inside
from ._inside import OutsideOnly
from ._version import VERSION as __version__
from ._wire import AgentEvent, CheckLine as CheckRelease, Entry, SessionStats
from . import plan as _plan
from .plan import Plan, PlanError, Reader, Refused, SpecDrift, Stale, Todo, Writer, cmd, contract, example, schema

__all__ = ["ALLOW", "ALWAYS", "DENY", "AgentEvent", "Answer", "Ask", "AskOption", "Busy", "CheckRelease", "ChildUpdate", "Daemon",
           "Denied", "EntriesCut", "Entry", "Failed", "NotYet", "OutsideOnly", "Session", "SessionInfo", "SessionStats", "Stored", "Text", "Tool",
           "ToolCall", "ToolEnd", "ToolStart", "Turn", "WallRefused", "Yi", "ask", "connect", "run", "session", "tool", "Plan",
           "PlanError", "Reader", "Refused", "SpecDrift", "Stale", "Todo", "Writer", "cmd", "contract", "example",
           "schema"]
TAIL = 40


def kill_group(proc):
    """Last resort: the child leads its own process group (its kernel and tools are in it)."""
    if proc.returncode is None:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass


def _table(secs):
    """{pid: (parent, group, session, start)} for every process, or None when they cannot be listed within `secs`.
    Linux's /proc holds them whether or not `ps` is installed (the CI image ships none); elsewhere `ps` lists them."""
    if os.path.isdir("/proc/self"):
        table = {}
        for name in filter(str.isdigit, os.listdir("/proc")):
            try:
                with open(f"/proc/{name}/stat", encoding="utf-8", errors="replace") as stat:
                    # Invariant: the command name may hold spaces and parentheses, so the fields start after the last ')'.
                    cells = stat.read().rpartition(")")[2].split()
                table[int(name)] = (int(cells[1]), int(cells[2]), int(cells[3]), cells[19])
            except (OSError, IndexError, ValueError):
                continue
        return table or None
    try:
        done = subprocess.run(["ps", "-axo", "pid=,ppid=,pgid=,lstart="], capture_output=True, text=True, timeout=secs)
    except (OSError, subprocess.SubprocessError):
        return None
    table = {}
    for row in done.stdout.splitlines():
        cells = row.split(None, 3)
        try:
            table[int(cells[0])] = (int(cells[1]), int(cells[2]), os.getsid(int(cells[0])), cells[3].strip())
        except (OSError, IndexError, ValueError):
            continue
    return table if done.returncode == 0 and table else None


def _groups(pid, known, ends):
    """The groups holding the child's processes now, or None when they cannot be listed before `ends`. A process is the
    child's when it is in the child's session, below the child, or below one seen so (same pid, same start)."""
    left = ends - time.monotonic()
    table = _table(min(left, 5)) if left > 0 else None
    if table is None:
        return None
    # Invariant: a process the child started keeps its session when it is re-parented; only `setsid` leaves it.
    ours = {p for p, (_, _, session, start) in table.items() if p == pid or session == pid or known.get(p) == start}
    while found := {p for p, (parent, _, _, _) in table.items() if parent in ours and p not in ours}:
        ours |= found
    known.update((p, table[p][3]) for p in ours)
    return {table[p][1] for p in ours} - {0, 1, os.getpgrp()}


def kill_tree(pid, alive, ask, grace=2.0, bound=10.0):
    """`ask` the child to stop (Yi takes its tools' groups down on stdin's end, not on SIGTERM), then kill what is
    left of every group its processes are in: Yi's bash tool runs each command in a group of its own."""
    ends, known, held, groups = time.monotonic() + grace + bound, {}, set(), set()
    try:
        # The tree is learnt while the child lives: one that exits within the grace leaves no parent link to walk.
        first = _groups(pid, known, ends)
        try:
            ask()
        except (OSError, ValueError):
            pass
        quits = time.monotonic() + grace
        while alive() and time.monotonic() < quits:
            time.sleep(0.05)
        # Incident: a process spawned between the listing and the kill held the child's pipe for ten minutes. Every
        # group found is stopped, and the processes listed again, until a listing finds no new group; then all die.
        while (groups := _groups(pid, known, ends)) and (fresh := groups - held):
            for group in fresh:
                _signal(group, signal.SIGSTOP)
            held |= fresh
        if first is None or groups is None:
            warnings.warn("kill: the child's processes could not be listed in time (`ps -axo pid=,ppid=,pgid=,lstart=`"
                          " or /proc), so only the groups already found and its own were killed", stacklevel=3)
    finally:
        # Invariant: a group is signalled only while a listing shows one of the child's processes in it; a stopped
        # process never outlives this call, whatever stopped the listing.
        for group in held | {pid}:
            _signal(group, signal.SIGKILL)


def _signal(group, sig):
    try:
        os.killpg(group, sig)
    except (ProcessLookupError, PermissionError):
        pass


def _end(pipe):
    try:
        if pipe.proc is not None and pipe.proc.poll() is None:
            kill_tree(pipe.proc.pid, lambda: pipe.proc.poll() is None, pipe.proc.stdin.close)
    finally:
        pipe.reaper()
        # A killed session is over even while a process outside its tree still holds the pipe's other end.
        pipe.lines.put(None)


def _reap(proc):
    kill_group(proc)
    if isinstance(proc, subprocess.Popen):
        proc.wait()


def hang_up(sock):
    """Shut the socket down, not only close it: a reader made by `makefile` keeps a closed one open."""
    try:
        sock.shutdown(sockets.SHUT_RDWR)
    except OSError:
        pass
    sock.close()


def _read_lines(stream, lines):
    """The reader thread: holds only the stream and the queue, so a dropped Pipe is still reaped."""
    try:
        for line in stream:
            lines.put(line)
    except (OSError, ValueError):
        pass
    lines.put(None)


def timed_out(timeout, core, state):
    return TimeoutError(f"result(timeout={timeout}): the turn still waits for {core.waiting(state)}; it is still "
                        "live, so call result() again to keep waiting")


def with_tail(error, tail):
    said = "".join(tail).strip()
    told = f"{error}; yi acp said: {said}" if said else str(error)
    kind = WallRefused if any(mark in told for mark in WALL_REFUSALS) else Failed
    return kind(told, getattr(error, "answer", None))


def socket_path(socket=None):
    """The daemon's socket as `yi` resolves it: `--socket`, else `$HOME/.yi/daemon.sock`."""
    return os.fspath(socket) if socket is not None else os.path.join(os.environ.get("HOME", ""), ".yi", "daemon.sock")


def refused(path, error):
    return Failed(f"no yi daemon listens on {path} ({error.strerror or error}): start one with "
                  f"`yi serve --socket {path}`; yi-sdk never starts one")


class Pipe:
    """The blocking twin's effects over one stream: a child process, killed on every exit path (it
    runs in its own session, so a Ctrl-C reaches the program, which kills it and re-raises), or a
    daemon's socket, which is only closed."""

    def __init__(self, r, w, proc=None, sock=None):
        self.r, self.w, self.proc, self.sock = r, w, proc, sock
        self.tail, self.lines, self.writing = collections.deque(maxlen=TAIL), queue.Queue(), threading.Lock()
        self.reader = threading.Thread(target=_read_lines, args=(r, self.lines), daemon=True)
        self.reader.start()
        self.drain = None
        if proc is not None:
            self.drain = threading.Thread(target=self.tail.extend, args=(proc.stderr,), daemon=True)
            self.drain.start()
        self.reaper = weakref.finalize(self, _reap, proc) if proc is not None else weakref.finalize(self, hang_up, sock)

    @classmethod
    def spawn(cls, args, env, cwd):
        proc = subprocess.Popen(args, cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, text=True, encoding="utf-8", errors="replace",
                                bufsize=1, start_new_session=True)
        return cls(proc.stdout, proc.stdin, proc=proc)

    @classmethod
    def connect(cls, path):
        _inside.outside("client")
        sock = sockets.socket(sockets.AF_UNIX)
        try:
            sock.connect(path)
        except OSError as error:
            sock.close()
            raise refused(path, error) from None
        return cls(sock.makefile("r", encoding="utf-8", errors="replace"), sock.makefile("w", encoding="utf-8"),
                   sock=sock)

    def run(self, gen, deadline=None):
        value = None
        while True:
            try:
                effect = gen.send(value)
            except StopIteration as stop:
                return stop.value
            try:
                value = self.do(effect, deadline)
            except KeyboardInterrupt:
                self.reaper()
                raise

    def write(self, line):
        try:
            with self.writing:
                self.w.write(line + "\n")
                self.w.flush()
            return True
        except (BrokenPipeError, OSError, ValueError):
            return False

    def lend(self, lent, args, reply):
        """A lent tool's call on its own thread: the reader goes on, and a raise is a failed result;
        a KeyboardInterrupt or SystemExit is answered too, then raised on."""
        try:
            self.write(reply(True, lent.invoke(args)))
        except BaseException as error:
            self.write(reply(False, error))
            if not isinstance(error, Exception):
                raise

    def do(self, effect, deadline=None):
        if effect[0] == "send":
            return self.write(effect[1])
        if effect[0] == "lend":
            threading.Thread(target=self.lend, args=effect[1:], daemon=True).start()
            return None
        if effect[0] == "read":
            while True:
                try:
                    line = self.lines.get(timeout=None if deadline is None else max(0, deadline - time.monotonic()))
                except queue.Empty:
                    raise TimeoutError from None
                if line is None:
                    self.lines.put(None)
                    return None
                try:
                    return json.loads(line)
                except ValueError:
                    continue
        try:
            return True, effect[1](effect[2])
        except Exception as error:
            return False, error

    def close(self):
        try:
            self.w.close()
            if self.proc is not None:
                self.proc.wait(timeout=10)
        except (OSError, ValueError, subprocess.TimeoutExpired):
            pass
        self.reaper()
        # Incident: closing a stream a reader thread blocks on waits for that read, which a process outliving the child
        # held for ten minutes; such a stream and its daemon thread are left open, leaked until that holder exits.
        if self.drain is not None:
            self.drain.join(timeout=5)
            if not self.drain.is_alive():
                self.proc.stderr.close()
        self.reader.join(timeout=5)
        if not self.reader.is_alive():
            self.r.close()


class Yi:
    """The one client object: a hermetic home directory or a specific binary. The module-level
    functions use a default one. The binary is `bin=`, then `YI_BIN`, then `yi` on PATH; `env=` is the
    child's whole environment (this program's when None), and `home=` still sets its HOME."""

    def __init__(self, home=None, bin=None, env=None):
        self.home, self.bin, self.environ = home, bin, env
        self._held, self._lock, self._killed = weakref.WeakSet(), threading.Lock(), False

    def binary(self):
        """An absolute path, resolved against this program's working directory: `Popen` would resolve
        a relative one inside the session's, which may be a repository that is not the program's.
        Every client that starts a `yi acp` finds it here, so a kernel cell is refused here too."""
        _inside.outside("client")
        given = self.bin or os.environ.get("YI_BIN")
        found = os.path.abspath(os.fspath(given)) if given else shutil.which("yi")
        if not found:
            raise FileNotFoundError("no yi binary: pass Yi(bin=...), set YI_BIN, or put yi on PATH")
        if not os.path.isabs(found):
            raise FileNotFoundError(f"PATH found yi at the relative path {found!r}; give an absolute bin=")
        return found

    def env(self):
        return {**(os.environ if self.environ is None else self.environ),
                **({"HOME": os.fspath(self.home)} if self.home is not None else {})}

    def pipe(self, core):
        with self._lock:
            if self._killed:
                raise Failed("this client was killed, so it opens no session")
            pipe = Pipe.spawn(argv(self.binary(), core.options), self.env(), core.cwd)
            self._held.add(pipe)
        return pipe

    def kill(self):
        """End every session this client started, one still opening or closing included, and open no more:
        from another thread, it bounds a whole session's life, where `timeout=` bounds only a turn."""
        with self._lock:
            self._killed, held = True, list(self._held)
        for pipe in held:
            _end(pipe)

    def session(self, id=None, *, last=False, **options):
        return Session(self, id, last, options)

    def run(self, prompt, *, schema=None, check=None, **options):
        s = self.session(**options)
        try:
            turn = s.start(prompt, schema=schema, check=check)
        except BaseException:
            s.close()
            raise
        turn._owner = s
        return turn

    def ask(self, prompt, *, schema=None, check=None, timeout=None, **options):
        """`timeout=` raises TimeoutError and closes the session: an ask leaves no turn to wait on."""
        turn = self.run(prompt, schema=schema, check=check, **options)
        try:
            return turn.result(timeout=timeout)
        except TimeoutError:
            turn._release()
            raise


class Daemon:
    """A client of a running `yi serve`: its sessions are shared with every other client, a
    person's console included. Made by [connect]."""

    attached = True

    def __init__(self, socket):
        self.socket = socket

    def pipe(self, core):
        return Pipe.connect(self.socket)

    def sessions(self):
        """The daemon's sessions as [SessionInfo] rows: live ones and those its ledger remembers."""
        core, pipe = Core({}, attached=True), Pipe.connect(self.socket)
        try:
            pipe.run(core.hello())
            return pipe.run(core.listing())
        finally:
            pipe.close()

    def session(self, id=None, **options):
        """Join a session by id, or by the name the daemon lists, or open a new one (in `cwd=`, else
        here). Closing it detaches: the session, its worker and any run go on."""
        return Session(self, id, False, options)


def connect(socket=None):
    """A [Daemon] client for the `yi serve` listening on `socket` (default `$HOME/.yi/daemon.sock`).
    Raises [Failed] naming how to start one when nothing listens; it never starts a daemon."""
    path = socket_path(socket)
    Pipe.connect(path).close()
    return Daemon(path)


def _own(session, tree):
    if tree._session is not session:
        raise ValueError(f"Tree {tree.name!r} belongs to another session; a session reaches only its own "
                         "forks: fork it from this session's tree()")
    return tree


class Tree:
    """The kernel's `Tree`: fork, diff, check, merge, rewind and discard a named set of files.
    `both` and `absent`, which the kernel builds on `check` in its own cell, are not here."""

    def __init__(self, session, name="self", next="", base=None):
        self._session, self.name, self.next, self.base = session, name, next, base

    def __str__(self):
        return self.name

    def __enter__(self):
        return self

    def __exit__(self, *_):
        """`with session.tree().fork() as f:` discards `f` when the block ends, however it ends."""
        self.discard()

    def _ask(self, verb, kind, field=None, **fields):
        return self._session._pipe.run(self._session._core.tree(verb, self.name, fields, kind, field))

    def fork(self, name=None, *, at=None, carry=None):
        """A new tree from this one, or from `at`, a tree id from `head()`, cut clean."""
        reply = self._session._pipe.run(self._session._core.tree_fork(self.name, name, at, carry))
        return Tree(self._session, reply.name, reply.next, reply.base)

    def head(self):
        return self._ask("head", "String", "tree")

    def log(self, limit=20):
        return self._ask("log", "Vec<String>", "rows", limit=limit)

    def diff(self, against=None, path=None, offset=None):
        """Files changed since the cut; `offset` starts a page where a cut row says to."""
        return self._ask("diff", "HostTreeDiff", against=against, path=path, offset=offset)

    def merge(self, *others):
        return self._ask("merge", "HostTreeMerge", others=[str(getattr(o, "name", o)) for o in others])

    def rewind(self, to, paths=None):
        self._ask("rewind", "HostDone", to=to, paths=paths)

    def discard(self):
        return self._ask("discard", "HostTreeDiscard")

    def check(self, cmd=None, wait_s=None):
        """`cmd` on these files in a warm directory: `state` green, red, abstain or running (call
        again with the same `cmd` to read the same run). No `cmd` runs the project's configured
        gate. The command is asked about as a `bash` call with it, through `approve`."""
        return self._session._pipe.run(self._session._core.tree_check(self.name, cmd, wait_s))


class Memory:
    """`memory.save`, `read`, `forget` and `search`: the repository's notes, then the user's global
    ones; at most three saves a session, a client's and its cells' together."""

    def __init__(self, run, core):
        self._run, self._core = run, core

    def save(self, markdown, fields=None):
        return self._run(self._core.memory("save", {"markdown": markdown, "fields": fields}, "HostMemorySaved"))

    def read(self, name, scope=None):
        return self._run(self._core.memory("read", {"name": name, "scope": scope}, "HostMemoryNote"))

    def forget(self, name, scope=None):
        return self._run(self._core.memory("forget", {"name": name, "scope": scope}, "HostMemoryForgot"))

    def search(self, query, scope=None, limit=None):
        """The best hits; `notice` in the reply names the cut when `limit` (5) held some back."""
        fields = {"query": query, "scope": scope, "limit": limit}
        return self._run(self._core.memory("search", fields, "HostMemoryHits"))


class Session:
    """A root session in its own `yi acp` process: new, or a stored one by id (`last=True` for the
    newest in this directory), or one joined through a [Daemon]. A context manager; `close()` reaps
    the child, or detaches from the daemon."""

    def __init__(self, yi, id, last, options):
        self._core = Core(options, getattr(yi, "attached", False))
        self._pipe = yi.pipe(self._core)
        try:
            self._pipe.run(self._core.open(id, last))
        except Failed as error:
            self._pipe.close()
            raise with_tail(error, self._pipe.tail) from None
        except BaseException:
            self._pipe.close()
            raise

    @property
    def id(self):
        return self._core.sid

    @property
    def version(self):
        """The version the binary reported at `initialize`."""
        return self._core.info.get("version")

    def start(self, text, *, schema=None, check=None):
        """`schema=` (a dataclass, `list[...]`, a scalar type or a JSON schema dict) asks for a typed
        answer: Yi checks the reply and `Answer.value` holds it. It never shares a run with another prompt.
        `check=` (a command or a list) reruns after the run until each exits 0, re-prompting with a red
        one's evidence; `Answer.check` says how it ended. A check that cannot start raises [Failed]."""
        return Turn(self, self._pipe.run(self._core.start(text, schema, check)))

    def prompt(self, text, *, schema=None, check=None, timeout=None):
        return self.start(text, schema=schema, check=check).result(timeout=timeout)

    def queue(self, text):
        """Hold `text` for a run of its own after every run ahead of it, in the order queued; a
        Turn whose answer is that run's. Raises [Busy] when `QUEUE_CAP` (8) prompts already wait."""
        return Turn(self, self._pipe.run(self._core.queue(text)))

    def stats(self):
        """The session's totals (`_yi/stats`): every run's record plus the late settled charges."""
        return self._pipe.run(self._core.stats())

    def run(self, prompt, **kwargs):
        """Start a child (the kernel's `rlm.run`, the same keywords); not the module's `run`, which
        starts a root's turn."""
        return self._pipe.run(self._core.child_run(prompt, kwargs))

    def wait(self, timeout=300.0, cursor=None):
        """Block until a child moves (`rlm.wait`): `timeout` seconds, which the host clamps to 1 to 300
        s, saying so in the reply's `clamped`."""
        return self._pipe.run(self._core.wait(timeout, cursor))

    def result(self, target, *, schema=None, timeout=None):
        return self._pipe.run(self._core.result(target, schema, timeout))

    def status(self, name=None):
        return self._pipe.run(self._core.status(name))

    def list_subagents(self):
        return self._pipe.run(self._core.list_subagents())

    def interrupt(self, target):
        return self._pipe.run(self._core.interrupt(target))

    def delete_subagent(self, target):
        """Delete one running or retained child of this session; its last roster row."""
        return self._pipe.run(self._core.delete_subagent(target))

    def merge_worktree(self, target, *, check=None):
        """Land a finished worktree child's work in this checkout; a `check` command, judged as a
        `bash` call with it is, runs on its commit first, and red keeps the work on its branch."""
        return self._pipe.run(self._core.merge_worktree(target, check))

    def discard_worktree(self, target, force=False):
        """Drop a finished worktree child's tree and branch; `force` drops its changes to carried files."""
        return self._pipe.run(self._core.discard_worktree(target, force))

    def revoke(self, target, *, grace_s=30, reason=""):
        """Take a running child's lease back: it is sent a cancel and has `grace_s` to stop."""
        return self._pipe.run(self._core.revoke(target, grace_s, reason))

    def extend(self, target, *, by_s):
        """Extend a live local child's work deadline by `by_s` seconds within this session's clock."""
        return self._pipe.run(self._core.extend(target, by_s))

    def find_models(self, query="", limit=8):
        return self._pipe.run(self._core.find_models(query, limit))

    def service(self, name, brief, restart=3, **kwargs):
        """Start a service: a child whose `name` is its address while the session lives, respawned
        on a crash at most `restart` times in ten minutes; the same name and brief attach to it."""
        return self._pipe.run(self._core.service(name, brief, restart, kwargs))

    def send(self, target, message, followup=False, *, reply_to=None, kind=None, ref=None,
             conversation=None, deadline_ms=None):
        """Send one letter from this session (`parent`); `followup=True` also starts the target's turn."""
        options = {"reply_to": reply_to, "kind": kind, "ref": ref, "conversation": conversation,
                   "deadline_ms": deadline_ms}
        return self._pipe.run(self._core.mail(target, message, followup, options))

    def request(self, target, message, timeout=300.0):
        """Send a request and wait for its reply: `timeout` seconds, which the host clamps to 300 s,
        saying so in the reply's `clamped`."""
        return self._pipe.run(self._core.request(target, message, timeout))

    def receive(self, timeout=300.0):
        """Block until mail for this session arrives; the envelopes not yet shown, with the host's
        `timeout_ms` and `clamped` (it clamps to 1 to 300 s). What it returns is never shown again."""
        return self._pipe.run(self._core.receive(timeout))

    def list_agents(self):
        return self._pipe.run(self._core.list_agents())

    def tree(self, name="self"):
        """A tree by name, `self` being this session's checkout: the kernel's `rlm.tree()`. A `Tree`
        another session made is refused: a session reaches only its own forks."""
        return _own(self, name) if isinstance(name, Tree) else Tree(self, str(name))

    @property
    def memory(self):
        """The notes this checkout and this user keep across sessions: `memory.*` as a cell sends it."""
        return Memory(self._pipe.run, self._core)

    def watchers(self):
        """`rlm.watchers()`: this session's durable watchers as stored, stopped ones included."""
        return self._pipe.run(self._core.host("rlm_watch.list", {}, "Vec<Job>", "watchers"))

    def watcher(self, job):
        """`rlm.watcher(job)`: one watcher by id, with its latest probe state and output."""
        return self._pipe.run(self._core.job("rlm_watch.show", job, "Job", "watcher"))

    def cancel_watcher(self, job):
        """`rlm.cancel_watcher(job)`: it stops polling, whoever armed it in this session."""
        return self._pipe.run(self._core.job("rlm_watch.cancel", job, "HostWatchCancelled", None))

    def subscriptions(self):
        """`rlm.subscriptions()`: this session's subscriptions and heartbeats, stopped ones included."""
        return self._pipe.run(self._core.host("rlm_heartbeat.list", {}, "Vec<Job>", "jobs"))

    def watch(self, probe, *, every=None, success=None, fail=None, fail_probe=None, progress=None,
              stall=None, timeout=None, label=None, delivery_mode=None):
        """`rlm.watch(probe, ...)`: arm a watcher that polls `probe` with no model in the loop and
        wakes the session on success, failure or stall; it outlives this client. `probe`,
        `fail_probe` and `progress` are asked about as `bash` calls, through `approve`. A session
        holds at most `STANDING_PER_SESSION` (8) live watchers and subscriptions a client arms."""
        options = {"every": every, "success": success, "fail": fail, "fail_probe": fail_probe,
                   "progress": progress, "stall": stall, "timeout": timeout,
                   "label": label, "delivery_mode": delivery_mode}
        return self._pipe.run(self._core.arm_watch(probe, options))

    def check_watcher(self, job):
        """`rlm.check_watcher(job)`: run the watcher's probe now; `{watcher, summary}`."""
        return self._pipe.run(self._core.job("rlm_watch.check", job, "HostWatchCheck", None))

    def subscribe(self, address, create, *, filter=None, batch=None, window=None, min_interval=None,
                  retention=None):
        """`rlm.subscribe(address, create)`: `clock://`, `channel://`, `file://` or `exec://`
        (its command asked about through `approve`); an installed adapter's address is refused."""
        options = {"filter": filter, "batch": batch, "window": window, "min_interval": min_interval,
                   "retention": retention}
        return self._pipe.run(self._core.subscribe(address, create, options))

    def heartbeat(self, command):
        """`/heartbeat`'s grammar directly: `s.heartbeat("--every 10m check on the build")`,
        `"status"`, `"pause"`, `"resume"`, `"clear"` or `"halt"`; wakes the session on its own,
        with no script attached, as `/heartbeat` does over `_yi/slash`."""
        return self._pipe.run(self._core.heartbeat(command))

    def pause(self, job):
        """Pause a subscription by id; it stops ticking until `resume`."""
        return self._pipe.run(self._core.job("rlm_heartbeat.update", job, "Job", "job", status="pause"))

    def resume(self, job):
        """`rlm.resume(job)`: a paused subscription ticks again, with the command judged when it
        was armed; a stopped one is refused."""
        return self._pipe.run(self._core.job("rlm_heartbeat.update", job, "HostHeartbeat", None, status="resume"))

    def unsubscribe(self, job):
        """`rlm.unsubscribe(job)`: cancel a subscription; it stops ticking."""
        return self._pipe.run(self._core.job("rlm_heartbeat.delete", job, "HostHeartbeatDeleted", None))

    def goal(self):
        """The session's goal (`goal.get`); `Failed` when it has none."""
        return self._pipe.run(self._core.host("goal.get", {}, "Goal"))

    def goal_create(self, objective, *, token_budget, check=None, check_timeout_ms=None):
        """`goal.create`: the session works turn after turn toward `objective` until the goal is
        complete or blocked, or it spends `token_budget` fresh tokens (at least 1, required of a
        client); `check` is asked about through `approve` and runs when the goal is completed."""
        return self._pipe.run(self._core.goal_create(objective, token_budget, check, check_timeout_ms))

    def goal_update(self, status):
        """`goal.update`: `complete` (the check must pass) or `blocked`."""
        return self._pipe.run(self._core.goal_update(status))

    def plan_op(self, op, args=None, *, plan=None, request_id=None, expected_revision=None, artifacts=None):
        """`rlm.plan_op(op, args)`: a refusal is data, read `ok`. `Session.plan` is the program's road."""
        return self._pipe.run(self._core.plan_op(op, args, plan, request_id, expected_revision, artifacts))

    def plan(self, goal, request_id=None):
        """`yi.Plan.create(goal)`: a new plan this client may change; every check a todo sets is
        asked about through `approve` before it is stored, and `done` runs that string."""
        return self._pipe.run(_plan.opened(self._pipe.run, self._core, goal, request_id))

    def attach_plan(self, plan_id=None):
        """`yi.Plan.attach(plan_id)`; with no id, the session's open plan. Another's plan is read-only."""
        return self._pipe.run(_plan.attached(self._pipe.run, self._core, plan_id))

    def resume_plan(self, plan_id):
        """`yi.Plan.resume(plan_id)`: reattach after a restart through `repair`."""
        return self._pipe.run(_plan.resumed(self._pipe.run, self._core, plan_id))

    def compact_status(self):
        """How full the context is (`compact.status`): `tokens` of `context_window`, `percent`."""
        return self._pipe.run(self._core.host("compact.status", {}, "HostCompactStatus"))

    def steer(self, text):
        """Steer this session's turn; on a joined session, the run in flight, whoever started it."""
        self._pipe.run(self._core.steer(text))

    def cancel(self):
        """Cancel this session's turn, dropping every prompt queued behind it; on a joined session,
        the run in flight, whoever started it."""
        self._pipe.run(self._core.cancel())

    def events(self, since=None):
        """Every event of every run on this session from now on, any client's; it ends only when the
        stream does, so leave it with `break`. With `since` (an entry id, or 0 for the first), each
        stored entry after it as a [Stored], then each one as it commits: no deltas, every entry once."""
        if since is not None:
            feed = self._pipe.run(self._core.entries(since))
            try:
                while (item := self._pipe.run(self._core.stored(feed))) is not None:
                    yield item
            finally:
                self._core.unfeed(feed)
            return
        self._core.tailing = True
        try:
            while (item := self._pipe.run(self._core.tail())) is not None:
                yield item
        finally:
            self._core.tailing = False

    def pending(self):
        """The asks no client has answered, as [ToolCall] rows (`tool` and `args` filled when this
        client saw the call start)."""
        return self._pipe.run(self._core.pending())

    def close(self):
        try:
            self._pipe.run(self._core.close())
        finally:
            self._pipe.close()

    def kill(self):
        """End now, sending nothing more: the child's stdin is closed, then after a grace it and every process group
        under it are killed (a daemon session's connection is dropped). Safe from another thread: a turn waiting there ends `error`."""
        _end(self._pipe)
        self._pipe.close()

    @property
    def exit_code(self):
        """The child's exit status once it has exited (a negative one names the signal); None before, and on a daemon session."""
        return None if self._pipe.proc is None else self._pipe.proc.returncode

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


class Turn:
    """One prompt's run: iterate it for events, steer or cancel it, take its `result()`."""

    def __init__(self, session, state):
        self._session, self._state, self._owner = session, state, None

    def __iter__(self):
        return self._events(None)

    def _events(self, deadline):
        """A timeout leaves the turn and its session live; every other way out closes an owned one."""
        try:
            while (item := self._session._pipe.run(self._session._core.next(self._state), deadline)) is not None:
                yield item
        except TimeoutError:
            raise
        except BaseException:
            self._release()
            raise
        self._release()

    def _release(self):
        if self._owner:
            owner, self._owner = self._owner, None
            owner.close()

    @property
    def text(self):
        return (event.delta for event in self if isinstance(event, Text))

    def queue(self, text):
        """[Session.queue]: `text` runs after this turn, and after anything queued before it."""
        return self._session.queue(text)

    def steer(self, text):
        """Raises [Failed], sending nothing, once this turn has ended or while its prompt waits behind another run."""
        self._session._pipe.run(self._session._core.steer(text, self._state))

    def cancel(self):
        """Cancels this turn's run, and Yi drops every prompt queued behind it; a turn from `queue()`
        not yet started is dropped alone (it ends `dropped`). Raises [Failed], sending nothing, once
        this turn has ended, or while a prompt sent with `start()` waits behind another run."""
        self._session._pipe.run(self._session._core.cancel(self._state))

    def result(self, *, timeout=None):
        """The Answer, after the turn ends; every ending makes one and nothing is raised after it.
        Past `timeout` seconds it raises TimeoutError saying what the turn waits for, and stays live."""
        deadline = None if timeout is None else time.monotonic() + timeout
        try:
            for _ in self._events(deadline):
                pass
        except TimeoutError:
            raise timed_out(timeout, self._session._core, self._state) from None
        return self._state.answer


_DEFAULT = Yi()


def _client(options):
    home, binary, env = options.pop("home", None), options.pop("bin", None), options.pop("env", None)
    return _DEFAULT if home is None and binary is None and env is None else Yi(home=home, bin=binary, env=env)


def ask(prompt, *, schema=None, check=None, timeout=None, **options):
    """One question, one Answer: `run(prompt).result()` with the session closed after."""
    return _client(options).ask(prompt, schema=schema, check=check, timeout=timeout, **options)


def run(prompt, *, schema=None, check=None, **options):
    """The same turn as `ask`, returned while it runs; its session closes when the turn ends."""
    return _client(options).run(prompt, schema=schema, check=check, **options)


def session(id=None, *, last=False, **options):
    """A root that stays: a new session, or a stored one by id, or the newest here with `last=True`."""
    return _client(options).session(id, last=last, **options)


from . import aio, testing  # noqa: E402  (both read names defined above)
